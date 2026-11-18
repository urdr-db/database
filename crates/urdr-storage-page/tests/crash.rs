//! P0-17 crash suite for the page map: allocations and frees are logged in
//! the write-ahead log, so after any crash the map matches the log.
//!
//! A worker allocates, writes and frees pages, sometimes makes the log
//! durable, and sometimes checkpoints (sync the store, then log a
//! checkpoint and truncate the log). A crash at a random moment drops,
//! tears and reorders unsynced writes. After recovery the set of allocated
//! pages must equal the state after some prefix of the operations that
//! includes every operation made durable before the crash: the log
//! recovers a prefix, and nothing it acknowledged may be lost. No page may
//! read back as valid data it never held.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use urdr_sim::{FaultConfig, Runner, Sim, SimFs};
use urdr_storage_api::{PageBuf, PageId, PageType, StorageBackend, StorageError};
use urdr_storage_page::PageStore;
use urdr_storage_page::map::PageState;
use urdr_wal::{Wal, WalConfig, WalError};

const DATA: &str = "/db/data.urdr";
const WAL_DIR: &str = "/db/wal";
const DB: [u8; 16] = *b"page-crash-test!";
const CYCLES: u32 = 3;

#[derive(Debug, Clone, Copy)]
enum Op {
    Alloc(PageId),
    Free(PageId),
}

#[derive(Default)]
struct Model {
    /// Allocated pages when this cycle started.
    base: BTreeSet<PageId>,
    /// Map operations this cycle, in log order.
    ops: Vec<Op>,
    /// Operations known durable (a flush or sync covering them succeeded).
    acked: usize,
    /// Every version ever written to each page.
    written: BTreeMap<PageId, BTreeSet<u64>>,
    next_version: u64,
}

fn page_for(id: PageId, version: u64) -> PageBuf {
    let mut p = PageBuf::new(PageType::BTreeLeaf);
    let payload = p.payload_mut();
    payload[..8].copy_from_slice(&id.0.to_le_bytes());
    payload[8..16].copy_from_slice(&version.to_le_bytes());
    for (i, b) in payload[16..].iter_mut().enumerate() {
        *b = (i as u64 ^ version) as u8;
    }
    p
}

fn apply(set: &mut BTreeSet<PageId>, op: Op) {
    match op {
        Op::Alloc(id) => set.insert(id),
        Op::Free(id) => set.remove(&id),
    };
}

async fn check(store: &PageStore<SimFs>, model: &Model) -> Result<BTreeSet<PageId>, String> {
    let mut found = BTreeSet::new();
    for id in 0..store.page_count() {
        let id = PageId(id);
        match store.page_state(id).unwrap() {
            PageState::Allocated | PageState::Written => {
                found.insert(id);
            }
            _ => {}
        }
    }
    let mut state = model.base.clone();
    let mut ok = false;
    for (n, op) in model.ops.iter().enumerate() {
        if n >= model.acked && state == found {
            ok = true;
            break;
        }
        apply(&mut state, *op);
    }
    if !ok && state != found {
        return Err(format!(
            "recovered map matches no prefix of the log at or after the {} acknowledged operations of {}",
            model.acked,
            model.ops.len()
        ));
    }
    for id in &found {
        let mut buf = PageBuf::zeroed();
        match store.read_page(*id, &mut buf).await {
            Ok(_) => {
                let p = buf.payload();
                let pid = u64::from_le_bytes(p[..8].try_into().unwrap());
                let version = u64::from_le_bytes(p[8..16].try_into().unwrap());
                let known = model.written.get(id).is_some_and(|v| v.contains(&version));
                if pid != id.0 || !known || buf.payload() != page_for(*id, version).payload() {
                    return Err(format!("{id} read back data it never held"));
                }
            }
            Err(StorageError::PageNotWritten(_) | StorageError::ChecksumMismatch { .. }) => {}
            Err(e) => return Err(format!("{id}: unexpected error {e:?}")),
        }
    }
    Ok(found)
}

