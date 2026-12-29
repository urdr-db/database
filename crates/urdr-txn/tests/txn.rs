//! P1-10 slice 1 tests: snapshot isolation, conflicts, abort, durability
//! and rollback after a crash.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use urdr_bufmgr::BufferConfig;
use urdr_sim::{FaultConfig, Runner, Sim, SimFs};
use urdr_txn::{Database, DbConfig, TxnError, VTree};
use urdr_wal::WalConfig;

const DIR: &str = "/db";
const ID: [u8; 16] = *b"txn-test-db!!!!!";

fn config(capacity: usize) -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 1024 * 1024,
        },
    }
}

fn run<T>(sim: &Sim, f: impl std::future::Future<Output = T>) -> T {
    sim.handle().block_on(f).unwrap()
}

async fn create(fs: &SimFs) -> Database<SimFs> {
    Database::create(fs, Path::new(DIR), ID, config(64))
        .await
        .unwrap()
}

async fn open(fs: &SimFs) -> Database<SimFs> {
    Database::open(fs, Path::new(DIR), config(64))
        .await
        .unwrap()
}

#[test]
fn snapshots_see_only_earlier_commits() {
    let sim = Sim::new(1);
    let fs = sim.fs();
    run(&sim, async {
        let db = create(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        let w = db.begin().await.unwrap();
        t.put(&w, b"a", b"1").await.unwrap();
        // Own writes are visible; others' uncommitted writes are not.
        assert_eq!(
            t.get(&db, w.snapshot(), b"a").await.unwrap(),
            Some(b"1".to_vec())
        );
        let before = db.snapshot();
        assert_eq!(t.get(&db, &before, b"a").await.unwrap(), None);
        w.commit().await.unwrap();
        assert_eq!(t.get(&db, &before, b"a").await.unwrap(), None);
        let after = db.snapshot();
        assert_eq!(t.get(&db, &after, b"a").await.unwrap(), Some(b"1".to_vec()));

        let w = db.begin().await.unwrap();
        t.put(&w, b"a", b"2").await.unwrap();
        t.put(&w, b"b", b"x").await.unwrap();
        w.commit().await.unwrap();
        let w = db.begin().await.unwrap();
        assert!(t.delete(&w, b"a").await.unwrap());
        assert!(!t.delete(&w, b"zz").await.unwrap());
        w.commit().await.unwrap();
        let last = db.snapshot();
        assert_eq!(t.get(&db, &before, b"a").await.unwrap(), None);
        assert_eq!(t.get(&db, &after, b"a").await.unwrap(), Some(b"1".to_vec()));
        assert_eq!(t.get(&db, &after, b"b").await.unwrap(), None);
        assert_eq!(t.get(&db, &last, b"a").await.unwrap(), None);
        assert_eq!(
            t.range(&db, &last, b"", None).await.unwrap(),
            vec![(b"b".to_vec(), b"x".to_vec())]
        );
    });
}

#[test]
fn concurrent_writers_conflict_instead_of_waiting() {
    let sim = Sim::new(2);
    let fs = sim.fs();
    run(&sim, async {
        let db = create(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        let a = db.begin().await.unwrap();
        let b = db.begin().await.unwrap();
        t.put(&a, b"k", b"a").await.unwrap();
        assert!(matches!(
            t.put(&b, b"k", b"b").await,
            Err(TxnError::WriteConflict)
        ));
        a.commit().await.unwrap();
        // b's snapshot predates a's commit: still a conflict.
        assert!(matches!(
            t.put(&b, b"k", b"b").await,
            Err(TxnError::WriteConflict)
        ));
        b.abort().await.unwrap();
        let c = db.begin().await.unwrap();
        t.put(&c, b"k", b"c").await.unwrap();
        c.commit().await.unwrap();
        assert_eq!(
            t.get(&db, &db.snapshot(), b"k").await.unwrap(),
            Some(b"c".to_vec())
        );
    });
}

#[test]
fn abort_and_drop_restore_older_versions() {
    let sim = Sim::new(3);
    let fs = sim.fs();
    run(&sim, async {
        let db = create(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        let w = db.begin().await.unwrap();
        t.put(&w, b"keep", b"v1").await.unwrap();
        w.commit().await.unwrap();

        let w = db.begin().await.unwrap();
        t.put(&w, b"keep", b"v2").await.unwrap();
        t.put(&w, b"new", b"n").await.unwrap();
        t.delete(&w, b"keep").await.unwrap();
        w.abort().await.unwrap();
        let s = db.snapshot();
        assert_eq!(t.get(&db, &s, b"keep").await.unwrap(), Some(b"v1".to_vec()));
        assert_eq!(t.get(&db, &s, b"new").await.unwrap(), None);
        assert_eq!(t.tree().get(db.trees(), b"new").await.unwrap(), None);

        {
            let w = db.begin().await.unwrap();
            t.put(&w, b"keep", b"v3").await.unwrap();
        }
        // The dropped transaction is rolled back at the next begin.
        let w = db.begin().await.unwrap();
        assert_eq!(
            t.get(&db, w.snapshot(), b"keep").await.unwrap(),
            Some(b"v1".to_vec())
        );
        t.put(&w, b"keep", b"v4").await.unwrap();
        w.commit().await.unwrap();
    });
}

#[test]
fn values_too_large_are_refused() {
    let sim = Sim::new(4);
    let fs = sim.fs();
    run(&sim, async {
        let db = create(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        let w = db.begin().await.unwrap();
        let max = VTree::max_value(3);
        t.put(&w, b"key", &vec![7; max]).await.unwrap();
        assert!(matches!(
            t.put(&w, b"key", &vec![7; max + 1]).await,
            Err(TxnError::TooLarge { .. })
        ));
        w.commit().await.unwrap();
    });
}

#[test]
fn reopen_keeps_commits_and_rolls_back_the_rest() {
    let sim = Sim::new(5);
    let fs = sim.fs();
    run(&sim, async {
        let db = create(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        for i in 0..200u32 {
            let w = db.begin().await.unwrap();
            t.put(&w, &i.to_be_bytes(), &[1; 300]).await.unwrap();
            w.commit().await.unwrap();
        }
        let w = db.begin().await.unwrap();
        t.put(&w, &5u32.to_be_bytes(), b"uncommitted")
            .await
            .unwrap();
        t.put(&w, b"zzz", b"uncommitted").await.unwrap();
        db.trees().flush_log().await.unwrap();
        std::mem::forget(w);
    });
    // A crash: the pages were never written, only the log.
    sim.crash();
    run(&sim, async {
        let db = open(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        let s = db.snapshot();
        let all = t.range(&db, &s, b"", None).await.unwrap();
        assert_eq!(all.len(), 200);
        assert!(all.iter().all(|(_, v)| v == &vec![1; 300]));
        assert_eq!(t.tree().get(db.trees(), b"zzz").await.unwrap(), None);
        // New transaction IDs never repeat old ones.
        let w = db.begin().await.unwrap();
        t.put(&w, &5u32.to_be_bytes(), b"after").await.unwrap();
        w.commit().await.unwrap();
        db.checkpoint().await.unwrap();
    });
    sim.crash();
    run(&sim, async {
        let db = open(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        assert_eq!(
            t.get(&db, &db.snapshot(), &5u32.to_be_bytes())
                .await
                .unwrap(),
            Some(b"after".to_vec())
        );
    });
}

/// Log of a transaction's records waiting in memory, not yet durable.
fn log_waiting(db: &Database<SimFs>) -> u64 {
    let wal = db.trees().wal();
    wal.end_lsn().0 - wal.durable_lsn().0
}

#[test]
fn a_large_transaction_keeps_little_of_its_log_in_memory() {
    let sim = Sim::new(6);
    let fs = sim.fs();
    let segment = config(64).wal.segment_size;
    run(&sim, async {
        // A cache large enough that no changed page is written back
        // before the commit: only the log's own bound flushes it.
        let db = Database::create(&fs, Path::new(DIR), ID, config(4096))
            .await
            .unwrap();
        let t = VTree::named(&db, "t").await.unwrap();
        let mut most = 0;
        let w = db.begin().await.unwrap();
        for i in 0..6000u32 {
            t.put(&w, &i.to_be_bytes(), &[1; 900]).await.unwrap();
            most = most.max(log_waiting(&db));
        }
        // Several segments of log were written, but at most two of them
        // waited in memory at any time.
        assert!(db.trees().wal().end_lsn().0 > 4 * segment);
        assert!(most < 2 * segment, "{most} bytes of log waited");
        w.commit().await.unwrap();
        // Uncommitted, with most of its log durable.
        let w = db.begin().await.unwrap();
        for i in 0..6000u32 {
            t.put(&w, &i.to_be_bytes(), &[2; 900]).await.unwrap();
        }
        t.put(&w, b"zzz", b"uncommitted").await.unwrap();
        std::mem::forget(w);
    });
    sim.crash();
    run(&sim, async {
        let db = Database::open(&fs, Path::new(DIR), config(4096))
            .await
            .unwrap();
        let t = VTree::named(&db, "t").await.unwrap();
        let all = t.range(&db, &db.snapshot(), b"", None).await.unwrap();
        assert_eq!(all.len(), 6000);
        assert!(all.iter().all(|(_, v)| v == &vec![1; 900]));
        // Rolling back that much keeps little log in memory too.
        let w = db.begin().await.unwrap();
        for i in 0..6000u32 {
            t.put(&w, &i.to_be_bytes(), &[3; 900]).await.unwrap();
        }
        w.abort().await.unwrap();
        // At most two segments, and the record that marks it aborted.
        let waiting = log_waiting(&db);
        assert!(
            waiting < 2 * segment + 4096,
            "{waiting} bytes of log waited"
        );
        let all = t.range(&db, &db.snapshot(), b"", None).await.unwrap();
        assert!(all.iter().all(|(_, v)| v == &vec![1; 900]));
    });
}

/// Crash suite: a worker commits transactions; a crash at a random moment
/// drops, tears and reorders unsynced writes. After recovery the database
/// must hold every acknowledged commit and nothing of any transaction that
/// did not commit.
#[test]
fn crashes_keep_acknowledged_commits_only() {
    Runner::new("txn-crash")
        .faults(FaultConfig::default())
        .run(|sim| {
            let fs = sim.fs();
            let h = sim.handle();
            h.block_on(async {
                create(&fs).await;
            })
            .map_err(|e| e.to_string())?;
            let mut acked: std::collections::BTreeMap<u32, u32> = Default::default();
            for round in 0..3u32 {
                let acked_now = std::rc::Rc::new(std::cell::RefCell::new(acked.clone()));
                let a2 = std::rc::Rc::clone(&acked_now);
                let fs2 = fs.clone();
                let h2 = h.clone();
                let worker = h.spawn(async move {
                    let Ok(db) = Database::open(&fs2, Path::new(DIR), config(16)).await else {
                        return;
                    };
                    let Ok(t) = VTree::named(&db, "t").await else {
                        return;
                    };
                    for i in 0..60u32 {
                        let Ok(w) = db.begin().await else { return };
                        let key = h2.random_below(40) as u32;
                        let val = round * 1000 + i;
                        if t.put(&w, &key.to_be_bytes(), &val.to_le_bytes())
                            .await
                            .is_err()
                        {
                            return;
                        }
                        if h2.random_chance(0.2) {
                            if w.abort().await.is_err() {
                                return;
                            }
                            continue;
                        }
                        if w.commit().await.is_err() {
                            return;
                        }
                        a2.borrow_mut().insert(key, val);
                        if h2.random_chance(0.05) && db.checkpoint().await.is_err() {
                            return;
                        }
                    }
                });
                let wait = h.random_below(15_000_000);
                h.block_on(h.sleep(std::time::Duration::from_nanos(wait)))
                    .map_err(|e| e.to_string())?;
                drop(worker);
                sim.crash();
                let got = h
                    .block_on(async {
                        let db = Database::open(&fs, Path::new(DIR), config(16)).await?;
                        let t = VTree::named(&db, "t").await?;
                        t.range(&db, &db.snapshot(), b"", None).await
                    })
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                let got: std::collections::BTreeMap<u32, u32> = got
                    .into_iter()
                    .map(|(k, v)| {
                        (
                            u32::from_be_bytes(k.try_into().unwrap()),
                            u32::from_le_bytes(v.try_into().unwrap()),
                        )
                    })
                    .collect();
                let acked_map = acked_now.borrow().clone();
                // Every acknowledged commit survives. A commit that was
                // durable but not yet acknowledged may also survive, so a
                // key may be newer than acknowledged, never older.
                for (k, v) in &acked_map {
                    let g = got.get(k).ok_or(format!("round {round}: key {k} lost"))?;
                    if g < v {
                        return Err(format!("round {round}: key {k} went back from {v} to {g}"));
                    }
                }
                for (k, g) in &got {
                    if g / 1000 > round || (!acked_map.contains_key(k) && g / 1000 != round) {
                        return Err(format!("round {round}: key {k} holds unexpected {g}"));
                    }
                }
                acked = got;
            }
            Ok(())
        });
}

// ---------------------------------------------------------------------------
// Sorted puts.

type Rows = Vec<(Vec<u8>, Vec<u8>)>;

async fn all(db: &Database<SimFs>, t: &VTree, s: &urdr_txn::Snapshot) -> Rows {
    t.range(db, s, b"", None).await.unwrap()
}

/// One transaction's writes to two trees: a loop of `put` on one, the same
/// writes as one `put_sorted` on the other. Each tree must look the same
/// to every snapshot, before and after the transaction ends.
async fn sorted_against_single(h: urdr_sim::SimHandle, fs: SimFs) {
    let db = create(&fs).await;
    let single = VTree::named(&db, "single").await.unwrap();
    let sorted = VTree::named(&db, "sorted").await.unwrap();
    let key = |n: u64| format!("key{n:05}").into_bytes();
    let space = 50 + h.random_below(1500);
    // Committed history: puts and deletes over a few transactions, large
    // values among them so that undo records spill over several pages.
    let mut snapshots = Vec::new();
    for round in 0..4u64 {
        let w = db.begin().await.unwrap();
        for _ in 0..h.random_below(300) {
            let k = key(h.random_below(space));
            if h.random_below(5) == 0 {
                single.delete(&w, &k).await.unwrap();
                sorted.delete(&w, &k).await.unwrap();
            } else {
                let v = vec![round as u8; h.random_below(600) as usize];
                single.put(&w, &k, &v).await.unwrap();
                sorted.put(&w, &k, &v).await.unwrap();
            }
        }
        w.commit().await.unwrap();
        snapshots.push(db.snapshot());
    }
    let w = db.begin().await.unwrap();
    // Some keys this transaction wrote already.
    for _ in 0..h.random_below(40) {
        let k = key(h.random_below(space));
        single.put(&w, &k, b"own").await.unwrap();
        sorted.put(&w, &k, b"own").await.unwrap();
    }
    let mut batch: std::collections::BTreeMap<Vec<u8>, Vec<u8>> = Default::default();
    for _ in 0..h.random_below(2500) {
        let k = key(h.random_below(space));
        batch.insert(k, vec![9; h.random_below(400) as usize]);
    }
    let items: Vec<(&[u8], &[u8])> = batch
        .iter()
        .map(|(k, v)| (k.as_slice(), v.as_slice()))
        .collect();
    for (k, v) in &items {
        single.put(&w, k, v).await.unwrap();
    }
    sorted.put_sorted(&w, &items).await.unwrap();
    assert_eq!(
        all(&db, &sorted, w.snapshot()).await,
        all(&db, &single, w.snapshot()).await
    );
    for s in &snapshots {
        assert_eq!(all(&db, &sorted, s).await, all(&db, &single, s).await);
    }
    let commit = h.random_below(2) == 0;
    if commit {
        w.commit().await.unwrap();
    } else {
        w.abort().await.unwrap();
    }
    let now = db.snapshot();
    let want = all(&db, &single, &now).await;
    assert_eq!(all(&db, &sorted, &now).await, want);
    if !commit {
        assert_eq!(want, all(&db, &single, &snapshots[3]).await);
    }
    for s in &snapshots {
        assert_eq!(all(&db, &sorted, s).await, all(&db, &single, s).await);
    }
}

#[test]
fn put_sorted_writes_what_a_loop_of_puts_writes() {
    for seed in 1..=24 {
        let sim = Sim::new(seed);
        let (h, fs) = (sim.handle(), sim.fs());
        run(&sim, sorted_against_single(h, fs));
    }
}

/// The record before a key is the last one of the range that ends there,
/// as every snapshot sees it, past records deleted or not there yet.
async fn before_against_range(h: urdr_sim::SimHandle, fs: SimFs) {
    let db = create(&fs).await;
    let t = VTree::named(&db, "t").await.unwrap();
    let key = |n: u64| format!("key{n:05}").into_bytes();
    let space = 20 + h.random_below(600);
    let mut snapshots = vec![db.snapshot()];
    for _ in 0..4 {
        let w = db.begin().await.unwrap();
        // Long runs of deleted records, too.
        let gone = h.random_below(space);
        for n in gone..(gone + h.random_below(200)).min(space) {
            t.delete(&w, &key(n)).await.unwrap();
        }
        for _ in 0..h.random_below(300) {
            let k = key(h.random_below(space));
            let v = vec![1; h.random_below(600) as usize];
            t.put(&w, &k, &v).await.unwrap();
        }
        w.commit().await.unwrap();
        snapshots.push(db.snapshot());
    }
    let w = db.begin().await.unwrap();
    for _ in 0..20 {
        t.put(&w, &key(h.random_below(space)), b"own")
            .await
            .unwrap();
        t.delete(&w, &key(h.random_below(space))).await.unwrap();
    }
    snapshots.push(w.snapshot().clone());
    for s in &snapshots {
        for _ in 0..40 {
            let k = key(h.random_below(space + 5));
            let from = match h.random_below(3) {
                0 => Vec::new(),
                _ => key(h.random_below(space)),
            };
            let want = t.range(&db, s, &from, Some(&k)).await.unwrap().pop();
            assert_eq!(t.before(&db, s, &from, &k).await.unwrap(), want);
        }
    }
    w.abort().await.unwrap();
}

#[test]
fn before_finds_what_a_range_ends_with() {
    for seed in 1..=24 {
        let sim = Sim::new(seed);
        let (h, fs) = (sim.handle(), sim.fs());
        run(&sim, before_against_range(h, fs));
    }
}

#[test]
fn put_sorted_conflicts_and_refuses_as_put_does() {
    let sim = Sim::new(6);
    let fs = sim.fs();
    run(&sim, async {
        let db = create(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        let items: [(&[u8], &[u8]); 3] = [(b"a", b"1"), (b"k", b"2"), (b"z", b"3")];
        let a = db.begin().await.unwrap();
        let b = db.begin().await.unwrap();
        t.put(&a, b"k", b"a").await.unwrap();
        // Another running transaction holds `k`.
        assert!(matches!(
            t.put_sorted(&b, &items).await,
            Err(TxnError::WriteConflict)
        ));
        a.commit().await.unwrap();
        // `b`'s snapshot predates the commit that wrote `k`.
        assert!(matches!(
            t.put_sorted(&b, &items).await,
            Err(TxnError::WriteConflict)
        ));
        b.abort().await.unwrap();
        let s = db.snapshot();
        assert_eq!(all(&db, &t, &s).await, vec![(b"k".to_vec(), b"a".to_vec())]);

        let c = db.begin().await.unwrap();
        let unsorted: [(&[u8], &[u8]); 2] = [(b"b", b"1"), (b"a", b"2")];
        assert!(t.put_sorted(&c, &unsorted).await.is_err());
        let repeated: [(&[u8], &[u8]); 2] = [(b"a", b"1"), (b"a", b"2")];
        assert!(t.put_sorted(&c, &repeated).await.is_err());
        let max = VTree::max_value(1);
        let big = vec![7; max + 1];
        let too_large: [(&[u8], &[u8]); 2] = [(b"a", b"1"), (b"b", &big)];
        assert!(matches!(
            t.put_sorted(&c, &too_large).await,
            Err(TxnError::TooLarge { .. })
        ));
        // Nothing of the refused batches was written.
        assert_eq!(
            all(&db, &t, c.snapshot()).await,
            vec![(b"k".to_vec(), b"a".to_vec())]
        );
        t.put_sorted(&c, &items).await.unwrap();
        c.commit().await.unwrap();
        assert_eq!(
            all(&db, &t, &db.snapshot()).await,
            items
                .iter()
                .map(|(k, v)| (k.to_vec(), v.to_vec()))
                .collect::<Rows>()
        );
    });
}

#[test]
fn reopen_rolls_back_an_uncommitted_sorted_put() {
    let sim = Sim::new(7);
    let fs = sim.fs();
    let key = |n: u32| n.to_be_bytes().to_vec();
    run(&sim, async {
        let db = create(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        let w = db.begin().await.unwrap();
        let base: Rows = (0..3000)
            .step_by(3)
            .map(|n| (key(n), vec![1; 200]))
            .collect();
        let items: Vec<(&[u8], &[u8])> = base
            .iter()
            .map(|(k, v)| (k.as_slice(), v.as_slice()))
            .collect();
        t.put_sorted(&w, &items).await.unwrap();
        w.commit().await.unwrap();
        db.checkpoint().await.unwrap();
        // Overwrites every third key and adds the rest, then never commits.
        let w = db.begin().await.unwrap();
        let next: Rows = (0..3000).map(|n| (key(n), vec![2; 150])).collect();
        let items: Vec<(&[u8], &[u8])> = next
            .iter()
            .map(|(k, v)| (k.as_slice(), v.as_slice()))
            .collect();
        t.put_sorted(&w, &items).await.unwrap();
        db.trees().flush_log().await.unwrap();
        std::mem::forget(w);
    });
    sim.crash();
    run(&sim, async {
        let db = open(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        let got = all(&db, &t, &db.snapshot()).await;
        assert_eq!(got.len(), 1000);
        assert!(got.iter().all(|(_, v)| v == &vec![1; 200]));
        assert_eq!(t.tree().get(db.trees(), &key(1)).await.unwrap(), None);
    });
}

#[test]
fn crashes_keep_sorted_puts_whole() {
    Runner::new("txn-crash-sorted")
        .faults(FaultConfig::default())
        .run(|sim| {
            let fs = sim.fs();
            let h = sim.handle();
            h.block_on(async {
                create(&fs).await;
            })
            .map_err(|e| e.to_string())?;
            // The keys each transaction's batch wrote, by the value it
            // wrote to all of them.
            let batches: std::rc::Rc<
                std::cell::RefCell<std::collections::BTreeMap<u32, Vec<u32>>>,
            > = Default::default();
            for round in 0..3u32 {
                let b2 = std::rc::Rc::clone(&batches);
                let fs2 = fs.clone();
                let h2 = h.clone();
                let worker = h.spawn(async move {
                    let Ok(db) = Database::open(&fs2, Path::new(DIR), config(16)).await else {
                        return;
                    };
                    let Ok(t) = VTree::named(&db, "t").await else {
                        return;
                    };
                    for i in 0..30u32 {
                        let Ok(w) = db.begin().await else { return };
                        let val = round * 1000 + i;
                        let mut keys: Vec<u32> = (0..1 + h2.random_below(300))
                            .map(|_| h2.random_below(2000) as u32)
                            .collect();
                        keys.sort_unstable();
                        keys.dedup();
                        b2.borrow_mut().insert(val, keys.clone());
                        let keys: Vec<[u8; 4]> = keys.iter().map(|k| k.to_be_bytes()).collect();
                        let v = val.to_le_bytes();
                        let items: Vec<(&[u8], &[u8])> =
                            keys.iter().map(|k| (k.as_slice(), v.as_slice())).collect();
                        if t.put_sorted(&w, &items).await.is_err() {
                            return;
                        }
                        if h2.random_chance(0.2) {
                            if w.abort().await.is_err() {
                                return;
                            }
                            continue;
                        }
                        if w.commit().await.is_err() {
                            return;
                        }
                        if h2.random_chance(0.05) && db.checkpoint().await.is_err() {
                            return;
                        }
                    }
                });
                let wait = h.random_below(15_000_000);
                h.block_on(h.sleep(std::time::Duration::from_nanos(wait)))
                    .map_err(|e| e.to_string())?;
                drop(worker);
                sim.crash();
                let got = h
                    .block_on(async {
                        let db = Database::open(&fs, Path::new(DIR), config(16)).await?;
                        let t = VTree::named(&db, "t").await?;
                        t.range(&db, &db.snapshot(), b"", None).await
                    })
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                let got: std::collections::BTreeMap<u32, u32> = got
                    .into_iter()
                    .map(|(k, v)| {
                        (
                            u32::from_be_bytes(k.try_into().unwrap()),
                            u32::from_le_bytes(v.try_into().unwrap()),
                        )
                    })
                    .collect();
                // A batch that survives survives whole: each of its keys
                // holds its value or that of a later batch.
                let batches = batches.borrow();
                for g in got.values() {
                    let keys = batches
                        .get(g)
                        .ok_or(format!("round {round}: unknown value {g}"))?;
                    for k in keys {
                        let now = got
                            .get(k)
                            .ok_or(format!("round {round}: batch {g} lost key {k}"))?;
                        if now < g {
                            return Err(format!(
                                "round {round}: batch {g} survives without key {k}"
                            ));
                        }
                    }
                }
            }
            Ok(())
        });
}

/// A page freed as an undo page and allocated again as a tree page, both
/// after the last checkpoint: recovery replays the log of both lives, and
/// the undo page's old writes must not land on the tree page.
#[test]
fn recovery_keeps_a_freed_undo_page_reused_by_a_tree() {
    let sim = Sim::new(8);
    let fs = sim.fs();
    let key = |n: u32| n.to_be_bytes().to_vec();
    let want = run(&sim, async {
        let db = create(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        let w = db.begin().await.unwrap();
        for n in 0..200 {
            t.put(&w, &key(n), &[1; 500]).await.unwrap();
        }
        w.commit().await.unwrap();
        db.checkpoint().await.unwrap();
        // Undo records holding the old 500-byte values fill several undo
        // pages, which garbage collection frees once the commit is seen.
        let w = db.begin().await.unwrap();
        for n in 0..200 {
            t.put(&w, &key(n), &[2; 500]).await.unwrap();
        }
        w.commit().await.unwrap();
        let gc = db.collect_garbage().await.unwrap();
        assert!(gc.undo_pages_freed > 0);
        // Splits allocate the freed pages again, as tree pages.
        let w = db.begin().await.unwrap();
        for n in 200..1200 {
            t.put(&w, &key(n), &[3; 300]).await.unwrap();
        }
        w.commit().await.unwrap();
        db.trees().flush_log().await.unwrap();
        t.range(&db, &db.snapshot(), b"", None).await.unwrap()
    });
    sim.crash();
    run(&sim, async {
        let db = open(&fs).await;
        let t = VTree::named(&db, "t").await.unwrap();
        assert_eq!(t.range(&db, &db.snapshot(), b"", None).await.unwrap(), want);
    });
}
