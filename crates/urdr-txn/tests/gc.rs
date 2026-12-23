//! P1-10 garbage collection: every snapshot in use keeps seeing exactly its
//! data while old versions are reclaimed, deleted records go away for good,
//! and a database under steady updates stops growing.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::BTreeMap;
use std::path::Path;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_sim::{FaultConfig, Runner, Sim, SimFs};
use urdr_storage_api::StorageBackend;
use urdr_txn::{Database, DbConfig, Snapshot, VTree};
use urdr_wal::WalConfig;

const DIR: &str = "/db";
const ID: [u8; 16] = *b"txn-gc-test-db!!";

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

async fn create(fs: &SimFs) -> Database<SimFs> {
    Database::create(fs, Path::new(DIR), ID, config(64))
        .await
        .unwrap()
}

type Model = BTreeMap<u8, Vec<u8>>;

async fn read_all(db: &Database<SimFs>, t: &VTree, s: &Snapshot) -> Model {
    let all = t.range(db, s, b"", None).await.unwrap();
    // A limited read gives the first records of the same order, skipping
    // records the snapshot does not see.
    for (from, limit) in [(0u8, 1usize), (0, 3), (4, 2), (0, 20)] {
        let want: Vec<_> = all
            .iter()
            .filter(|(k, _)| k[0] >= from)
            .take(limit)
            .cloned()
            .collect();
        let got = t.range_limit(db, s, &[from], None, limit).await.unwrap();
        assert_eq!(got, want, "range_limit from {from} limit {limit}");
    }
    all.into_iter().map(|(k, v)| (k[0], v)).collect()
}

#[derive(Debug, Clone)]
enum Op {
    /// Writes (key, Some(value)) or deletes (key, None), then commits or
    /// aborts.
    Txn(Vec<(u8, Option<u8>)>, bool),
    /// Takes a snapshot and keeps it.
    Hold,
    /// Drops the n-th held snapshot.
    Release(usize),
    Collect,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        6 => (
            proptest::collection::vec((0u8..12, proptest::option::weighted(0.7, any::<u8>())), 1..6),
            proptest::bool::weighted(0.2),
        )
            .prop_map(|(w, a)| Op::Txn(w, a)),
        1 => Just(Op::Hold),
        1 => (0usize..8).prop_map(Op::Release),
        2 => Just(Op::Collect),
    ]
}

fn run_model(ops: Vec<Op>) -> Result<(), String> {
    let sim = Sim::new(7);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = create(&fs).await;
            let t = VTree::named(&db, "t").await.unwrap();
            let mut model = Model::new();
            let mut held: Vec<(Snapshot, Model)> = Vec::new();
            for op in ops {
                match op {
                    Op::Txn(writes, abort) => {
                        let w = db.begin().await.unwrap();
                        let mut next = model.clone();
                        for (k, v) in writes {
                            // Values long enough to fill undo pages quickly.
                            match v {
                                Some(v) => {
                                    let val = vec![v; 300];
                                    t.put(&w, &[k], &val).await.unwrap();
                                    next.insert(k, val);
                                }
                                None => {
                                    t.delete(&w, &[k]).await.unwrap();
                                    next.remove(&k);
                                }
                            }
                        }
                        if abort {
                            w.abort().await.unwrap();
                        } else {
                            w.commit().await.unwrap();
                            model = next;
                        }
                    }
                    Op::Hold => held.push((db.snapshot(), model.clone())),
                    Op::Release(n) => {
                        if !held.is_empty() {
                            held.remove(n % held.len());
                        }
                    }
                    Op::Collect => {
                        db.collect_garbage().await.unwrap();
                    }
                }
                for (s, m) in &held {
                    let got = read_all(&db, &t, s).await;
                    if &got != m {
                        return Err(format!("held snapshot at {} changed", s.ts()));
                    }
                }
                if read_all(&db, &t, &db.snapshot()).await != model {
                    return Err("current data differs from the model".into());
                }
            }
            // With every snapshot dropped, collection reclaims all but the
            // page being written.
            drop(held);
            db.collect_garbage().await.unwrap();
            let left = db.collect_garbage().await.unwrap().undo_pages_left;
            if left > 1 {
                return Err(format!("{left} undo pages left with no reader"));
            }
            // Move the undo tail on with changes elsewhere; then no deleted
            // record of `t` is left.
            let pad = VTree::named(&db, "pad").await.unwrap();
            for i in 0..2u8 {
                let w = db.begin().await.unwrap();
                for k in 0..40u8 {
                    pad.put(&w, &[k], &[i; 500]).await.unwrap();
                }
                w.commit().await.unwrap();
            }
            db.collect_garbage().await.unwrap();
            let mut raw = 0;
            t.tree()
                .scan(db.trees(), b"", |_, _| {
                    raw += 1;
                    true
                })
                .await
                .unwrap();
            if raw != model.len() {
                return Err(format!(
                    "{raw} stored records for {} live keys",
                    model.len()
                ));
            }
            Ok(())
        })
        .unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn snapshots_in_use_keep_their_data(ops in proptest::collection::vec(op(), 1..40)) {
        run_model(ops).map_err(TestCaseError::fail)?;
    }
}

