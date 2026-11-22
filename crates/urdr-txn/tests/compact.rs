//! Compaction tests (decision 77): a compacted database holds exactly the
//! newest committed records of every tree, in fewer pages, and a crash at
//! any moment of the copy or the swap leaves either the old database or
//! the copy, both with the same contents.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::BTreeMap;
use std::path::Path;

use urdr_bufmgr::BufferConfig;
use urdr_sim::{FaultConfig, Runner, Sim, SimFs, SimHandle};
use urdr_storage_api::PAGE_SIZE;
use urdr_txn::{COMPACT_MOVING, COMPACT_READY, DATA_FILE, Database, DbConfig, TxnError, VTree};
use urdr_wal::WalConfig;

const DIR: &str = "/db";
const COPY: &str = "/db/compact";
const ID: [u8; 16] = *b"compact-test-db!";

type Contents = BTreeMap<String, BTreeMap<Vec<u8>, Vec<u8>>>;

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

/// Fills two versioned trees and one plain tree with keys in random
/// order, overwritten, deleted and aborted, with checkpoints between.
async fn fill(db: &Database<SimFs>, h: &SimHandle, rounds: u32) {
    let a = VTree::named(db, "a").await.unwrap();
    let b = VTree::named(db, "b").await.unwrap();
    let raw = db.named_tree("raw").await.unwrap();
    for round in 0..rounds {
        let w = db.begin().await.unwrap();
        for _ in 0..40 {
            let k = (h.random_below(500) as u32).to_be_bytes();
            let len = 20 + h.random_below(200) as usize;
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

/// What every tree holds now.
async fn contents(db: &Database<SimFs>) -> Contents {
    let mut out = Contents::new();
    let s = db.snapshot();
    for name in ["a", "b"] {
        let t = VTree::named(db, name).await.unwrap();
        out.insert(
            name.into(),
            t.range(db, &s, b"", None)
                .await
                .unwrap()
                .into_iter()
                .collect(),
        );
    }
    let raw = db.named_tree("raw").await.unwrap();
    let mut r = BTreeMap::new();
    raw.scan(db.trees(), b"", |k, v| {
        r.insert(k.to_vec(), v.to_vec());
        true
    })
    .await
    .unwrap();
    out.insert("raw".into(), r);
    out
}

async fn exists(fs: &SimFs, path: &str) -> bool {
    use urdr_io::{DirectIo, Fs, OpenOptions};
    let o = OpenOptions {
        create: false,
        direct: DirectIo::Prefer,
    };
    fs.open(Path::new(path), o).await.is_ok()
}

#[test]
fn compaction_keeps_newest_records_in_fewer_pages() {
    let sim = Sim::new(7);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        // `raw` gets one of 300 keys a round: 120 rounds leave about 99
        // distinct ones, so whether there were more than 100 depended on
        // how the simulated disk drew its random numbers. 160 leave about
        // 123.
        fill(&db, &h, 160).await;
        let want = contents(&db).await;
        assert!(want["a"].len() > 100 && want["raw"].len() > 100);
        let old = db.snapshot();
        let a = VTree::named(&db, "a").await.unwrap();
        let before = a.range(&db, &old, b"", None).await.unwrap();

        let stats = db
            .compact_into(&fs, Path::new(COPY), config())
            .await
            .unwrap();
        assert_eq!(stats.trees, 3);
        assert_eq!(
            stats.records,
            want.values().map(|t| t.len() as u64).sum::<u64>()
        );
        assert!(
            stats.pages_after * 10 < stats.pages_before * 7,
            "{} pages became {}",
            stats.pages_after,
            stats.pages_before
        );
        // The copy holds no room reserved ahead.
        assert_eq!(
            fs.disk().len(format!("{COPY}/{DATA_FILE}")).unwrap(),
            stats.pages_after * PAGE_SIZE as u64
        );
        // The old handle refuses writes but still reads.
        assert!(matches!(db.begin().await, Err(TxnError::Retired)));
        assert_eq!(a.range(&db, &old, b"", None).await.unwrap(), before);
        assert!(matches!(
            db.compact_into(&fs, Path::new(COPY), config()).await,
            Err(TxnError::Retired)
        ));
        drop((old, db));

        // Opening swaps the copy in.
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        assert!(!exists(&fs, &format!("{DIR}/{COMPACT_READY}")).await);
        assert!(!exists(&fs, &format!("{DIR}/{COMPACT_MOVING}")).await);
        assert_eq!(contents(&db).await, want);
        // It takes writes again, and they survive another reopen.
        let w = db.begin().await.unwrap();
        a.put(&w, b"new", b"value").await.unwrap();
        w.commit().await.unwrap();
        drop(db);
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        let a = VTree::named(&db, "a").await.unwrap();
        assert_eq!(
            a.get(&db, &db.snapshot(), b"new").await.unwrap(),
            Some(b"value".to_vec())
        );
    })
    .unwrap();
}

/// A copy whose cache holds a small part of it writes its pages back as
/// it goes, in runs, and still holds every record once swapped in.
#[test]
fn a_copy_larger_than_its_cache_holds_every_record() {
    let sim = Sim::new(8);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 60).await;
        let a = VTree::named(&db, "a").await.unwrap();
        for round in 0..30u32 {
            let w = db.begin().await.unwrap();
            for i in 0..100u32 {
                let k = (1000 + round * 100 + i).to_be_bytes();
                a.put(&w, &k, &[round as u8; 400]).await.unwrap();
            }
            w.commit().await.unwrap();
        }
        let want = contents(&db).await;
        let mut small = config();
        small.buffer.capacity = 16;
        let stats = db.compact_into(&fs, Path::new(COPY), small).await.unwrap();
        assert!(stats.pages_after > 8 * 16, "{} pages", stats.pages_after);
        drop(db);
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        assert_eq!(contents(&db).await, want);
    })
    .unwrap();
}

