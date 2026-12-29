//! P0-18b B+tree tests.
//!
//! - A simulation suite: several tasks put, delete, get and scan keys that
//!   interleave in one tree, over a page store on the simulated disk, with
//!   caches from 8 pages to the whole tree. Each task's keys must match its
//!   own sorted map at every step.
//! - A crash suite: a worker changes the tree, sometimes makes the log
//!   durable and sometimes checkpoints; a crash at a random moment drops,
//!   tears and reorders unsynced writes. After recovery the tree must hold
//!   exactly the changes of some prefix of the operations that includes
//!   every one made durable before the crash.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use urdr_bufmgr::btree::{BTree, Trees, recover};
use urdr_bufmgr::{BufferConfig, BufferManager, held_latches};
use urdr_sim::{FaultConfig, Runner, Sim, SimFs, SimHandle};
use urdr_storage_api::StorageError;
use urdr_storage_page::PageStore;
use urdr_wal::{Wal, WalConfig, WalError};

const ROOT: &str = "/db";
const DB: [u8; 16] = *b"btree-test-db!!!";

type T = Trees<PageStore<SimFs>, SimFs>;

async fn create(fs: &SimFs, root: &str, capacity: usize) -> Result<(T, BTree), String> {
    let config = WalConfig {
        segment_size: 1024 * 1024,
    };
    let wal = Rc::new(
        Wal::create(fs.clone(), Path::new(&format!("{root}/wal")), DB, config)
            .await
            .map_err(|e| io_or(&e, matches!(e, WalError::Io(_))))?,
    );
    let store = PageStore::create_with_wal(
        fs,
        Path::new(&format!("{root}/data.urdr")),
        DB,
        Rc::clone(&wal),
    )
    .await
    .map_err(|e| io_or(&e, matches!(e, StorageError::Io(_))))?;
    let bm = BufferManager::new(
        store,
        Rc::clone(&wal),
        BufferConfig {
            capacity,
            max_pages: 1 << 16,
        },
    )
    .map_err(|e| e.to_string())?;
    let redo = wal.end_lsn();
    let t = Trees::new(bm, wal, redo);
    let tree = BTree::create(&t)
        .await
        .map_err(|e| io_or(&e, matches!(e, StorageError::Io(_))))?;
    t.checkpoint()
        .await
        .map_err(|e| io_or(&e, matches!(e, StorageError::Io(_))))?;
    Ok((t, tree))
}