#[test]
fn a_held_snapshot_holds_collection_back() {
    let sim = Sim::new(8);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = create(&fs).await;
            let t = VTree::named(&db, "t").await.unwrap();
            let w = db.begin().await.unwrap();
            t.put(&w, b"k", b"first").await.unwrap();
            w.commit().await.unwrap();
            let old = db.snapshot();
            for i in 0..200u32 {
                let w = db.begin().await.unwrap();
                t.put(&w, b"k", &[i as u8; 500]).await.unwrap();
                w.commit().await.unwrap();
            }
            assert_eq!(db.horizon(), old.ts());
            let s = db.collect_garbage().await.unwrap();
            assert_eq!(s.undo_pages_freed, 0);
            assert!(s.undo_pages_left > 10, "{s:?}");
            assert_eq!(
                t.get(&db, &old, b"k").await.unwrap(),
                Some(b"first".to_vec())
            );
            drop(old);
            let s = db.collect_garbage().await.unwrap();
            assert!(s.undo_pages_freed > 10, "{s:?}");
            assert!(s.undo_pages_left <= 1, "{s:?}");
            assert_eq!(
                t.get(&db, &db.snapshot(), b"k").await.unwrap(),
                Some(vec![199u8; 500])
            );
        })
        .unwrap();
}

/// Collecting a few pages at a time ends with the same as collecting all
/// at once, and says while there is more; a snapshot taken on the way
/// keeps what it needs.
#[test]
fn collection_in_parts_ends_like_collection_at_once() {
    let sim = Sim::new(12);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = create(&fs).await;
            let t = VTree::named(&db, "t").await.unwrap();
            let write = async |i: u32| {
                let w = db.begin().await.unwrap();
                t.put(&w, b"k", &[i as u8; 500]).await.unwrap();
                t.put(&w, &i.to_be_bytes(), b"gone soon").await.unwrap();
                if i > 0 {
                    t.delete(&w, &(i - 1).to_be_bytes()).await.unwrap();
                }
                w.commit().await.unwrap();
            };
            for i in 0..1500 {
                write(i).await;
            }
            // More pages than are listed at a time.
            let s = db.collect_garbage_until(|freed| freed >= 70).await.unwrap();
            assert_eq!((s.undo_pages_freed, s.more), (70, true), "{s:?}");
            let snapshot = db.snapshot();
            for i in 1500..1600 {
                write(i).await;
            }
            loop {
                let s = db.collect_garbage_until(|freed| freed >= 3).await.unwrap();
                if !s.more {
                    break;
                }
                assert_eq!(s.undo_pages_freed, 3, "{s:?}");
            }
            let old = t.get(&db, &snapshot, b"k").await.unwrap();
            assert_eq!(old, Some(vec![1499u32 as u8; 500]));
            drop(snapshot);
            while db.collect_garbage_until(|_| true).await.unwrap().more {}
            let s = db.collect_garbage().await.unwrap();
            assert_eq!(s.undo_pages_freed, 0, "{s:?}");
            assert!(s.undo_pages_left <= 1, "{s:?}");
            let records = t.range(&db, &db.snapshot(), &[], None).await.unwrap();
            assert_eq!(records.len(), 2);
        })
        .unwrap();
}

#[test]
fn deleted_records_are_removed_for_good() {
    let sim = Sim::new(9);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = create(&fs).await;
            let t = VTree::named(&db, "t").await.unwrap();
            let w = db.begin().await.unwrap();
            for k in 0..100u8 {
                t.put(&w, &[k], &[k; 200]).await.unwrap();
            }
            w.commit().await.unwrap();
            let w = db.begin().await.unwrap();
            for k in 0..100u8 {
                t.delete(&w, &[k]).await.unwrap();
            }
            w.commit().await.unwrap();
            // Move the undo tail on so the deletes' pages can be freed.
            let w = db.begin().await.unwrap();
            for k in 0..20u8 {
                t.put(&w, &[200, k], &[0; 500]).await.unwrap();
            }
            w.commit().await.unwrap();
            let s = db.collect_garbage().await.unwrap();
            assert!(s.tombstones_removed >= 90, "{s:?}");
            let mut low = 0;
            t.tree()
                .scan(db.trees(), b"", |k, _| {
                    if k.len() == 1 {
                        low += 1;
                    }
                    true
                })
                .await
                .unwrap();
            assert!(low <= 10, "{low} deleted records still stored");
            assert!(
                t.range(&db, &db.snapshot(), &[0], Some(&[200]))
                    .await
                    .unwrap()
                    .is_empty()
            );
        })
        .unwrap();
}

