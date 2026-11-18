//! `SimFs` against the shared `urdr-io` test suite, plus the crash
//! semantics only a simulated disk can show: directory durability, sync
//! failure and poisoning, `set_len` across crashes, stale handles.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::RefCell;
use std::future::Future;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use urdr_io::testsuite::Harness;
use urdr_io::{DirectIo, File, Fs, IO_ALIGN, IoBuf, OpenOptions};
use urdr_sim::{FaultConfig, Runner, Sim, SimFile, SimFs, SimHandle, run_seed};

thread_local! {
    /// The executor of the current test's harness. `io_test_suite!` builds
    /// the harness and the runner separately, so they meet here.
    static HANDLE: RefCell<Option<SimHandle>> = const { RefCell::new(None) };
}

struct SimHarness {
    fs: SimFs,
    dirs: u32,
}

impl SimHarness {
    fn new() -> Self {
        // Default faults: random latency and scheduling, nothing lost
        // without a crash.
        let sim = Sim::new(0x5EED_F500);
        HANDLE.with(|h| *h.borrow_mut() = Some(sim.handle()));
        SimHarness {
            fs: sim.fs(),
            dirs: 0,
        }
    }
}

impl Harness for SimHarness {
    type Fs = SimFs;

    fn fs(&self) -> &SimFs {
        &self.fs
    }

    fn fresh_dir(&mut self) -> PathBuf {
        self.dirs += 1;
        PathBuf::from(format!("/sim/case-{}", self.dirs))
    }
}

fn run_on_sim(fut: impl Future<Output = ()>) {
    let handle = HANDLE.with(|h| h.borrow().clone()).unwrap();
    handle.block_on(fut).unwrap();
}

urdr_io::io_test_suite!(SimHarness::new(), run_on_sim);

const B: u64 = IO_ALIGN as u64;

fn create() -> OpenOptions {
    OpenOptions {
        create: true,
        direct: DirectIo::Prefer,
    }
}

fn existing() -> OpenOptions {
    OpenOptions {
        create: false,
        direct: DirectIo::Prefer,
    }
}

fn block(byte: u8) -> IoBuf {
    let mut b = IoBuf::zeroed(1);
    b.as_mut_slice().fill(byte);
    b
}

async fn put(f: &SimFile, offset: u64, byte: u8) {
    let (_, r) = f.write_at(block(byte), offset).await;
    r.unwrap();
}

async fn get(f: &SimFile, offset: u64) -> u8 {
    let (buf, r) = f.read_at(IoBuf::zeroed(1), offset).await;
    r.unwrap();
    buf.as_slice()[0]
}

/// A disk where crashes keep nothing that was not synced.
fn strict(seed: u64) -> Sim {
    Sim::with_faults(seed, FaultConfig::none())
}

fn on<T>(sim: &Sim, fut: impl Future<Output = T>) -> T {
    sim.handle().block_on(fut).unwrap()
}

#[test]
fn created_file_needs_sync_dir() {
    let dir = Path::new("/db");
    let (a, b) = (dir.join("a"), dir.join("b"));
    let sim = strict(1);
    let fs = sim.fs();
    on(&sim, async {
        for path in [&a, &b] {
            let f = fs.open(path, create()).await.unwrap();
            put(&f, 0, 7).await;
            f.sync_data().await.unwrap();
        }
    });
    // Data was synced, but neither directory entry was.
    sim.crash();
    assert!(!sim.disk().exists(&a), "create without sync_dir survived");
    on(&sim, async {
        let f = fs.open(&a, create()).await.unwrap();
        put(&f, 0, 7).await;
        f.sync_data().await.unwrap();
        fs.sync_dir(dir).await.unwrap();
        let g = fs.open(&b, create()).await.unwrap();
        put(&g, 0, 8).await;
        g.sync_data().await.unwrap();
    });
    sim.crash();
    assert!(sim.disk().exists(&a));
    assert!(!sim.disk().exists(&b), "b was created after the sync_dir");
    on(&sim, async {
        let f = fs.open(&a, existing()).await.unwrap();
        assert_eq!(get(&f, 0).await, 7);
    });
}

#[test]
fn sync_dir_covers_only_its_own_directory() {
    let sim = strict(2);
    let fs = sim.fs();
    on(&sim, async {
        let f = fs.open(Path::new("/db/sub/x"), create()).await.unwrap();
        put(&f, 0, 1).await;
        f.sync_data().await.unwrap();
        fs.sync_dir(Path::new("/db")).await.unwrap();
    });
    sim.crash();
    assert!(!sim.disk().exists("/db/sub/x"));
}