async fn reopen(fs: &SimFs, root: &str, capacity: usize) -> Result<T, String> {
    let (wal, rec) = Wal::open(fs.clone(), Path::new(&format!("{root}/wal")), DB)
        .await
        .map_err(|e| io_or(&e, matches!(e, WalError::Io(_))))?;
    let wal = Rc::new(wal);
    let store = PageStore::open_with_wal(
        fs,
        Path::new(&format!("{root}/data.urdr")),
        Rc::clone(&wal),
        &rec,
    )
    .await
    .map_err(|e| io_or(&e, matches!(e, StorageError::Io(_))))?;
    recover(&store, &rec)
        .await
        .map_err(|e| io_or(&e, is_io(&e)))?;
    let bm = BufferManager::new(
        store,
        Rc::clone(&wal),
        BufferConfig {
            capacity,
            max_pages: 1 << 16,
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(Trees::new(bm, wal, rec.redo_start))
}

/// I/O errors from the simulated disk, as opposed to wrong data.
fn is_io(e: &StorageError) -> bool {
    match e {
        StorageError::Io(io) => io.kind() != std::io::ErrorKind::InvalidData,
        _ => false,
    }
}

fn io_or(e: impl std::fmt::Display, io: bool) -> String {
    if io {
        format!("io: {e}")
    } else {
        e.to_string()
    }
}

fn key_of(n: u64, task: u8) -> Vec<u8> {
    // Node-ID-like keys with long shared prefixes; the task byte last, so
    // the tasks' keys interleave across the same leaves.
    let mut k = vec![1, 3, 7];
    k.extend_from_slice(&n.to_be_bytes());
    k.push(task);
    k
}

fn value_of(n: u64, version: u64, len: usize) -> Vec<u8> {
    let mut v = version.to_le_bytes().to_vec();
    v.extend((0..len).map(|i| (i as u64 ^ n ^ version) as u8));
    v
}

async fn contents(t: &T, tree: &BTree) -> Result<BTreeMap<Vec<u8>, Vec<u8>>, StorageError> {
    let mut all = BTreeMap::new();
    let mut last: Option<Vec<u8>> = None;
    let mut ordered = true;
    tree.scan(t, &[], |k, v| {
        if last.as_deref().is_some_and(|l| l >= k) {
            ordered = false;
        }
        last = Some(k.to_vec());
        all.insert(k.to_vec(), v.to_vec());
        true
    })
    .await?;
    if !ordered {
        return Err(StorageError::Io(std::io::Error::other("scan out of order")));
    }
    Ok(all)
}

// ---------------------------------------------------------------------------
// Simulation suite.

const TASKS: u8 = 3;
const OPS: u32 = 500;

async fn worker(
    t: Rc<T>,
    tree: BTree,
    task: u8,
    h: SimHandle,
    read_ahead: bool,
    sorted: bool,
) -> Result<(), String> {
    let mut model: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
    let mut version = 0u64;
    let space = 400 + h.random_below(2000);
    for _ in 0..OPS {
        // Reads ahead for keys of its own, while the other tasks change
        // the tree.
        if read_ahead && h.random_below(10) == 0 {
            let keys: Vec<Vec<u8>> = (0..1 + h.random_below(60))
                .map(|_| key_of(h.random_below(space), task))
                .collect();
            let keys: Vec<&[u8]> = keys.iter().map(Vec::as_slice).collect();
            tree.prefetch(&t, &keys)
                .await
                .map_err(|e| format!("prefetch: {e}"))?;
        }
        // Puts a sorted batch of its own keys, some new and some there,
        // while the other tasks change the same leaves.
        if sorted && h.random_below(10) == 0 {
            let mut batch: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
            for _ in 0..1 + h.random_below(80) {
                let n = h.random_below(space);
                version += 1;
                batch.insert(
                    key_of(n, task),
                    value_of(n, version, h.random_below(300) as usize),
                );
            }
            let items: Vec<(&[u8], &[u8])> = batch
                .iter()
                .map(|(k, v)| (k.as_slice(), v.as_slice()))
                .collect();
            tree.put_sorted(&t, &items)
                .await
                .map_err(|e| format!("put_sorted: {e}"))?;
            model.extend(batch);
            continue;
        }
        let n = h.random_below(space);
        let k = key_of(n, task);
        let roll = h.random_below(100);
        if roll < 50 {
            version += 1;
            let v = value_of(n, version, h.random_below(300) as usize);
            tree.put(&t, &k, &v)
                .await
                .map_err(|e| format!("put: {e}"))?;
            model.insert(k, v);
        } else if roll < 70 {
            let was = tree
                .delete(&t, &k)
                .await
                .map_err(|e| format!("delete: {e}"))?;
            if was != model.remove(&k).is_some() {
                return Err(format!("delete {k:?} returned {was}"));
            }
        } else if roll < 88 {
            let got = tree.get(&t, &k).await.map_err(|e| format!("get: {e}"))?;
            if got.as_ref() != model.get(&k) {
                return Err(format!("get {k:?}: wrong value"));
            }
        } else if roll < 92 {
            // Backwards to the task's own key before this one, past those
            // of the other tasks, which change meanwhile.
            let mut at = k.clone();
            let got = loop {
                match tree.before(&t, &at).await {
                    Err(e) => return Err(format!("before: {e}")),
                    Ok(None) => break None,
                    Ok(Some((b, _))) if b >= at => {
                        return Err(format!("before {at:?}: found {b:?}"));
                    }
                    Ok(Some((b, v))) if b.last() == Some(&task) => break Some((b, v)),
                    Ok(Some((b, _))) => at = b,
                }
            };
            let want = model.range(..k.clone()).next_back();
            if got.as_ref().map(|(k, v)| (k, v)) != want {
                return Err(format!("before {k:?}: wrong entry"));
            }
        } else {
            let from = key_of(h.random_below(space), task);
            // Half the scans stop at a key, like a range read.
            let to = (h.random_below(2) == 0).then(|| key_of(h.random_below(space), task));
            let mut mine = Vec::new();
            let limit = 1 + h.random_below(100) as usize;
            let mut keep = |k: &[u8], v: &[u8]| {
                if k.last() == Some(&task) {
                    mine.push((k.to_vec(), v.to_vec()));
                }
                mine.len() < limit
            };
            match &to {
                None => tree.scan(&t, &from, &mut keep).await,
                Some(to) => tree.scan_range(&t, &from, Some(to), &mut keep).await,
            }
            .map_err(|e| format!("scan: {e}"))?;
            let want: Vec<_> = model
                .range(from.clone()..)
                .take_while(|(k, _)| to.as_ref().is_none_or(|to| *k < to))
                .take(limit)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            if mine != want {
                return Err(format!(
                    "scan from {from:?} to {to:?}: {} entries, want {}",
                    mine.len(),
                    want.len()
                ));
            }
        }
        if h.random_below(8) == 0 {
            h.sleep(Duration::from_micros(h.random_below(30))).await;
        }
    }
    // Everything the task wrote is still there.
    for (k, v) in &model {
        if tree.get(&t, k).await.map_err(|e| e.to_string())?.as_ref() != Some(v) {
            return Err(format!("{k:?} lost"));
        }
    }
    Ok(())
}

fn sim_workload(sim: &mut Sim, capacity: usize) -> Result<(), String> {
    workload(sim, capacity, false, false)
}

fn workload(sim: &mut Sim, capacity: usize, read_ahead: bool, sorted: bool) -> Result<(), String> {
    let h = sim.handle();
    h.set_no_await_check(held_latches);
    let fs = sim.fs();
    let (t, tree) = h
        .block_on(create(&fs, ROOT, capacity))
        .map_err(|e| e.to_string())??;
    let t = Rc::new(t);
    let tasks: Vec<_> = (0..TASKS)
        .map(|task| {
            h.spawn(worker(
                Rc::clone(&t),
                tree,
                task,
                h.clone(),
                read_ahead,
                sorted,
            ))
        })
        .collect();
    for task in tasks {
        h.block_on(task).map_err(|e| e.to_string())??;
    }
    let all = h
        .block_on(contents(&t, &tree))
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    if held_latches() != 0 {
        return Err("latches still held".into());
    }
    // The tree survives a checkpoint, a clean reopen and recovery.
    h.block_on(t.checkpoint())
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    drop(t);
    let t = h
        .block_on(reopen(&fs, ROOT, capacity))
        .map_err(|e| e.to_string())??;
    let again = h
        .block_on(contents(&t, &tree))
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    if again != all {
        return Err("contents changed across a reopen".into());
    }
    Ok(())
}

fn runs(default: u64) -> u64 {
    std::env::var(urdr_sim::runner::RUNS_ENV)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[test]
fn simulation_with_8_page_cache() {
    Runner::new("btree_sim_8")
        .runs(runs(40))
        .run(|sim| sim_workload(sim, 8));
}

/// Seeds that once failed with "buffer pool exhausted": the clock hand
/// counted write-backs of pages other tasks kept changing as idle steps and
/// gave up while it could still make room.
#[test]
fn eviction_does_not_give_up_while_writing_back() {
    for seed in [0x323d_1811_be3c_b6fd, 0xca4d_5108_7a02_5c97] {
        if let Err(f) =
            urdr_sim::runner::run_seed("btree_sim_8", seed, &FaultConfig::default(), |sim| {
                sim_workload(sim, 8)
            })
        {
            panic!("{f}");
        }
    }
}

#[test]
fn simulation_with_64_page_cache() {
    Runner::new("btree_sim_64")
        .runs(runs(40))
        .run(|sim| sim_workload(sim, 64));
}

#[test]
fn simulation_with_whole_tree_cached() {
    Runner::new("btree_sim_all")
        .runs(runs(40))
        .run(|sim| sim_workload(sim, 1 << 16));
}

/// Reading pages ahead (`BTree::prefetch`) while other tasks split, merge
/// and evict them changes nothing the tasks see.
#[test]
fn simulation_with_read_ahead() {
    Runner::new("btree_sim_read_ahead_8")
        .runs(runs(40))
        .run(|sim| workload(sim, 8, true, false));
    Runner::new("btree_sim_read_ahead_64")
        .runs(runs(40))
        .run(|sim| workload(sim, 64, true, false));
}

/// After reading ahead for some keys, getting and putting them reads
/// (almost) nothing more from the disk.
#[test]
fn simulation_with_sorted_puts() {
    Runner::new("btree_sim_sorted_8")
        .runs(runs(40))
        .run(|sim| workload(sim, 8, false, true));
    Runner::new("btree_sim_sorted_64")
        .runs(runs(40))
        .run(|sim| workload(sim, 64, true, true));
}

#[test]
fn read_ahead_brings_in_the_pages_writes_need() {
    let sim = Sim::new(5);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 256).await.unwrap();
            for n in 0..20_000u64 {
                let k = key_of(n.wrapping_mul(7919) % 20_000, 0);
                tree.put(&t, &k, &value_of(n, 1, 200)).await.unwrap();
            }
            t.checkpoint().await.unwrap();
            // Push the tree out of the pool with another one.
            let other = BTree::create(&t).await.unwrap();
            for n in 0..5_000u64 {
                other
                    .put(&t, &key_of(n, 1), &value_of(n, 1, 200))
                    .await
                    .unwrap();
            }
            let keys: Vec<Vec<u8>> = (0..40u64).map(|n| key_of(n * 487, 0)).collect();
            let refs: Vec<&[u8]> = keys.iter().map(Vec::as_slice).collect();
            let before = t.buffers().stats().misses;
            tree.prefetch(&t, &refs).await.unwrap();
            let read = t.buffers().stats().misses - before;
            assert!(read > 20, "read ahead {read} pages");
            let after = t.buffers().stats().misses;
            for (i, k) in keys.iter().enumerate() {
                assert!(tree.get(&t, k).await.unwrap().is_some());
                tree.put(&t, k, &value_of(i as u64, 2, 200)).await.unwrap();
            }
            // Without the read ahead each key misses its leaf; with it,
            // only an inner page the clock evicted while the leaves came
            // in may be read again.
            let missed = t.buffers().stats().misses - after;
            assert!(missed <= 4, "{missed} pages read after the read ahead");
        })
        .unwrap();
}