#[test]
fn steady_updates_stop_growing_the_file() {
    let sim = Sim::new(10);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = create(&fs).await;
            let t = VTree::named(&db, "t").await.unwrap();
            let mut sizes = Vec::new();
            for round in 0..30u32 {
                for i in 0..100u32 {
                    let w = db.begin().await.unwrap();
                    let k = (i % 40) as u8;
                    if i % 7 == 0 {
                        t.delete(&w, &[k]).await.unwrap();
                    } else {
                        t.put(&w, &[k], &[(round + i) as u8; 400]).await.unwrap();
                    }
                    w.commit().await.unwrap();
                }
                db.checkpoint().await.unwrap();
                sizes.push(db.trees().buffers().backend().page_count());
            }
            // Without collection every round adds about 40 undo pages.
            assert!(
                sizes[29] <= sizes[9] + 8,
                "the file kept growing: {sizes:?}"
            );
        })
        .unwrap();
}

#[test]
fn crashes_during_collection_leave_a_consistent_database() {
    Runner::new("txn-gc-crash")
        .faults(FaultConfig::default())
        .run(|sim| {
            let fs = sim.fs();
            let h = sim.handle();
            h.block_on(async {
                create(&fs).await;
            })
            .map_err(|e| e.to_string())?;
            for _round in 0..3u32 {
                let fs2 = fs.clone();
                let h2 = h.clone();
                let worker = h.spawn(async move {
                    let Ok(db) = Database::open(&fs2, Path::new(DIR), config(16)).await else {
                        return;
                    };
                    let Ok(t) = VTree::named(&db, "t").await else {
                        return;
                    };
                    for _ in 0..80u32 {
                        let Ok(w) = db.begin().await else { return };
                        let key = h2.random_below(30) as u8;
                        let r = if h2.random_chance(0.3) {
                            t.delete(&w, &[key]).await.map(|_| ())
                        } else {
                            // Every value is the key repeated, so a read
                            // can tell a torn or misplaced version.
                            t.put(&w, &[key], &[key; 300]).await
                        };
                        if r.is_err() {
                            return;
                        }
                        if w.commit().await.is_err() {
                            return;
                        }
                        if h2.random_chance(0.15) && db.checkpoint().await.is_err() {
                            return;
                        }
                    }
                });
                let wait = h.random_below(15_000_000);
                h.block_on(h.sleep(std::time::Duration::from_nanos(wait)))
                    .map_err(|e| e.to_string())?;
                drop(worker);
                sim.crash();
                h.block_on(async {
                    let db = Database::open(&fs, Path::new(DIR), config(16))
                        .await
                        .map_err(|e| e.to_string())?;
                    let t = VTree::named(&db, "t").await.map_err(|e| e.to_string())?;
                    db.collect_garbage().await.map_err(|e| e.to_string())?;
                    for (k, v) in t
                        .range(&db, &db.snapshot(), b"", None)
                        .await
                        .map_err(|e| e.to_string())?
                    {
                        if k.len() != 1 || v != vec![k[0]; 300] {
                            return Err(format!("key {k:?} holds a wrong value"));
                        }
                    }
                    db.checkpoint().await.map_err(|e| e.to_string())
                })
                .map_err(|e| e.to_string())??;
            }
            Ok(())
        });
}

#[test]
fn checkpoints_when_due_keep_the_file_from_growing() {
    let sim = Sim::new(11);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = create(&fs).await;
            let t = VTree::named(&db, "t").await.unwrap();
            db.checkpoint().await.unwrap();
            assert_eq!(db.log_since_checkpoint(), 0);
            // Nothing changed: nothing is due, not even with no threshold.
            assert!(!db.checkpoint_if_due(0).await.unwrap());
            let mut sizes = Vec::new();
            let mut checkpoints = 0;
            for round in 0..30u32 {
                for i in 0..100u32 {
                    let w = db.begin().await.unwrap();
                    let k = (i % 40) as u8;
                    t.put(&w, &[k], &[(round + i) as u8; 400]).await.unwrap();
                    w.commit().await.unwrap();
                    // As a server does between requests.
                    if db.checkpoint_if_due(256 * 1024).await.unwrap() {
                        checkpoints += 1;
                        assert_eq!(db.log_since_checkpoint(), 0);
                    } else {
                        assert!(db.log_since_checkpoint() < 256 * 1024);
                    }
                }
                sizes.push(db.trees().buffers().backend().page_count());
            }
            assert!(checkpoints >= 10, "{checkpoints} checkpoints");
            assert!(
                sizes[29] <= sizes[9] + 8,
                "the file kept growing: {sizes:?}"
            );
            assert!(db.log_since_checkpoint() > 0);
            assert!(db.checkpoint_if_due(0).await.unwrap());
            assert!(!db.checkpoint_if_due(0).await.unwrap());
        })
        .unwrap();
}