/// A compacted record is settled: a 1-byte header (decision 78). Writers
/// change and delete settled records like any other, a snapshot taken
/// before still reads the settled value, and an abort restores it.
#[test]
fn settled_records_behave_like_old_commits() {
    let sim = Sim::new(9);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let a = VTree::named(&db, "a").await.unwrap();
        let w = db.begin().await.unwrap();
        for i in 0..50u32 {
            a.put(&w, &i.to_be_bytes(), b"old").await.unwrap();
        }
        w.commit().await.unwrap();
        db.compact_into(&fs, Path::new(COPY), config())
            .await
            .unwrap();
        drop(db);
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        let a = VTree::named(&db, "a").await.unwrap();
        // Each record is its 1-byte header and the value.
        let mut raw = Vec::new();
        a.tree()
            .scan(db.trees(), b"", |_, v| {
                raw.push(v.to_vec());
                true
            })
            .await
            .unwrap();
        assert_eq!(raw.len(), 50);
        assert!(raw.iter().all(|v| v == &[&[0x80u8][..], b"old"].concat()));

        let before = db.snapshot();
        let k = 7u32.to_be_bytes();
        let w = db.begin().await.unwrap();
        a.put(&w, &k, b"new").await.unwrap();
        assert!(a.delete(&w, &8u32.to_be_bytes()).await.unwrap());
        w.commit().await.unwrap();
        let after = db.snapshot();
        assert_eq!(
            a.get(&db, &before, &k).await.unwrap(),
            Some(b"old".to_vec())
        );
        assert_eq!(a.get(&db, &after, &k).await.unwrap(), Some(b"new".to_vec()));
        assert_eq!(
            a.get(&db, &before, &8u32.to_be_bytes()).await.unwrap(),
            Some(b"old".to_vec())
        );
        assert_eq!(a.get(&db, &after, &8u32.to_be_bytes()).await.unwrap(), None);

        // An abort puts the settled record back as it was.
        let k = 9u32.to_be_bytes();
        let w = db.begin().await.unwrap();
        a.put(&w, &k, b"discarded").await.unwrap();
        w.abort().await.unwrap();
        let back = a.tree().get(db.trees(), &k).await.unwrap().unwrap();
        assert_eq!(back, [&[0x80u8][..], b"old"].concat());

        // A writer that started before another changed a settled record
        // conflicts with it, as with any newer commit.
        let late = db.begin().await.unwrap();
        let w = db.begin().await.unwrap();
        a.put(&w, &10u32.to_be_bytes(), b"first").await.unwrap();
        w.commit().await.unwrap();
        assert!(matches!(
            a.put(&late, &10u32.to_be_bytes(), b"second").await,
            Err(TxnError::WriteConflict)
        ));
        late.abort().await.unwrap();
        drop((before, after));
        db.checkpoint().await.unwrap();
        let s = db.snapshot();
        assert_eq!(a.range(&db, &s, b"", None).await.unwrap().len(), 49);
    })
    .unwrap();
}