/// A scan that reads ahead as it goes waits for hardly any page by
/// itself, and the read ahead covers the whole tree, once.
#[test]
fn read_ahead_of_a_scan_brings_in_the_next_leaves() {
    let sim = Sim::new(6);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 256).await.unwrap();
            for n in 0..20_000u64 {
                let k = key_of(n.wrapping_mul(7919) % 20_000, 0);
                tree.put(&t, &k, &value_of(n, 1, 200)).await.unwrap();
            }
            t.checkpoint().await.unwrap();
            let mut from = Vec::new();
            let (mut seen, mut rounds, mut alone) = (0, 0, 0);
            loop {
                let until = tree.prefetch_from(&t, &from, 32).await.unwrap();
                let before = t.buffers().stats().misses;
                tree.scan(&t, &from, |k, _| {
                    let within = until.as_ref().is_none_or(|u| k <= u.as_slice());
                    seen += usize::from(within);
                    within
                })
                .await
                .unwrap();
                alone += t.buffers().stats().misses - before;
                rounds += 1;
                let Some(until) = until else { break };
                from = until;
                from.push(0);
            }
            assert_eq!(seen, 20_000);
            assert!(rounds > 10, "{rounds} rounds");
            // Each scan looks one leaf past what was read ahead, and an
            // inner page may have been evicted.
            assert!(alone <= 2 * rounds, "{alone} pages read by the scans");

            // A tree of one leaf has nothing to read ahead.
            let small = BTree::create(&t).await.unwrap();
            small.put(&t, b"k", b"v").await.unwrap();
            assert_eq!(small.prefetch_from(&t, b"", 32).await.unwrap(), None);
        })
        .unwrap();
}

#[test]
fn simulation_runs_are_deterministic() {
    Runner::new("btree_sim_determinism")
        .runs(10)
        .check_determinism(true)
        .run(|sim| sim_workload(sim, 8));
}

#[test]
fn large_tree_grows_several_levels() {
    let sim = Sim::new(3);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 32).await.unwrap();
            let mut model = BTreeMap::new();
            for n in 0..20_000u64 {
                let k = key_of(n.wrapping_mul(7919) % 20_000, 0);
                let v = value_of(n, 1, 200);
                tree.put(&t, &k, &v).await.unwrap();
                model.insert(k, v);
            }
            assert_eq!(contents(&t, &tree).await.unwrap(), model);
            // Inner pages split too: the root is two levels above the leaves.
            let level = t.buffers().read(tree.root(), |b| b[40]).await.unwrap();
            assert!(level >= 2, "root level {level}");
            // Delete most keys: emptied leaves are freed and the rest stay.
            let keys: Vec<_> = model.keys().cloned().collect();
            for k in keys.iter().filter(|k| k[10] % 10 != 0) {
                assert!(tree.delete(&t, k).await.unwrap());
                model.remove(k);
            }
            assert_eq!(contents(&t, &tree).await.unwrap(), model);
            for (k, v) in &model {
                assert_eq!(tree.get(&t, k).await.unwrap().as_ref(), Some(v));
            }
            assert!(t.buffers().stats().evictions > 0);
        })
        .unwrap();
}