#[test]
fn unsynced_rename_is_undone_by_crash() {
    let dir = Path::new("/db");
    let (tmp, live) = (dir.join("wal.tmp"), dir.join("wal"));
    let sim = strict(3);
    let fs = sim.fs();
    on(&sim, async {
        let old = fs.open(&live, create()).await.unwrap();
        put(&old, 0, 1).await;
        old.sync_data().await.unwrap();
        let new = fs.open(&tmp, create()).await.unwrap();
        put(&new, 0, 2).await;
        new.sync_data().await.unwrap();
        fs.sync_dir(dir).await.unwrap();
        fs.rename(&tmp, &live).await.unwrap();
        // The open handle follows the file across the rename.
        assert_eq!(get(&new, 0).await, 2);
    });
    sim.crash();
    assert!(sim.disk().exists(&tmp), "rename survived without sync_dir");
    on(&sim, async {
        let f = fs.open(&live, existing()).await.unwrap();
        assert_eq!(get(&f, 0).await, 1);
        fs.rename(&tmp, &live).await.unwrap();
        fs.sync_dir(dir).await.unwrap();
    });
    sim.crash();
    assert!(!sim.disk().exists(&tmp));
    on(&sim, async {
        let f = fs.open(&live, existing()).await.unwrap();
        assert_eq!(get(&f, 0).await, 2);
    });
}

#[test]
fn unsynced_remove_is_undone_by_crash() {
    let dir = Path::new("/db");
    let seg = dir.join("seg-1");
    let sim = strict(4);
    let fs = sim.fs();
    on(&sim, async {
        let f = fs.open(&seg, create()).await.unwrap();
        put(&f, 0, 9).await;
        f.sync_data().await.unwrap();
        fs.sync_dir(dir).await.unwrap();
        fs.remove(&seg).await.unwrap();
        // Unix semantics: the open handle still reads the removed file.
        assert_eq!(get(&f, 0).await, 9);
        assert_eq!(
            fs.open(&seg, existing()).await.err().map(|e| e.kind()),
            Some(ErrorKind::NotFound)
        );
    });
    sim.crash();
    assert!(sim.disk().exists(&seg), "remove survived without sync_dir");
    on(&sim, async {
        fs.remove(&seg).await.unwrap();
        fs.sync_dir(dir).await.unwrap();
    });
    sim.crash();
    assert!(!sim.disk().exists(&seg));
}

#[test]
fn failed_sync_poisons_the_handle_and_loses_its_writes() {
    let dir = Path::new("/db");
    let path = dir.join("wal");
    let sim = strict(5);
    let fs = sim.fs();
    on(&sim, async {
        let f = fs.open(&path, create()).await.unwrap();
        put(&f, 0, 1).await;
        f.sync_data().await.unwrap();
        fs.sync_dir(dir).await.unwrap();
        put(&f, B, 2).await;
        sim.disk().fail_next_sync_of(&path).unwrap();
        assert!(f.sync_data().await.is_err());
        assert!(f.is_poisoned());
        let (_, w) = f.write_at(block(3), 2 * B).await;
        assert!(w.is_err(), "write after a failed sync");
        assert!(f.set_len(0).await.is_err(), "set_len after a failed sync");
        assert!(f.sync_data().await.is_err(), "sync after a failed sync");
        // Reads still work: they see the page cache.
        assert_eq!(get(&f, B).await, 2);
        // A fresh handle is not poisoned, and the injected failure is used up.
        let g = fs.open(&path, existing()).await.unwrap();
        g.sync_data().await.unwrap();
    });
    sim.crash();
    on(&sim, async {
        let f = fs.open(&path, existing()).await.unwrap();
        assert_eq!(get(&f, 0).await, 1);
        // The block the failed sync covered was dropped (fsyncgate), so the
        // file did not grow durably.
        assert_eq!(f.size().await.unwrap(), B);
    });
    assert_eq!(sim.disk().stats().sync_errors, 1);
}

#[test]
fn fail_next_sync_hits_whichever_file_syncs_first() {
    let sim = strict(6);
    let fs = sim.fs();
    on(&sim, async {
        let a = fs.open(Path::new("/a"), create()).await.unwrap();
        let b = fs.open(Path::new("/b"), create()).await.unwrap();
        sim.disk().fail_next_sync();
        put(&b, 0, 1).await;
        assert!(b.sync_data().await.is_err());
        put(&a, 0, 1).await;
        a.sync_data().await.unwrap();
    });
}

#[test]
fn set_len_is_durable_after_sync_and_resolved_at_crash() {
    let dir = Path::new("/db");
    let path = dir.join("pages");
    let sim = strict(7);
    let fs = sim.fs();
    on(&sim, async {
        let f = fs.open(&path, create()).await.unwrap();
        for i in 0..4 {
            put(&f, i * B, 1).await;
        }
        f.sync_data().await.unwrap();
        fs.sync_dir(dir).await.unwrap();
        f.set_len(B).await.unwrap();
        assert_eq!(f.size().await.unwrap(), B);
    });
    sim.crash();
    on(&sim, async {
        let f = fs.open(&path, existing()).await.unwrap();
        assert_eq!(f.size().await.unwrap(), 4 * B, "unsynced truncate survived");
        f.set_len(2 * B).await.unwrap();
        f.sync_data().await.unwrap();
    });
    sim.crash();
    on(&sim, async {
        let f = fs.open(&path, existing()).await.unwrap();
        assert_eq!(f.size().await.unwrap(), 2 * B);
    });
}

