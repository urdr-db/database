//! Rebuild tests (decision `bulk-import`): a rebuilt versioned tree holds
//! exactly the pushed records, the other trees keep theirs, transactions
//! wait for the rebuild, and a crash at any moment leaves either the old
//! or the new contents, whole.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use urdr_bufmgr::BufferConfig;
use urdr_sim::{FaultConfig, Runner, Sim, SimFs, SimHandle};
use urdr_storage_api::StorageBackend;
use urdr_txn::{Database, DbConfig, TxnError, VTree};
use urdr_wal::WalConfig;

const DIR: &str = "/db";
const ID: [u8; 16] = *b"rebuild-test-db!";

type Records = BTreeMap<Vec<u8>, Vec<u8>>;

fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity: 64,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 256 * 1024,
        },
    }
}

/// Fills versioned trees `a` and `b` and plain tree `raw` with keys in
/// random order, some overwritten, deleted or aborted.
async fn fill(db: &Database<SimFs>, h: &SimHandle, rounds: u32) {
    let a = VTree::named(db, "a").await.unwrap();
    let b = VTree::named(db, "b").await.unwrap();
    let raw = db.named_tree("raw").await.unwrap();
    for round in 0..rounds {
        let w = db.begin().await.unwrap();
        for _ in 0..40 {
            let k = (h.random_below(800) as u32).to_be_bytes();
            let len = 20 + h.random_below(150) as usize;
            let tree = if h.random_chance(0.7) { a } else { b };
            if h.random_chance(0.15) {
                tree.delete(&w, &k).await.unwrap();
            } else {
                tree.put(&w, &k, &vec![round as u8; len]).await.unwrap();
            }
        }
        if h.random_chance(0.2) {
            w.abort().await.unwrap();
        } else {
            w.commit().await.unwrap();
        }
        let k = (h.random_below(300) as u32).to_be_bytes();
        raw.put(db.trees(), &k, &round.to_le_bytes()).await.unwrap();
        if round % 10 == 9 {
            db.checkpoint().await.unwrap();
        }
    }
}

async fn records(db: &Database<SimFs>, name: &str) -> Records {
    let t = VTree::named(db, name).await.unwrap();
    t.range(db, &db.snapshot(), b"", None)
        .await
        .unwrap()
        .into_iter()
        .collect()
}

async fn raw(db: &Database<SimFs>) -> Records {
    let raw = db.named_tree("raw").await.unwrap();
    let mut r = BTreeMap::new();
    raw.scan(db.trees(), b"", |k, v| {
        r.insert(k.to_vec(), v.to_vec());
        true
    })
    .await
    .unwrap();
    r
}

/// The records a rebuild of `a` writes: computed from `b`, so that the
/// rebuild reads its sources from its snapshot, plus enough of its own to
/// take several levels of pages.
fn new_records(b: &Records, seed: u8) -> Records {
    let mut out: Records = b
        .iter()
        .map(|(k, v)| {
            let mut k = k.clone();
            k.push(seed);
            (k, v.iter().rev().copied().collect())
        })
        .collect();
    for n in 0..3_000u32 {
        let mut k = b"z".to_vec();
        k.extend_from_slice(&n.to_be_bytes());
        out.insert(k, vec![seed ^ n as u8; 40 + (n % 90) as usize]);
    }
    out
}

async fn rebuild(db: &Database<SimFs>, records: &Records) -> Result<(), TxnError> {
    let a = VTree::named(db, "a").await?;
    let mut r = a.rebuild(db).await?;
    for (k, v) in records {
        r.push(k, v).await?;
    }
    r.finish().await
}

#[test]
fn rebuild_replaces_one_tree_and_keeps_the_others() {
    let sim = Sim::new(11);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 80).await;
        let b = records(&db, "b").await;
        let before = raw(&db).await;
        assert!(b.len() > 100 && before.len() > 50);

        let a = VTree::named(&db, "a").await.unwrap();
        let want = new_records(&b, 1);
        let mut r = a.rebuild(&db).await.unwrap();
        // The rebuild reads its sources from its own snapshot, and no
        // transaction can start meanwhile.
        let seen: Records = VTree::named(&db, "b")
            .await
            .unwrap()
            .range(&db, r.snapshot(), b"", None)
            .await
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(seen, b);
        assert!(matches!(db.begin().await, Err(TxnError::Busy(_))));
        assert!(matches!(a.rebuild(&db).await, Err(TxnError::Busy(_))));
        for (k, v) in &want {
            r.push(k, v).await.unwrap();
        }
        assert!(r.push(b"a", b"out of order").await.is_err());
        r.finish().await.unwrap();
        // Transactions wait until the rebuild is dropped, and it finishes
        // once.
        assert!(matches!(db.begin().await, Err(TxnError::Busy(_))));
        assert!(r.finish().await.is_err());
        drop(r);

        assert_eq!(records(&db, "a").await, want);
        assert_eq!(records(&db, "b").await, b);
        assert_eq!(raw(&db).await, before);

        // The rebuilt records are ordinary records: transactions change
        // them, and an abort puts them back.
        let k = want.keys().nth(7).unwrap().clone();
        let w = db.begin().await.unwrap();
        a.put(&w, &k, b"changed").await.unwrap();
        w.abort().await.unwrap();
        assert_eq!(records(&db, "a").await, want);
        let w = db.begin().await.unwrap();
        a.delete(&w, &k).await.unwrap();
        w.commit().await.unwrap();
        let mut want = want;
        want.remove(&k);
        assert_eq!(records(&db, "a").await, want);

        // Each rebuild frees the pages of the tree it replaces, and the
        // next one reuses them: the file stops growing.
        rebuild(&db, &new_records(&b, 2)).await.unwrap();
        let pages = db.trees().buffers().backend().page_count();
        rebuild(&db, &new_records(&b, 3)).await.unwrap();
        let grew = db.trees().buffers().backend().page_count() - pages;
        assert!(grew <= 2, "{grew} new pages on {pages}");
        let want = new_records(&b, 3);
        drop(db);

        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        assert_eq!(records(&db, "a").await, want);
        assert_eq!(records(&db, "b").await, b);
    })
    .unwrap();
}