/// A page is checked in full once for each version of its bytes: reads
/// of an unchanged tree check nothing again, and a put or delete costs one
/// check, of the leaf it changed, however many times the walk, the latch
/// and the change look at pages (decision `page-check-once`).
#[test]
fn pages_are_checked_once_per_version() {
    let sim = Sim::new(11);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            // The whole tree stays in memory.
            let (t, tree) = create(&fs, ROOT, 4096).await.unwrap();
            let keys: Vec<Vec<u8>> = (0..3_000u64).map(|n| key_of(n, 0)).collect();
            for (n, k) in keys.iter().enumerate() {
                tree.put(&t, k, &value_of(n as u64, 1, 100)).await.unwrap();
            }
            let pages = tree.pages(&t).await.unwrap().len() as u64;
            assert!(pages > 30, "{pages} pages");
            // Reading everything checks each page at most once more (the
            // leaves changed last by the puts above)...
            let before = t.node_checks();
            for (n, k) in keys.iter().enumerate() {
                let v = tree.get(&t, k).await.unwrap();
                assert_eq!(v, Some(value_of(n as u64, 1, 100)));
            }
            assert!(t.node_checks() - before <= pages);
            // ...and reading it all again, by key and by scan, checks
            // nothing at all.
            let before = t.node_checks();
            for k in &keys {
                assert!(tree.get(&t, k).await.unwrap().is_some());
            }
            assert_eq!(contents(&t, &tree).await.unwrap().len(), keys.len());
            assert_eq!(
                t.node_checks(),
                before,
                "an unchanged page was checked again"
            );
            // Replacing values of the same size splits nothing: each put
            // changes one leaf, which is checked once when it is next
            // looked at. Without the mark each put checked every page on
            // its way down and its leaf three times more.
            let before = t.node_checks();
            for (n, k) in keys.iter().enumerate() {
                tree.put(&t, k, &value_of(n as u64, 2, 100)).await.unwrap();
            }
            let checks = t.node_checks() - before;
            assert!(
                checks <= keys.len() as u64,
                "{checks} checks for {} puts",
                keys.len()
            );
            // The same for a put after a get of the same key, which is how
            // a transaction writes.
            let before = t.node_checks();
            for (n, k) in keys.iter().enumerate() {
                assert!(tree.get(&t, k).await.unwrap().is_some());
                tree.put(&t, k, &value_of(n as u64, 3, 100)).await.unwrap();
            }
            let checks = t.node_checks() - before;
            assert!(
                checks <= keys.len() as u64,
                "{checks} checks for {} puts",
                keys.len()
            );
            // Deletes that empty no leaf.
            let before = t.node_checks();
            let mut deleted = 0;
            for k in keys.iter().step_by(7) {
                assert!(tree.delete(&t, k).await.unwrap());
                deleted += 1;
            }
            let checks = t.node_checks() - before;
            assert!(
                checks <= deleted + 1,
                "{checks} checks for {deleted} deletes"
            );
            for (n, k) in keys.iter().enumerate() {
                let want = (n % 7 != 0).then(|| value_of(n as u64, 3, 100));
                assert_eq!(tree.get(&t, k).await.unwrap(), want);
            }
        })
        .unwrap();
}

/// The checked mark never hides damage: a page damaged by a change is
/// checked again before anyone trusts it, in memory and after it was
/// written out and read back, and so is a page once it is repaired.
#[test]
fn damage_is_found_on_pages_that_were_checked_before() {
    use urdr_storage_api::{PAGE_HEADER_SIZE, PageId};
    use urdr_storage_page::node::NodeRef;
    let sim = Sim::new(12);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 16).await.unwrap();
            let keys: Vec<Vec<u8>> = (0..3_000u64).map(|n| key_of(n, 0)).collect();
            for (n, k) in keys.iter().enumerate() {
                tree.put(&t, k, &value_of(n as u64, 1, 100)).await.unwrap();
            }
            // A leaf away from both ends, a key on it and its upper fence.
            let mut leaf: Option<(PageId, Vec<u8>, Vec<u8>)> = None;
            for id in tree.pages(&t).await.unwrap() {
                let found = t
                    .buffers()
                    .read(id, |b| {
                        let n = NodeRef::from_bytes(b).unwrap();
                        (n.level() == 0 && !n.lower().is_empty() && !n.upper().is_empty())
                            .then(|| (n.key(n.len() / 2), n.upper().to_vec()))
                    })
                    .await
                    .unwrap();
                if let Some((key, upper)) = found {
                    leaf = Some((id, key, upper));
                    break;
                }
            }
            let (leaf, key, upper) = leaf.unwrap();
            // The keys on the leaves after it.
            let others: Vec<&Vec<u8>> = keys.iter().filter(|k| **k > upper).collect();
            assert!(others.len() > 500, "{} keys after the leaf", others.len());
            // Checked and trusted.
            assert!(tree.get(&t, &key).await.unwrap().is_some());
            assert!(tree.get(&t, &key).await.unwrap().is_some());

            // Damage it through a latch, as a faulty change would: the
            // slot count now points far outside the page.
            let slot_count = PAGE_HEADER_SIZE..PAGE_HEADER_SIZE + 2;
            let good = {
                let mut p = t.buffers().fix_exclusive(leaf).await.unwrap();
                let good = p.bytes()[slot_count.clone()].to_vec();
                p.bytes_mut()[slot_count.clone()].copy_from_slice(&[0xff, 0xff]);
                good
            };
            let damaged = |r: Result<Option<Vec<u8>>, StorageError>| match r {
                Err(e) => e.to_string().contains("B+tree"),
                Ok(_) => false,
            };
            assert!(
                damaged(tree.get(&t, &key).await),
                "damage in memory was trusted"
            );
            assert!(tree.put(&t, &key, b"x").await.is_err());
            assert!(tree.delete(&t, &key).await.is_err());
            // Other leaves still work.
            assert!(tree.get(&t, others[0]).await.unwrap().is_some());

            // Written out, pushed out of the 16-page cache and read back.
            t.checkpoint().await.unwrap();
            let misses = t.buffers().stats().misses;
            for k in &others {
                assert!(tree.get(&t, k).await.unwrap().is_some());
            }
            assert!(t.buffers().stats().misses > misses + 16);
            assert!(
                damaged(tree.get(&t, &key).await),
                "damage from disk was trusted"
            );

            // Repaired: checked again, and good again.
            {
                let mut p = t.buffers().fix_exclusive(leaf).await.unwrap();
                p.bytes_mut()[slot_count].copy_from_slice(&good);
            }
            assert!(tree.get(&t, &key).await.unwrap().is_some());
            tree.put(&t, &key, b"x").await.unwrap();
            assert_eq!(
                tree.get(&t, &key).await.unwrap().as_deref(),
                Some(&b"x"[..])
            );
        })
        .unwrap();
}

