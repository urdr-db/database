//! Compaction tests (decision 77): a compacted database holds exactly the
//! newest committed records of every tree, in fewer pages, and a crash at
//! any moment of the copy or the swap leaves either the old database or
//! the copy, both with the same contents.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use urdr_bufmgr::BufferConfig;
use urdr_io::Fs;
use urdr_sim::{FaultConfig, Runner, Sim, SimFs, SimHandle};
use urdr_storage_api::PAGE_SIZE;
use urdr_txn::{
    COMPACT_MOVING, COMPACT_READY, CopyWriter, DATA_FILE, Database, DbConfig, TxnError, VTree,
};
use urdr_wal::{Wal, WalConfig};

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
    use urdr_io::{DirectIo, OpenOptions};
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

/// Fails naming the first few records in which two states differ.
fn same(got: &Contents, want: &Contents) {
    let mut wrong = Vec::new();
    for (tree, want) in want {
        let got = &got[tree];
        for key in got.keys().chain(want.keys()) {
            if got.get(key) != want.get(key) {
                let short = |v: Option<&Vec<u8>>| v.map(|v| (v.len(), v.first().copied()));
                wrong.push((tree, key, short(got.get(key)), short(want.get(key))));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ: {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(5)]
    );
}

/// What a writer beside a compaction has committed, and what the
/// transaction it is ending would make of that.
#[derive(Default)]
struct Model {
    done: Contents,
    next: Option<Contents>,
}

/// Commits, aborts, deletes and checkpoints until told to stop. A key of
/// tree `raw`, which is not versioned, is put and sometimes deleted.
async fn write_beside(db: Database<SimFs>, h: SimHandle, model: Rc<RefCell<Model>>, rounds: u32) {
    let a = VTree::named(&db, "a").await.unwrap();
    let b = VTree::named(&db, "b").await.unwrap();
    for round in 0..rounds {
        // Retired: the compaction is switching.
        let Ok(w) = db.begin().await else { return };
        let mut next = model.borrow().done.clone();
        for _ in 0..1 + h.random_below(30) {
            let k = (h.random_below(700) as u32).to_be_bytes();
            let (tree, name) = if h.random_chance(0.7) {
                (a, "a")
            } else {
                (b, "b")
            };
            let of = next.get_mut(name).unwrap();
            if h.random_chance(0.3) {
                tree.delete(&w, &k).await.unwrap();
                of.remove(&k[..]);
            } else {
                let v = vec![round as u8; 20 + h.random_below(200) as usize];
                tree.put(&w, &k, &v).await.unwrap();
                of.insert(k.to_vec(), v);
            }
        }
        if h.random_chance(0.2) {
            w.abort().await.unwrap();
        } else {
            model.borrow_mut().next = Some(next.clone());
            let Ok(()) = w.commit().await else { return };
            let mut m = model.borrow_mut();
            m.next = None;
            m.done = next;
        }
        if h.random_chance(0.1) {
            db.checkpoint().await.unwrap();
        }
        h.sleep(Duration::from_micros(h.random_below(400))).await;
    }
}

/// Compacts `db` into `copy` while others write, as the engine does.
async fn compact_beside(
    db: &Database<SimFs>,
    fs: &SimFs,
    h: &SimHandle,
    copy: &str,
) -> Result<(), TxnError> {
    let mut reader = loop {
        match db.begin_compaction().await {
            Err(TxnError::Busy(_)) => h.sleep(Duration::from_micros(20)).await,
            reader => break reader?,
        }
    };
    let mut writer = CopyWriter::create(
        fs,
        Path::new(copy),
        reader.database_id(),
        reader.pages(),
        config(),
    )
    .await?;
    let bytes = 1 + h.random_below(6000) as usize;
    while let Some(piece) = reader.next(bytes).await? {
        writer.add(piece).await?;
        h.sleep(Duration::from_micros(h.random_below(200))).await;
    }
    for _ in 0..h.random_below(6) {
        let limit = 1 + h.random_below(100) as usize;
        writer.apply(reader.changes(limit).await?).await?;
        h.sleep(Duration::from_micros(h.random_below(400))).await;
    }
    if h.random_chance(0.5) {
        writer.write_out().await?;
    }
    let last = loop {
        match reader.last_changes().await {
            Err(TxnError::Busy(_)) => {
                writer.apply(reader.changes(1000).await?).await?;
                h.sleep(Duration::from_micros(50)).await;
            }
            last => break last?,
        }
    };
    drop(reader);
    writer.apply(last).await?;
    let files = writer.finish().await?;
    db.use_copy(fs, &files).await
}

/// The versioned trees of `db`.
async fn versioned(db: &Database<SimFs>) -> Contents {
    let mut c = contents(db).await;
    c.remove("raw");
    c
}

/// A compaction beside a writer loses nothing the writer committed,
/// before, during and after the copy, and brings back nothing it deleted
/// or aborted.
#[test]
fn a_compaction_beside_writers_holds_everything_committed() {
    Runner::new("txn-compact-online").run(|sim| {
        let fs = sim.fs();
        let h = sim.handle();
        h.block_on(async {
            let db = Database::create(&fs, Path::new(DIR), ID, config())
                .await
                .unwrap();
            fill(&db, &h, 40).await;
            let raw = db.named_tree("raw").await.unwrap();
            let model = Rc::new(RefCell::new(Model {
                done: versioned(&db).await,
                next: None,
            }));
            let writer = h.spawn(write_beside(db.clone(), h.clone(), Rc::clone(&model), 2000));
            let plain = {
                let (db, h) = (db.clone(), h.clone());
                h.clone().spawn(async move {
                    for n in 0..10u32 {
                        raw.put(db.trees(), &(1000 + n).to_be_bytes(), b"new")
                            .await
                            .unwrap();
                        let k = (h.random_below(300) as u32).to_be_bytes();
                        raw.delete(db.trees(), &k).await.unwrap();
                        h.sleep(Duration::from_micros(h.random_below(300))).await;
                    }
                })
            };
            // A second compaction cannot begin beside the first; a
            // rebuild cannot either.
            let first = loop {
                match db.begin_compaction().await {
                    Err(TxnError::Busy(_)) => h.sleep(Duration::from_micros(20)).await,
                    first => break first.unwrap(),
                }
            };
            assert!(matches!(
                db.begin_compaction().await,
                Err(TxnError::Busy(_))
            ));
            drop(first);
            plain.await;
            compact_beside(&db, &fs, &h, COPY).await.unwrap();
            writer.await;
            let want = contents(&db).await;
            drop(db);
            let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
            same(&contents(&db).await, &want);
            same(&versioned(&db).await, &model.borrow().done);
            // It is written to and compacted again.
            fill(&db, &h, 5).await;
            db.checkpoint().await.unwrap();
            let want = contents(&db).await;
            compact_beside(&db, &fs, &h, "/db/again").await.unwrap();
            drop(db);
            let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
            same(&contents(&db).await, &want);
        })
        .map_err(|e| e.to_string())
    });
}

/// A compaction that is given up at its end leaves the database as it is,
/// and what is committed afterwards is not lost to the unused copy.
#[test]
fn a_compaction_given_up_loses_nothing() {
    let sim = Sim::new(21);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 10).await;
        let a = VTree::named(&db, "a").await.unwrap();
        let mut reader = db.begin_compaction().await.unwrap();
        // An open transaction holds the switch off, and nothing else.
        let w = db.begin().await.unwrap();
        assert!(matches!(
            reader.last_changes().await,
            Err(TxnError::Busy(_))
        ));
        a.put(&w, b"k", b"v").await.unwrap();
        w.commit().await.unwrap();
        assert_eq!(reader.changes_left(), 1);
        reader.last_changes().await.unwrap();
        assert!(matches!(db.begin().await, Err(TxnError::Retired)));
        drop(reader);
        db.go_on_without_copy(&fs).await.unwrap();
        // The same with a copy that was marked as ready already.
        compact_beside(&db, &fs, &h, COPY).await.unwrap();
        assert!(exists(&fs, &format!("{DIR}/{COMPACT_READY}")).await);
        db.go_on_without_copy(&fs).await.unwrap();
        fill(&db, &h, 5).await;
        db.checkpoint().await.unwrap();
        let want = contents(&db).await;
        drop(db);
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        same(&contents(&db).await, &want);
    })
    .unwrap();
}