#[test]
fn handles_from_before_a_crash_are_stale() {
    let sim = strict(8);
    let fs = sim.fs();
    let f = on(&sim, async {
        let f = fs.open(Path::new("/x"), create()).await.unwrap();
        put(&f, 0, 1).await;
        f.sync_data().await.unwrap();
        fs.sync_dir(Path::new("/")).await.unwrap();
        f
    });
    sim.crash();
    on(&sim, async {
        let (_, r) = f.read_at(IoBuf::zeroed(1), 0).await;
        assert!(r.is_err());
        assert!(f.size().await.is_err());
        let g = fs.open(Path::new("/x"), existing()).await.unwrap();
        assert_eq!(get(&g, 0).await, 1);
    });
}

#[test]
fn full_disk_maps_to_storage_full() {
    let faults = FaultConfig {
        capacity: Some(2 * B),
        ..FaultConfig::none()
    };
    let sim = Sim::with_faults(9, faults);
    let fs = sim.fs();
    on(&sim, async {
        let f = fs.open(Path::new("/x"), create()).await.unwrap();
        put(&f, 0, 1).await;
        put(&f, B, 1).await;
        let (_, r) = f.write_at(block(1), 2 * B).await;
        assert_eq!(r.map_err(|e| e.kind()), Err(ErrorKind::StorageFull));
        assert_eq!(
            f.set_len(3 * B).await.map_err(|e| e.kind()),
            Err(ErrorKind::StorageFull)
        );
    });
}

/// A small atomic-replace workload (write temp, sync, rename, sync_dir),
/// crashed at a random time. Checks that the live file always holds one
/// complete version, never a mix, and never goes missing. With
/// `sync_before_rename` off it has the classic bug of renaming a file whose
/// data is not yet durable.
fn atomic_replace(sim: &mut Sim, sync_before_rename: bool) -> Result<(), String> {
    let fs = sim.fs();
    let dir = Path::new("/db");
    let (live, tmp) = (dir.join("current"), dir.join("current.tmp"));
    sim.handle()
        .block_on(async {
            let f = fs.open(&live, create()).await.map_err(|e| e.to_string())?;
            for i in 0..4 {
                let (_, r) = f.write_at(block(0), i * B).await;
                r.map_err(|e| e.to_string())?;
            }
            f.sync_data().await.map_err(|e| e.to_string())?;
            fs.sync_dir(dir).await.map_err(|e| e.to_string())
        })
        .map_err(|e| e.to_string())??;
    let worker_fs = fs.clone();
    let (worker_live, worker_tmp) = (live.clone(), tmp.clone());
    sim.handle().spawn(async move {
        for version in 1..=50u8 {
            let f = worker_fs.open(&worker_tmp, create()).await.unwrap();
            for i in 0..4 {
                put(&f, i * B, version).await;
            }
            if sync_before_rename {
                f.sync_data().await.unwrap();
            }
            worker_fs.rename(&worker_tmp, &worker_live).await.unwrap();
            worker_fs.sync_dir(Path::new("/db")).await.unwrap();
        }
    });
    let ns = sim.handle().random_below(40_000_000);
    sim.handle()
        .run_for(std::time::Duration::from_nanos(ns))
        .map_err(|e| e.to_string())?;
    sim.crash();
    sim.handle()
        .block_on(async {
            let f = fs
                .open(&live, existing())
                .await
                .map_err(|e| format!("live file missing: {e}"))?;
            if f.size().await.map_err(|e| e.to_string())? != 4 * B {
                return Err("live file has the wrong size".to_string());
            }
            let first = get(&f, 0).await;
            for i in 0..4 {
                let (buf, r) = f.read_at(IoBuf::zeroed(1), i * B).await;
                r.map_err(|e| e.to_string())?;
                if buf.as_slice().iter().any(|&x| x != first) {
                    return Err(format!("block {i} mixes versions"));
                }
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?
}

#[test]
fn atomic_replace_survives_random_crashes() {
    Runner::new("atomic_replace_survives_random_crashes")
        .runs(200)
        .check_determinism(true)
        .run(|sim| atomic_replace(sim, true));
}

#[test]
fn rename_before_sync_is_caught() {
    let faults = FaultConfig::default();
    let caught = (0..200u64)
        .filter(|&seed| {
            run_seed("rename_before_sync_is_caught", seed, &faults, |sim| {
                atomic_replace(sim, false)
            })
            .is_err()
        })
        .count();
    assert!(caught > 0, "no seed caught a rename of unsynced data");
}