/// Keys that arrive in order in several places of the tree at once, like
/// the entries of each new document under every path of an index, leave
/// the pages behind them nearly full: a page splits where they arrive, not
/// in its middle.
#[test]
fn keys_arriving_in_order_in_many_places_fill_pages() {
    use urdr_storage_api::{PAGE_SIZE, StorageBackend};
    let sim = Sim::new(5);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 256).await.unwrap();
            let before = t.buffers().backend().page_count();
            let mut model = BTreeMap::new();
            let mut bytes = 0;
            for n in 0..4_000u64 {
                for stream in 0..16u8 {
                    let mut k = vec![stream];
                    k.extend_from_slice(&n.to_be_bytes());
                    let v = value_of(n, u64::from(stream), 40);
                    bytes += k.len() + v.len();
                    tree.put(&t, &k, &v).await.unwrap();
                    model.insert(k, v);
                }
            }
            assert_eq!(contents(&t, &tree).await.unwrap(), model);
            let pages = t.buffers().backend().page_count() - before;
            // Entries take their bytes plus a 12-byte slot; at half-full
            // pages this would need more than 1.6 times as many pages.
            let full = (bytes + model.len() * 12) / PAGE_SIZE;
            assert!(
                (pages as usize) < full * 13 / 10,
                "{pages} pages for {full} pages of entries"
            );
        })
        .unwrap();
}

/// A scan over leaves of hundreds of small entries gives the same entries
/// wherever it starts, ends or is stopped, though it copies them out in
/// growing batches: a stop just before, at or after a batch boundary, and
/// a full scan that crosses many leaves.
#[test]
fn scans_stop_where_asked() {
    use urdr_bufmgr::btree::FIRST_BATCH;
    let sim = Sim::new(6);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 64).await.unwrap();
            let mut model = BTreeMap::new();
            for n in 0..5_000u64 {
                let k = key_of(n * 2, 0);
                let v = value_of(n, 1, 4);
                tree.put(&t, &k, &v).await.unwrap();
                model.insert(k, v);
            }
            assert_eq!(contents(&t, &tree).await.unwrap(), model);
            let b = FIRST_BATCH;
            let limits = [
                1,
                b - 1,
                b,
                b + 1,
                3 * b,
                3 * b + 1,
                7 * b,
                7 * b + 1,
                1_000,
                10_000,
            ];
            for from in [0, 1, 37, 2_000, 9_998, 10_000] {
                for to in [
                    None,
                    Some(from),
                    Some(from + 1),
                    Some(from + 64),
                    Some(6_000),
                ] {
                    for limit in limits {
                        let (from, to) = (key_of(from, 0), to.map(|n| key_of(n, 0)));
                        let mut got = Vec::new();
                        tree.scan_range(&t, &from, to.as_deref(), |k, v| {
                            got.push((k.to_vec(), v.to_vec()));
                            got.len() < limit
                        })
                        .await
                        .unwrap();
                        let want: Vec<_> = model
                            .range(from.clone()..)
                            .take_while(|(k, _)| to.as_ref().is_none_or(|to| *k < to))
                            .take(limit)
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect();
                        assert!(
                            got == want,
                            "{from:?}..{to:?}, {limit}: {} entries, want {}",
                            got.len(),
                            want.len()
                        );
                    }
                }
            }
        })
        .unwrap();
}

#[test]
fn oversized_entry_is_an_error() {
    let sim = Sim::new(4);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 16).await.unwrap();
            let err = tree.put(&t, b"k", &vec![0u8; 2000]).await.unwrap_err();
            assert!(matches!(err, StorageError::Io(ref e) if e.kind() == std::io::ErrorKind::InvalidInput));
            assert_eq!(tree.get(&t, b"k").await.unwrap(), None);
        })
        .unwrap();
}

// ---------------------------------------------------------------------------
// Crash suite.

#[derive(Debug, Clone)]
enum Op {
    Put(Vec<u8>, Vec<u8>),
    Del(Vec<u8>),
}

#[derive(Default)]
struct Model {
    base: BTreeMap<Vec<u8>, Vec<u8>>,
    ops: Vec<Op>,
    /// How many of them have returned.
    done: usize,
    acked: usize,
}

fn apply(state: &mut BTreeMap<Vec<u8>, Vec<u8>>, op: &Op) {
    match op {
        Op::Put(k, v) => {
            state.insert(k.clone(), v.clone());
        }
        Op::Del(k) => {
            state.remove(k);
        }
    }
}

const CRASH_CAPACITY: usize = 16;
const CYCLES: u32 = 3;

/// What a crash run does beside single puts and deletes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    /// Batches of sorted puts.
    Sorted,
    /// Checkpoints in tasks of their own.
    Beside,
}

fn crash_cycle(
    sim: &Sim,
    t: T,
    tree: BTree,
    model: &Rc<RefCell<Model>>,
    kind: Kind,
) -> Result<(), String> {
    let h = sim.handle();
    let t = Rc::new(t);
    let sorted = kind == Kind::Sorted;
    if kind == Kind::Beside {
        // Checkpoints that go on while the tree changes, and beside those
        // that the task below takes.
        for _ in 0..2 {
            let (t, model, h2) = (Rc::clone(&t), Rc::clone(model), h.clone());
            h.spawn(async move {
                loop {
                    h2.sleep(Duration::from_micros(h2.random_below(3000))).await;
                    let n = model.borrow().done;
                    if t.checkpoint().await.is_err() {
                        return;
                    }
                    let mut m = model.borrow_mut();
                    m.acked = m.acked.max(n);
                }
            });
        }
    }
    {
        let (t, model, h2) = (Rc::clone(&t), Rc::clone(model), h.clone());
        h.spawn(async move {
            let mut version = 0u64;
            loop {
                let roll = h2.random_below(100);
                let n = h2.random_below(600);
                let k = key_of(n, 0);
                if sorted && roll < 30 {
                    // A sorted batch, long enough to span leaves and
                    // splits. Its puts go in the model first: a crash may
                    // cut it anywhere, and what survives must be a prefix.
                    let mut batch: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
                    for _ in 0..1 + h2.random_below(120) {
                        let n = h2.random_below(600);
                        version += 1;
                        batch.insert(
                            key_of(n, 0),
                            value_of(n, version, h2.random_below(200) as usize),
                        );
                    }
                    model
                        .borrow_mut()
                        .ops
                        .extend(batch.iter().map(|(k, v)| Op::Put(k.clone(), v.clone())));
                    let items: Vec<(&[u8], &[u8])> = batch
                        .iter()
                        .map(|(k, v)| (k.as_slice(), v.as_slice()))
                        .collect();
                    if tree.put_sorted(&t, &items).await.is_err() {
                        return;
                    }
                } else if roll < 60 {
                    version += 1;
                    let v = value_of(n, version, h2.random_below(200) as usize);
                    // A checkpoint beside it may make the put durable
                    // before it returns, so the model has it first.
                    let op = Op::Put(k.clone(), v.clone());
                    if kind == Kind::Beside {
                        model.borrow_mut().ops.push(op.clone());
                    }
                    if tree.put(&t, &k, &v).await.is_err() {
                        return;
                    }
                    if kind != Kind::Beside {
                        model.borrow_mut().ops.push(op);
                    }
                } else if roll < 85 {
                    let op = Op::Del(k.clone());
                    if kind == Kind::Beside {
                        model.borrow_mut().ops.push(op.clone());
                    }
                    if tree.delete(&t, &k).await.is_err() {
                        return;
                    }
                    if kind != Kind::Beside {
                        model.borrow_mut().ops.push(op);
                    }
                } else if roll < 97 {
                    let n = model.borrow().ops.len();
                    if t.flush_log().await.is_err() {
                        return;
                    }
                    model.borrow_mut().acked = n;
                } else {
                    let n = model.borrow().ops.len();
                    if t.checkpoint().await.is_err() {
                        return;
                    }
                    model.borrow_mut().acked = n;
                }
                {
                    let mut m = model.borrow_mut();
                    m.done = m.ops.len();
                }
                if h2.random_below(4) == 0 {
                    h2.sleep(Duration::from_micros(h2.random_below(100))).await;
                }
            }
        });
    }
    let run = Duration::from_micros(h.random_below(40_000));
    h.run_for(run).map_err(|e| e.to_string())?;
    drop(t);
    sim.crash();
    Ok(())
}