fn cycle(
    sim: &Sim,
    store: PageStore<SimFs>,
    wal: Rc<Wal<SimFs>>,
    model: &Rc<RefCell<Model>>,
) -> Result<(), String> {
    let h = sim.handle();
    let store = Rc::new(store);
    {
        let (store, wal, model, h2) = (
            Rc::clone(&store),
            Rc::clone(&wal),
            Rc::clone(model),
            h.clone(),
        );
        h.spawn(async move {
            loop {
                let roll = h2.random_below(100);
                let live: Vec<PageId> = {
                    let m = model.borrow();
                    let mut s = m.base.clone();
                    for op in &m.ops {
                        apply(&mut s, *op);
                    }
                    s.into_iter().collect()
                };
                if roll < 40 || live.is_empty() {
                    let Ok(id) = store.allocate_page().await else {
                        return;
                    };
                    model.borrow_mut().ops.push(Op::Alloc(id));
                } else if roll < 60 {
                    let id = live[h2.random_below(live.len() as u64) as usize];
                    if store.free_page(id).await.is_err() {
                        return;
                    }
                    model.borrow_mut().ops.push(Op::Free(id));
                } else if roll < 85 {
                    let id = live[h2.random_below(live.len() as u64) as usize];
                    let version = {
                        let mut m = model.borrow_mut();
                        m.next_version += 1;
                        let v = m.next_version;
                        m.written.entry(id).or_default().insert(v);
                        v
                    };
                    let mut page = page_for(id, version);
                    if store.write_page(id, &mut page).await.is_err() {
                        return;
                    }
                } else if roll < 95 {
                    let n = model.borrow().ops.len();
                    if wal.flush_all().await.is_err() {
                        return;
                    }
                    model.borrow_mut().acked = n;
                } else {
                    let n = model.borrow().ops.len();
                    let redo = wal.end_lsn();
                    if store.sync().await.is_err() {
                        return;
                    }
                    model.borrow_mut().acked = n;
                    if wal.checkpoint(redo).await.is_err() {
                        return;
                    }
                    if wal.truncate_before(redo).await.is_err() {
                        return;
                    }
                }
                h2.sleep(Duration::from_micros(h2.random_below(200))).await;
            }
        });
    }
    let run = Duration::from_micros(h.random_below(30_000));
    h.run_for(run).map_err(|e| e.to_string())?;
    drop(store);
    drop(wal);
    sim.crash();
    Ok(())
}

fn retry<T, Fut>(sim: &Sim, op: impl Fn() -> Fut) -> Result<T, String>
where
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let h = sim.handle();
    for _ in 0..20 {
        match h.block_on(op()).map_err(|e| e.to_string())? {
            Ok(v) => return Ok(v),
            Err(e) if e.starts_with("io:") => sim.crash(),
            Err(e) => return Err(e),
        }
    }
    Err("too many I/O failures".into())
}

fn io_or(e: impl std::fmt::Display, io: bool) -> String {
    if io {
        format!("io: {e}")
    } else {
        e.to_string()
    }
}

fn workload(sim: &mut Sim) -> Result<(), String> {
    let fs = sim.fs();
    let wal_dir = Path::new(WAL_DIR);
    let config = WalConfig {
        segment_size: 256 * 1024,
    };
    let (store, wal) = retry(sim, || {
        let fs = fs.clone();
        async move {
            let wal = Wal::create(fs.clone(), wal_dir, DB, config)
                .await
                .map_err(|e| io_or(&e, matches!(e, WalError::Io(_))))?;
            let wal = Rc::new(wal);
            let store = PageStore::create_with_wal(&fs, Path::new(DATA), DB, Rc::clone(&wal))
                .await
                .map_err(|e| io_or(&e, matches!(e, StorageError::Io(_))))?;
            Ok((store, wal))
        }
    })?;
    let model = Rc::new(RefCell::new(Model::default()));
    cycle(sim, store, wal, &model)?;
    for n in 0..CYCLES {
        let (store, wal) = retry(sim, || {
            let fs = fs.clone();
            async move {
                let (wal, rec) = Wal::open(fs.clone(), wal_dir, DB)
                    .await
                    .map_err(|e| io_or(&e, matches!(e, WalError::Io(_))))?;
                let wal = Rc::new(wal);
                let store = PageStore::open_with_wal(&fs, Path::new(DATA), Rc::clone(&wal), &rec)
                    .await
                    .map_err(|e| io_or(&e, matches!(e, StorageError::Io(_))))?;
                Ok((store, wal))
            }
        })
        .map_err(|e| format!("cycle {n}: recovery failed: {e}"))?;
        let found = sim
            .handle()
            .block_on(check(&store, &model.borrow()))
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("cycle {n}: {e}"))?;
        {
            let mut m = model.borrow_mut();
            m.base = found;
            m.ops.clear();
            m.acked = 0;
        }
        cycle(sim, store, wal, &model)?;
    }
    Ok(())
}

fn runs() -> u64 {
    std::env::var(urdr_sim::runner::RUNS_ENV)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(500)
}

#[test]
fn page_map_survives_crashes() {
    Runner::new("page_map_survives_crashes")
        .runs(runs())
        .faults(FaultConfig::default())
        .run(workload);
}

#[test]
fn page_map_survives_failed_syncs() {
    Runner::new("page_map_survives_failed_syncs")
        .runs(runs() / 5)
        .faults(FaultConfig {
            sync_error: 0.02,
            ..FaultConfig::default()
        })
        .run(workload);
}

#[test]
fn page_map_crash_runs_are_deterministic() {
    Runner::new("page_map_crash_runs_are_deterministic")
        .runs(30)
        .check_determinism(true)
        .run(workload);
}