#[test]
fn compaction_waits_for_running_transactions() {
    let sim = Sim::new(8);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 5).await;
        let w = db.begin().await.unwrap();
        assert!(matches!(
            db.compact_into(&fs, Path::new(COPY), config()).await,
            Err(TxnError::Busy(_))
        ));
        // The refusal leaves the database usable.
        let a = VTree::named(&db, "a").await.unwrap();
        a.put(&w, b"k", b"v").await.unwrap();
        w.commit().await.unwrap();
        db.begin().await.unwrap().commit().await.unwrap();
        db.compact_into(&fs, Path::new(COPY), config())
            .await
            .unwrap();
    })
    .unwrap();
}

/// Crash suite: a crash at a random moment of the copy, of the swap during
/// the next open, or of a retry, drops, tears and reorders unsynced
/// writes. The database must then open with the same contents, and take
/// writes.
#[test]
fn crashes_during_compaction_lose_nothing() {
    Runner::new("txn-compact-crash")
        .faults(FaultConfig::default())
        .run(|sim| {
            let fs = sim.fs();
            let h = sim.handle();
            let want = h
                .block_on(async {
                    let db = Database::create(&fs, Path::new(DIR), ID, config())
                        .await
                        .unwrap();
                    fill(&db, &h, 30).await;
                    db.checkpoint().await.unwrap();
                    contents(&db).await
                })
                .map_err(|e| e.to_string())?;
            sim.crash();
            for round in 0..3 {
                let fs2 = fs.clone();
                // Each round compacts into a fresh directory, since a copy
                // cut short leaves its files behind.
                let copy = format!("{COPY}{round}");
                let task = h.spawn(async move {
                    let Ok(db) = Database::open(&fs2, Path::new(DIR), config()).await else {
                        return;
                    };
                    if db
                        .compact_into(&fs2, Path::new(&copy), config())
                        .await
                        .is_err()
                    {
                        return;
                    }
                    drop(db);
                    let _ = Database::open(&fs2, Path::new(DIR), config()).await;
                });
                let wait = h.random_below(20_000_000);
                h.block_on(h.sleep(std::time::Duration::from_nanos(wait)))
                    .map_err(|e| e.to_string())?;
                drop(task);
                sim.crash();
                let got = h
                    .block_on(async {
                        let db = Database::open(&fs, Path::new(DIR), config()).await?;
                        let got = contents(&db).await;
                        let w = db.begin().await?;
                        w.commit().await?;
                        Ok::<_, TxnError>(got)
                    })
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("round {round}: {e}"))?;
                if got != want {
                    return Err(format!("round {round}: contents changed"));
                }
            }
            Ok(())
        });
}

/// A compaction with a record map writes what the map returns: changed
/// values, and no record where it returns `None` (decision
/// `format-upgrade`).
#[test]
fn a_mapped_compaction_changes_and_drops_records() {
    let sim = Sim::new(11);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 40).await;
        let mut want = contents(&db).await;
        // Values of `a` doubled, records of `b` with an odd last key byte
        // dropped, `raw` as it was.
        for v in want.get_mut("a").unwrap().values_mut() {
            let copy = v.clone();
            v.extend_from_slice(&copy);
        }
        want.get_mut("b").unwrap().retain(|k, _| k[3] % 2 == 0);
        let stats = db
            .compact_into_mapped(&fs, Path::new(COPY), config(), &mut |tree, key, mut v| {
                Ok(match tree {
                    "a" => {
                        let copy = v.clone();
                        v.extend_from_slice(&copy);
                        Some(v)
                    }
                    "b" if key[3] % 2 == 1 => None,
                    _ => Some(v),
                })
            })
            .await
            .unwrap();
        assert_eq!(
            stats.records,
            want.values().map(|t| t.len() as u64).sum::<u64>()
        );
        drop(db);
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        assert_eq!(contents(&db).await, want);
    })
    .unwrap();
}

/// A record map that fails leaves the database as it was, taking writes.
#[test]
fn a_failing_record_map_leaves_the_database_as_it_was() {
    let sim = Sim::new(12);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 20).await;
        let want = contents(&db).await;
        let r = db
            .compact_into_mapped(&fs, Path::new(COPY), config(), &mut |_, _, _| {
                Err(TxnError::Busy("stand-in failure".into()))
            })
            .await;
        assert!(r.is_err());
        assert!(!exists(&fs, &format!("{DIR}/{COMPACT_READY}")).await);
        let w = db.begin().await.unwrap();
        w.abort().await.unwrap();
        drop(db);
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        assert_eq!(contents(&db).await, want);
    })
    .unwrap();
}