fn retry<V, Fut>(sim: &Sim, op: impl Fn() -> Fut) -> Result<V, String>
where
    Fut: std::future::Future<Output = Result<V, String>>,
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

fn crash_workload(sim: &mut Sim, kind: Kind) -> Result<(), String> {
    sim.handle().set_no_await_check(held_latches);
    let fs = sim.fs();
    // A database whose creation failed was never acknowledged: start again
    // in a fresh directory.
    let mut created = None;
    for attempt in 0..20 {
        let root = format!("{ROOT}{attempt}");
        match sim
            .handle()
            .block_on(create(&fs, &root, CRASH_CAPACITY))
            .map_err(|e| e.to_string())?
        {
            Ok(db) => {
                created = Some((root, db));
                break;
            }
            Err(e) if e.starts_with("io:") => sim.crash(),
            Err(e) => return Err(e),
        }
    }
    let (root, (t, tree)) = created.ok_or("too many I/O failures creating the database")?;
    let model = Rc::new(RefCell::new(Model::default()));
    crash_cycle(sim, t, tree, &model, kind)?;
    for cycle in 0..CYCLES {
        let t = retry(sim, || {
            let (fs, root) = (fs.clone(), root.clone());
            async move { reopen(&fs, &root, CRASH_CAPACITY).await }
        })
        .map_err(|e| format!("cycle {cycle}: recovery failed: {e}"))?;
        let found = sim
            .handle()
            .block_on(contents(&t, &tree))
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("cycle {cycle}: scan after recovery: {e}"))?;
        {
            let m = model.borrow();
            let mut state = m.base.clone();
            let mut ok = false;
            for (n, op) in m.ops.iter().enumerate() {
                if n >= m.acked && state == found {
                    ok = true;
                    break;
                }
                apply(&mut state, op);
            }
            if !ok && state != found {
                let mut st = m.base.clone();
                let mut best = (usize::MAX, 0, String::new());
                for n in 0..=m.ops.len() {
                    let d: Vec<_> = st
                        .iter()
                        .filter(|(k, v)| found.get(*k) != Some(*v))
                        .map(|(k, v)| {
                            format!(
                                "want {:?}={:?} got {:?}",
                                String::from_utf8_lossy(k),
                                v.get(..12),
                                found.get(k).map(|v| v.get(..12).map(<[u8]>::to_vec))
                            )
                        })
                        .chain(
                            found
                                .iter()
                                .filter(|(k, _)| !st.contains_key(*k))
                                .map(|(k, _)| format!("extra {:?}", String::from_utf8_lossy(k))),
                        )
                        .collect();
                    if n >= m.acked && d.len() < best.0 {
                        best = (d.len(), n, d.join("\n"));
                    }
                    if n < m.ops.len() {
                        apply(&mut st, &m.ops[n]);
                    }
                }
                eprintln!(
                    "ops {} done {} acked {} best {} at {}\n{}",
                    m.ops.len(),
                    m.done,
                    m.acked,
                    best.0,
                    best.1,
                    best.2.lines().take(30).collect::<Vec<_>>().join("\n")
                );
                return Err(format!(
                    "cycle {cycle}: recovered tree matches no prefix of the {} operations that includes the {} acknowledged",
                    m.ops.len(),
                    m.acked
                ));
            }
        }
        for (k, v) in &found {
            let got = sim
                .handle()
                .block_on(tree.get(&t, k))
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            if got.as_ref() != Some(v) {
                return Err(format!("cycle {cycle}: get disagrees with scan for {k:?}"));
            }
        }
        {
            let mut m = model.borrow_mut();
            m.base = found;
            m.ops.clear();
            m.done = 0;
            m.acked = 0;
        }
        crash_cycle(sim, t, tree, &model, kind)?;
    }
    Ok(())
}

#[test]
fn tree_survives_crashes() {
    Runner::new("btree_survives_crashes")
        .runs(runs(300))
        .faults(FaultConfig::default())
        .run(|sim| crash_workload(sim, Kind::Plain));
}

#[test]
fn tree_survives_failed_syncs() {
    Runner::new("btree_survives_failed_syncs")
        .runs(runs(300) / 5)
        .faults(FaultConfig {
            sync_error: 0.02,
            ..FaultConfig::default()
        })
        .run(|sim| crash_workload(sim, Kind::Plain));
}

#[test]
fn tree_crash_runs_are_deterministic() {
    Runner::new("btree_crash_runs_are_deterministic")
        .runs(10)
        .check_determinism(true)
        .run(|sim| crash_workload(sim, Kind::Plain));
}

#[test]
fn tree_survives_crashes_during_sorted_puts() {
    Runner::new("btree_survives_crashes_during_sorted_puts")
        .runs(runs(300))
        .faults(FaultConfig::default())
        .run(|sim| crash_workload(sim, Kind::Sorted));
}