/// `check_idle` passes only when nothing else uses the database, and
/// changes nothing: a build that commits before it rebuilds asks first.
#[test]
fn check_idle_refuses_transactions_snapshots_and_rebuilds() {
    let sim = Sim::new(14);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 10).await;
        let a = VTree::named(&db, "a").await.unwrap();
        let before = a_records(&db).await;
        db.check_idle().await.unwrap();

        let w = db.begin().await.unwrap();
        assert!(matches!(db.check_idle().await, Err(TxnError::Busy(_))));
        w.abort().await.unwrap();
        db.check_idle().await.unwrap();

        // Also a snapshot of the newest commit: the build's own commits
        // would make it an old one.
        let reader = db.snapshot();
        assert!(matches!(db.check_idle().await, Err(TxnError::Busy(_))));
        drop(reader);
        db.check_idle().await.unwrap();

        let r = a.rebuild(&db).await.unwrap();
        assert!(matches!(db.check_idle().await, Err(TxnError::Busy(_))));
        drop(r);
        db.check_idle().await.unwrap();

        // A transaction dropped unfinished is rolled back, not counted.
        let w = db.begin().await.unwrap();
        a.put(&w, b"dropped", b"v").await.unwrap();
        drop(w);
        db.check_idle().await.unwrap();

        // Nothing is held off and nothing changed.
        let w = db.begin().await.unwrap();
        w.commit().await.unwrap();
        assert_eq!(a_records(&db).await, before);
    })
    .unwrap();
}

#[test]
fn a_rebuild_waits_for_transactions_and_old_snapshots() {
    let sim = Sim::new(12);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 10).await;
        let a = VTree::named(&db, "a").await.unwrap();
        let old = a_records(&db).await;

        let w = db.begin().await.unwrap();
        assert!(matches!(a.rebuild(&db).await, Err(TxnError::Busy(_))));
        a.put(&w, b"k", b"v").await.unwrap();
        let reader = db.snapshot();
        w.commit().await.unwrap();
        // `reader` does not see the commit: rebuilt records would be.
        assert!(matches!(a.rebuild(&db).await, Err(TxnError::Busy(_))));
        drop(reader);

        // Dropped unfinished: nothing changes and transactions run again.
        let mut r = a.rebuild(&db).await.unwrap();
        r.push(b"only", b"this").await.unwrap();
        drop(r);
        let mut want = old;
        want.insert(b"k".to_vec(), b"v".to_vec());
        assert_eq!(a_records(&db).await, want);
        let w = db.begin().await.unwrap();
        w.commit().await.unwrap();
    })
    .unwrap();
}

async fn a_records(db: &Database<SimFs>) -> Records {
    records(db, "a").await
}

/// Crash suite: a crash at a random moment of a rebuild, including its
/// checkpoint and swap, drops, tears and reorders unsynced writes. The
/// database must then open with `a` holding either its old records or the
/// new ones, the new ones once `finish` returned, the other trees as they
/// were, and take writes.
#[test]
fn crashes_during_a_rebuild_leave_old_or_new_records() {
    Runner::new("txn-rebuild-crash")
        .faults(FaultConfig::default())
        .run(|sim| {
            let fs = sim.fs();
            let h = sim.handle();
            let (old, b, plain) = h
                .block_on(async {
                    let db = Database::create(&fs, Path::new(DIR), ID, config())
                        .await
                        .unwrap();
                    fill(&db, &h, 30).await;
                    db.checkpoint().await.unwrap();
                    (
                        records(&db, "a").await,
                        records(&db, "b").await,
                        raw(&db).await,
                    )
                })
                .map_err(|e| e.to_string())?;
            sim.crash();
            let new = new_records(&b, 3);
            let mut current = old.clone();
            for round in 0..3 {
                let fs2 = fs.clone();
                let done = Rc::new(Cell::new(false));
                let done2 = Rc::clone(&done);
                let target = new.clone();
                let task = h.spawn(async move {
                    let Ok(db) = Database::open(&fs2, Path::new(DIR), config()).await else {
                        return;
                    };
                    if rebuild(&db, &target).await.is_ok() {
                        done2.set(true);
                    }
                });
                let wait = h.random_below(20_000_000);
                h.block_on(h.sleep(std::time::Duration::from_nanos(wait)))
                    .map_err(|e| e.to_string())?;
                drop(task);
                sim.crash();
                let (got, got_b, got_raw) = h
                    .block_on(async {
                        let db = Database::open(&fs, Path::new(DIR), config()).await?;
                        let got = (
                            records(&db, "a").await,
                            records(&db, "b").await,
                            raw(&db).await,
                        );
                        let w = db.begin().await?;
                        w.commit().await?;
                        Ok::<_, TxnError>(got)
                    })
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("round {round}: {e}"))?;
                if got != current && got != new {
                    return Err(format!("round {round}: `a` is neither old nor new"));
                }
                if done.get() && got != new {
                    return Err(format!("round {round}: a finished rebuild was lost"));
                }
                if got_b != b || got_raw != plain {
                    return Err(format!("round {round}: another tree changed"));
                }
                current = got;
            }
            Ok(())
        });
}