/// Crash suite: a crash at a random moment of a compaction beside a
/// writer, or of the switch, keeps every commit that returned. The one
/// that was on its way is there whole or not at all.
#[test]
fn crashes_during_a_compaction_beside_writers_lose_nothing() {
    Runner::new("txn-compact-online-crash")
        .faults(FaultConfig::default())
        .run(|sim| {
            let fs = sim.fs();
            let h = sim.handle();
            let model = Rc::new(RefCell::new(Model::default()));
            h.block_on(async {
                let db = Database::create(&fs, Path::new(DIR), ID, config())
                    .await
                    .unwrap();
                fill(&db, &h, 30).await;
                db.checkpoint().await.unwrap();
                model.borrow_mut().done = versioned(&db).await;
            })
            .map_err(|e| e.to_string())?;
            sim.crash();
            for round in 0..3 {
                let task = {
                    let (fs, h, model) = (fs.clone(), h.clone(), Rc::clone(&model));
                    let copy = format!("{COPY}{round}");
                    h.clone().spawn(async move {
                        let Ok(db) = Database::open(&fs, Path::new(DIR), config()).await else {
                            return;
                        };
                        let writer = h.spawn(write_beside(db.clone(), h.clone(), model, 2000));
                        if compact_beside(&db, &fs, &h, &copy).await.is_err() {
                            return;
                        }
                        writer.await;
                        drop(db);
                        let _ = Database::open(&fs, Path::new(DIR), config()).await;
                    })
                };
                let wait = h.random_below(30_000_000);
                h.block_on(h.sleep(Duration::from_nanos(wait)))
                    .map_err(|e| e.to_string())?;
                drop(task);
                sim.crash();
                let got = h
                    .block_on(async {
                        let db = Database::open(&fs, Path::new(DIR), config()).await?;
                        let got = versioned(&db).await;
                        db.begin().await?.commit().await?;
                        Ok::<_, TxnError>(got)
                    })
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("round {round}: {e}"))?;
                let mut m = model.borrow_mut();
                let next = m.next.take();
                if got != m.done && Some(&got) != next.as_ref() {
                    return Err(format!("round {round}: contents changed"));
                }
                m.done = got;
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

/// Renames every file of the database in `from`, and of a copy in its
/// folder [`COPY`], to the same place in `to`.
async fn move_folder(fs: &SimFs, from: &str, to: &str) {
    let mut names = vec![COMPACT_READY.to_owned(), COMPACT_MOVING.to_owned()];
    for sub in ["", "compact/"] {
        names.push(format!("{sub}{DATA_FILE}"));
        let logs = Wal::file_names(fs, Path::new(&format!("{from}/{sub}"))).await;
        names.extend(logs.unwrap().iter().map(|n| format!("{sub}{n}")));
    }
    for name in names {
        if exists(fs, &format!("{from}/{name}")).await {
            rename(fs, &format!("{from}/{name}"), &format!("{to}/{name}")).await;
        }
    }
}

async fn rename(fs: &SimFs, from: &str, to: &str) {
    fs.rename(Path::new(from), Path::new(to)).await.unwrap();
}

/// A database whose copy is finished and marked, closed before the swap,
/// and what it holds.
async fn before_the_swap(fs: &SimFs, h: &SimHandle, rounds: u32) -> Contents {
    let db = Database::create(fs, Path::new(DIR), ID, config())
        .await
        .unwrap();
    fill(&db, h, rounds).await;
    compact_beside(&db, fs, h, COPY).await.unwrap();
    contents(&db).await
}

/// The swap finds the copy in the database's folder, also when that was
/// moved after a crash, and does not touch what is at the old place now.
#[test]
fn a_moved_folder_finishes_its_compaction() {
    // How far the swap had come: not begun; the old log deleted; the data
    // file moved in, too.
    for steps in 0..3 {
        let sim = Sim::new(31 + steps);
        let fs = sim.fs();
        let h = sim.handle();
        h.block_on(async {
            let want = before_the_swap(&fs, &h, 25).await;
            if steps > 0 {
                Wal::remove_files(&fs, Path::new(DIR)).await.unwrap();
                let (ready, moving) = (COMPACT_READY, COMPACT_MOVING);
                rename(&fs, &format!("{DIR}/{ready}"), &format!("{DIR}/{moving}")).await;
            }
            if steps > 1 {
                let (from, to) = (format!("{COPY}/{DATA_FILE}"), format!("{DIR}/{DATA_FILE}"));
                rename(&fs, &from, &to).await;
            }
            move_folder(&fs, DIR, "/moved").await;
            let other = before_the_swap(&fs, &h, 12).await;
            assert!(want != other);

            for (dir, want) in [("/moved", &want), (DIR, &other)] {
                let db = Database::open(&fs, Path::new(dir), config()).await.unwrap();
                same(&contents(&db).await, want);
                assert!(!exists(&fs, &format!("{dir}/{COMPACT_READY}")).await);
                assert!(!exists(&fs, &format!("{dir}/{COMPACT_MOVING}")).await);
            }
        })
        .unwrap();
    }
}

/// Without the whole copy the swap does not begin, and changes nothing: it
/// goes through once the copy is back.
#[test]
fn a_swap_without_its_copy_changes_nothing() {
    let sim = Sim::new(41);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let want = before_the_swap(&fs, &h, 20).await;
        let log = Wal::file_names(&fs, Path::new(DIR)).await.unwrap();
        for file in [DATA_FILE, "wal.ctl"] {
            rename(&fs, &format!("{COPY}/{file}"), "/elsewhere").await;
            let e = Database::open(&fs, Path::new(DIR), config()).await;
            assert!(matches!(e, Err(TxnError::Corrupt(_))), "{:?}", e.err());
            assert!(exists(&fs, &format!("{DIR}/{COMPACT_READY}")).await);
            assert_eq!(Wal::file_names(&fs, Path::new(DIR)).await.unwrap(), log);
            rename(&fs, "/elsewhere", &format!("{COPY}/{file}")).await;
        }
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        same(&contents(&db).await, &want);
    })
    .unwrap();
}

/// A copy outside the database's folder would be lost when that is moved.
#[test]
fn a_copy_elsewhere_is_not_used() {
    let sim = Sim::new(42);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 5).await;
        assert!(compact_beside(&db, &fs, &h, "/copy").await.is_err());
        assert!(!exists(&fs, &format!("{DIR}/{COMPACT_READY}")).await);
        db.go_on_without_copy(&fs).await.unwrap();
        fill(&db, &h, 5).await;
    })
    .unwrap();
}