#[test]
fn tree_survives_crashes_during_checkpoints_beside_changes() {
    Runner::new("btree_survives_crashes_during_checkpoints_beside_changes")
        .runs(runs(300))
        .faults(FaultConfig::default())
        .run(|sim| crash_workload(sim, Kind::Beside));
}

#[test]
fn changes_on_both_sides_of_a_checkpoint_survive_a_crash() {
    let sim = Sim::new(5);
    let fs = sim.fs();
    let tree = sim
        .handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 16).await.unwrap();
            tree.put(&t, b"a", b"1").await.unwrap();
            t.checkpoint().await.unwrap();
            tree.put(&t, b"b", b"2").await.unwrap();
            t.flush_log().await.unwrap();
            tree
        })
        .unwrap();
    sim.crash();
    let t = sim
        .handle()
        .block_on(reopen(&fs, ROOT, 16))
        .unwrap()
        .unwrap();
    let all = sim.handle().block_on(contents(&t, &tree)).unwrap().unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(BTree::open(tree.root()), tree);
}

// ---------------------------------------------------------------------------
// Bulk loads.

/// Keys in groups that share a long prefix, of varying lengths, so that a
/// page ending where one group meets the next gets a shorter shared prefix
/// than the builder estimated.
fn bulk_entries(seed: u64, count: u64) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut model = BTreeMap::new();
    for n in 0..count {
        let r = next();
        let group = (r % 7) as u8;
        let mut k = vec![group; 1 + (r >> 8) as usize % 40];
        k.extend_from_slice(&(n * 3).to_be_bytes()[(r >> 16) as usize % 6..]);
        let v = value_of(n, r, (r >> 24) as usize % 300);
        model.insert(k, v);
    }
    model.into_iter().collect()
}

#[test]
fn bulk_load_builds_a_working_tree() {
    use urdr_bufmgr::btree::BulkLoad;
    use urdr_storage_api::{PAGE_SIZE, StorageBackend};
    for (seed, count) in [(1, 0), (2, 1), (3, 30), (4, 3_000), (5, 20_000)] {
        let sim = Sim::new(seed);
        let fs = sim.fs();
        let entries = bulk_entries(seed, count);
        let (tree, mut model) = sim
            .handle()
            .block_on(async {
                let (t, tree) = create(&fs, ROOT, 32).await.unwrap();
                let before = t.buffers().backend().page_count();
                let mut load = BulkLoad::new(&t, tree).await.unwrap();
                for (k, v) in &entries {
                    load.push(&t, k, v).await.unwrap();
                }
                load.finish(&t).await.unwrap();
                let model: BTreeMap<_, _> = entries.iter().cloned().collect();
                assert_eq!(contents(&t, &tree).await.unwrap(), model, "seed {seed}");
                for (k, v) in &model {
                    assert_eq!(tree.get(&t, k).await.unwrap().as_ref(), Some(v));
                }
                // Pages are about as full as in-order puts leave them.
                let pages = (t.buffers().backend().page_count() - before) as usize;
                let bytes: usize = entries.iter().map(|(k, v)| k.len() + v.len() + 12).sum();
                assert!(
                    pages <= bytes / PAGE_SIZE * 13 / 10 + 2,
                    "{pages} pages for {bytes} bytes"
                );
                if count >= 20_000 {
                    let level = t.buffers().read(tree.root(), |b| b[40]).await.unwrap();
                    assert!(level >= 2, "root level {level}");
                }
                // The tree takes logged changes like any other once its
                // pages are checkpointed.
                t.checkpoint().await.unwrap();
                let mut model = model;
                for (i, (k, _)) in entries.iter().enumerate().step_by(3) {
                    if i % 2 == 0 {
                        assert!(tree.delete(&t, k).await.unwrap());
                        model.remove(k);
                    } else {
                        let v = value_of(i as u64, 9, 50);
                        tree.put(&t, k, &v).await.unwrap();
                        model.insert(k.clone(), v);
                    }
                }
                tree.put(&t, b"\xff new", b"after").await.unwrap();
                model.insert(b"\xff new".to_vec(), b"after".to_vec());
                t.flush_log().await.unwrap();
                (tree, model)
            })
            .unwrap();
        // A crash after the checkpoint keeps the loaded pages and the
        // logged changes after them.
        sim.crash();
        let t = sim
            .handle()
            .block_on(reopen(&fs, ROOT, 32))
            .unwrap()
            .unwrap();
        let all = sim.handle().block_on(contents(&t, &tree)).unwrap().unwrap();
        assert_eq!(all.len(), model.len(), "seed {seed}");
        assert!(all == std::mem::take(&mut model), "seed {seed}");
    }
}

#[test]
fn bulk_load_refuses_keys_out_of_order_and_full_trees() {
    use urdr_bufmgr::btree::BulkLoad;
    let sim = Sim::new(6);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 16).await.unwrap();
            let mut load = BulkLoad::new(&t, tree).await.unwrap();
            load.push(&t, b"b", b"1").await.unwrap();
            assert!(load.push(&t, b"b", b"2").await.is_err());
            assert!(load.push(&t, b"a", b"2").await.is_err());
            tree.put(&t, b"x", b"1").await.unwrap();
            assert!(BulkLoad::new(&t, tree).await.is_err());
        })
        .unwrap();
}

/// Changes that were not logged are whole after a checkpoint, and what is
/// changed after a reopen survives a crash.
#[test]
fn unlogged_changes_last_once_checkpointed() {
    let sim = Sim::new(8);
    let fs = sim.fs();
    let h = sim.handle();
    let entries = bulk_entries(8, 6_000);
    let mut model = BTreeMap::new();
    let tree = h
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 32).await.unwrap();
            t.stop_logging();
            let logged = t.wal().end_lsn();
            for (i, (k, v)) in entries.iter().enumerate() {
                if i % 3 == 0 {
                    tree.put_sorted(&t, &[(k, v)]).await.unwrap();
                } else {
                    tree.put(&t, k, v).await.unwrap();
                }
                model.insert(k.clone(), v.clone());
                if i % 5 == 0 {
                    let gone = &entries[i / 2].0;
                    assert_eq!(
                        tree.delete(&t, gone).await.unwrap(),
                        model.remove(gone).is_some()
                    );
                }
            }
            let pages = tree.pages(&t).await.unwrap().len();
            // Only the files' own pages, such as the space map, are logged.
            let logged = t.wal().end_lsn().0 - logged.0;
            assert!(pages > 50 && logged < 1024 * pages as u64, "{logged}");
            t.checkpoint().await.unwrap();
            tree
        })
        .unwrap();
    for round in 0..2u64 {
        sim.crash();
        h.block_on(async {
            let t = reopen(&fs, ROOT, 32).await.unwrap();
            assert!(contents(&t, &tree).await.unwrap() == model, "{round}");
            for (i, (k, _)) in entries.iter().enumerate().skip(round as usize).step_by(7) {
                let v = value_of(i as u64, round, 50);
                tree.put(&t, k, &v).await.unwrap();
                model.insert(k.clone(), v);
            }
            t.flush_log().await.unwrap();
        })
        .unwrap();
    }
    sim.crash();
    let t = h.block_on(reopen(&fs, ROOT, 32)).unwrap().unwrap();
    assert!(h.block_on(contents(&t, &tree)).unwrap().unwrap() == model);
}

#[test]
fn a_bulk_loaded_tree_replaces_a_tree_under_its_root() {
    use urdr_bufmgr::btree::BulkLoad;
    use urdr_storage_api::StorageBackend;
    let sim = Sim::new(7);
    let fs = sim.fs();
    let entries = bulk_entries(7, 5_000);
    let (tree, want) = sim
        .handle()
        .block_on(async {
            let (t, tree) = create(&fs, ROOT, 32).await.unwrap();
            for n in 0..3_000u64 {
                tree.put(&t, &key_of(n, 1), &value_of(n, 1, 60))
                    .await
                    .unwrap();
            }
            let old_pages = tree.pages(&t).await.unwrap();
            assert!(old_pages.len() > 10 && old_pages[0] == tree.root());
            let built = BTree::create(&t).await.unwrap();
            let mut load = BulkLoad::new(&t, built).await.unwrap();
            for (k, v) in &entries {
                load.push(&t, k, v).await.unwrap();
            }
            load.finish(&t).await.unwrap();
            t.checkpoint().await.unwrap();
            let count = t.buffers().backend().page_count();
            tree.replace_with(&t, built).await.unwrap();
            assert!(tree.replace_with(&t, tree).await.is_err());
            let want: BTreeMap<_, _> = entries.iter().cloned().collect();
            assert_eq!(contents(&t, &tree).await.unwrap(), want);
            // The old pages and the built root are free again: a tree as
            // big as the old one fits in them.
            let other = BTree::create(&t).await.unwrap();
            for n in 0..2_000u64 {
                other
                    .put(&t, &key_of(n, 2), &value_of(n, 2, 60))
                    .await
                    .unwrap();
            }
            assert!(t.buffers().backend().page_count() <= count + 2);
            t.flush_log().await.unwrap();
            (tree, want)
        })
        .unwrap();
    sim.crash();
    let t = sim
        .handle()
        .block_on(reopen(&fs, ROOT, 32))
        .unwrap()
        .unwrap();
    let all = sim.handle().block_on(contents(&t, &tree)).unwrap().unwrap();
    assert!(all == want);
}

// ---------------------------------------------------------------------------
// Sorted puts.

async fn put_sorted_against_puts(h: SimHandle, fs: SimFs) -> (BTreeMap<Vec<u8>, Vec<u8>>, BTree) {
    let (ta, a) = create(&fs, "/a", 16).await.unwrap();
    let (tb, b) = create(&fs, "/b", 16).await.unwrap();
    let space = 200 + h.random_below(3000);
    let mut version = 0u64;
    for round in 0..12 {
        let mut batch = Vec::new();
        for _ in 0..h.random_below(400) {
            let n = h.random_below(space);
            version += 1;
            // Every fourth round, values large enough to split a leaf
            // every few puts.
            let len = h.random_below(if round % 4 == 0 { 700 } else { 120 }) as usize;
            batch.push((key_of(n, (n % 3) as u8), value_of(n, version, len)));
        }
        // Sorted and distinct, as callers pass them; but one round in four
        // as they came, with repeats: the order only makes it faster.
        if round % 4 != 3 {
            batch.sort();
            batch.dedup_by(|x, y| x.0 == y.0);
        }
        if round == 5 {
            ta.checkpoint().await.unwrap();
            tb.checkpoint().await.unwrap();
        }
        let items: Vec<(&[u8], &[u8])> = batch
            .iter()
            .map(|(k, v)| (k.as_slice(), v.as_slice()))
            .collect();
        a.put_sorted(&ta, &items).await.unwrap();
        for (k, v) in &items {
            b.put(&tb, k, v).await.unwrap();
        }
        let want = contents(&tb, &b).await.unwrap();
        assert_eq!(contents(&ta, &a).await.unwrap(), want, "round {round}");

        let mut keys: Vec<Vec<u8>> = (0..h.random_below(300))
            .map(|_| {
                let n = h.random_below(space);
                key_of(n, (n % 3) as u8)
            })
            .collect();
        keys.sort();
        let refs: Vec<&[u8]> = keys.iter().map(Vec::as_slice).collect();
        let got = a.get_sorted(&ta, &refs).await.unwrap();
        assert_eq!(got.len(), keys.len());
        for (k, g) in keys.iter().zip(&got) {
            assert_eq!(
                g.as_ref(),
                want.get(k),
                "round {round}: get_sorted of {k:?}"
            );
        }
    }
    assert_eq!(held_latches(), 0);
    ta.flush_log().await.unwrap();
    (contents(&ta, &a).await.unwrap(), a)
}

#[test]
fn put_sorted_stores_what_a_loop_of_puts_stores() {
    for seed in 1..=40u64 {
        let sim = Sim::new(seed);
        let (h, fs) = (sim.handle(), sim.fs());
        let (want, tree) = sim
            .handle()
            .block_on(put_sorted_against_puts(h, fs.clone()))
            .unwrap();
        // The pages were never written since the last checkpoint: recovery
        // rebuilds the tree from the log.
        sim.crash();
        let t = sim
            .handle()
            .block_on(reopen(&fs, "/a", 16))
            .unwrap()
            .unwrap();
        let got = sim.handle().block_on(contents(&t, &tree)).unwrap().unwrap();
        assert_eq!(got, want, "seed {seed}: after recovery");
    }
}
