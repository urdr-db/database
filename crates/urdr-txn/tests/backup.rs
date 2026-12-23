//! Backup tests (decision `database-backup`): a backup holds exactly the
//! records committed when it began, opens as a database of its own, and
//! never replaces the database it was copied from; the database goes on
//! taking writes while it is copied and afterwards, and a crash during a
//! backup changes nothing.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::BTreeMap;
use std::path::Path;

use urdr_bufmgr::BufferConfig;
use urdr_sim::{FaultConfig, Runner, Sim, SimFs, SimHandle};
use urdr_txn::{COMPACT_MOVING, COMPACT_READY, CopyWriter, Database, DbConfig, TxnError, VTree};
use urdr_wal::WalConfig;

const DIR: &str = "/db";
const BACKUP: &str = "/backups/one";
const ID: [u8; 16] = *b"backup--test-db!";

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
fn a_backup_holds_the_data_as_it_was_and_the_database_goes_on() {
    let sim = Sim::new(11);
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

        let stats = db
            .backup_into(&fs, Path::new(BACKUP), config())
            .await
            .unwrap();
        assert_eq!(stats.trees, 3);
        assert_eq!(
            stats.records,
            want.values().map(|t| t.len() as u64).sum::<u64>()
        );
        // Nothing marks the backup to be swapped in.
        assert!(!exists(&fs, &format!("{DIR}/{COMPACT_READY}")).await);
        assert!(!exists(&fs, &format!("{DIR}/{COMPACT_MOVING}")).await);

        // The database takes writes at once.
        let a = VTree::named(&db, "a").await.unwrap();
        let w = db.begin().await.unwrap();
        a.put(&w, b"after", b"backup").await.unwrap();
        w.commit().await.unwrap();
        let now = contents(&db).await;
        drop(db);

        // The backup opens as a database of its own, as it was.
        let backup = Database::open(&fs, Path::new(BACKUP), config())
            .await
            .unwrap();
        assert_eq!(contents(&backup).await, want);
        let w = backup.begin().await.unwrap();
        w.commit().await.unwrap();
        drop(backup);

        // The original reopens as it is now, not as the backup.
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        assert_eq!(contents(&db).await, now);
    })
    .unwrap();
}

/// A backup needs no transaction to end: one that is still open, or was
/// dropped without an end, is not in it, whatever becomes of it later.
#[test]
fn a_backup_leaves_out_what_was_not_committed() {
    let sim = Sim::new(12);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 20).await;
        let want = contents(&db).await;
        let a = VTree::named(&db, "a").await.unwrap();
        let old = want["a"].keys().next().unwrap().clone();
        let w = db.begin().await.unwrap();
        a.put(&w, b"k", b"v").await.unwrap();
        a.put(&w, &old, b"changed").await.unwrap();
        let dropped = db.begin().await.unwrap();
        a.put(&dropped, b"dropped", b"v").await.unwrap();
        drop(dropped);
        db.backup_into(&fs, Path::new(BACKUP), config())
            .await
            .unwrap();
        w.commit().await.unwrap();
        let now = contents(&db).await;
        assert_eq!(now["a"][&old], b"changed");
        // Backups may follow each other, and compaction after them.
        db.backup_into(&fs, Path::new("/backups/two"), config())
            .await
            .unwrap();
        db.compact_into(&fs, Path::new("/db/compact"), config())
            .await
            .unwrap();
        assert!(matches!(
            db.backup_into(&fs, Path::new("/backups/three"), config())
                .await,
            Err(TxnError::Retired)
        ));
        drop(db);
        for (dir, want) in [(BACKUP, want), ("/backups/two", now)] {
            let backup = Database::open(&fs, Path::new(dir), config()).await.unwrap();
            assert_eq!(contents(&backup).await, want, "{dir}");
        }
    })
    .unwrap();
}

/// While a copy is read, nothing may change records under its snapshot:
/// no rebuild and no compaction. Both work again once it is dropped.
#[test]
fn a_copy_holds_off_rebuilds_and_compactions() {
    let sim = Sim::new(13);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        fill(&db, &h, 5).await;
        let a = VTree::named(&db, "a").await.unwrap();
        let one = db.begin_copy().await.unwrap();
        let two = db.begin_copy().await.unwrap();
        drop(one);
        assert!(db.is_copying());
        assert!(matches!(a.rebuild(&db).await, Err(TxnError::Busy(_))));
        assert!(matches!(db.check_idle().await, Err(TxnError::Busy(_))));
        assert!(matches!(
            db.compact_into(&fs, Path::new("/db/compact"), config())
                .await,
            Err(TxnError::Busy(_))
        ));
        drop(two);
        assert!(!db.is_copying());
        let rebuild = a.rebuild(&db).await.unwrap();
        assert!(matches!(db.begin_copy().await, Err(TxnError::Busy(_))));
        assert!(!db.is_copying());
        drop(rebuild);
        db.compact_into(&fs, Path::new("/db/compact"), config())
            .await
            .unwrap();
    })
    .unwrap();
}

/// Writers, checkpoints and garbage collection go on while the copy is
/// read in small pieces and written by a task of its own. The backup holds
/// exactly the moment it began.
#[test]
fn a_backup_beside_writers_holds_the_moment_it_began() {
    Runner::new("txn-backup-writers").run(|sim| {
        let fs = sim.fs();
        let h = sim.handle();
        h.block_on(async {
            let db = Database::create(&fs, Path::new(DIR), ID, config())
                .await
                .unwrap();
            fill(&db, &h, 40).await;
            // A transaction begun before the backup, ended during it.
            let a = VTree::named(&db, "a").await.unwrap();
            let open = db.begin().await.unwrap();
            a.put(&open, &7u32.to_be_bytes(), b"open").await.unwrap();

            let want = contents(&db).await;
            let mut reader = db.begin_copy().await.unwrap();
            let mut writer = CopyWriter::create(
                &fs,
                Path::new(BACKUP),
                reader.database_id(),
                reader.pages(),
                config(),
            )
            .await
            .unwrap();
            let others = {
                let (db, h2) = (db.clone(), h.clone());
                h.spawn(async move { fill_beside(&db, &h2, 30).await })
            };
            let mut open = Some(open);
            let bytes = 1 + h.random_below(4000) as usize;
            while let Some(piece) = reader.next(bytes).await.unwrap() {
                if h.random_chance(0.1) {
                    if let Some(w) = open.take() {
                        w.commit().await.unwrap();
                    }
                }
                writer.add(piece).await.unwrap();
                h.sleep(std::time::Duration::from_micros(h.random_below(300)))
                    .await;
            }
            drop(reader);
            let stats = writer.finish().await.unwrap().stats;
            others.await;
            drop(open);
            let records: usize = want.values().map(BTreeMap::len).sum();
            assert_eq!(stats.records, records as u64);
            let backup = Database::open(&fs, Path::new(BACKUP), config())
                .await
                .unwrap();
            assert_eq!(contents(&backup).await, want);
            // What the copy held back is collected once it is gone.
            db.begin().await.unwrap().commit().await.unwrap();
            assert!(db.collect_garbage().await.unwrap().undo_pages_left <= 1);
        })
        .map_err(|e| e.to_string())
    });
}

/// Transactions that may meet the locks of others: a write that conflicts
/// gives its transaction up.
async fn fill_beside(db: &Database<SimFs>, h: &SimHandle, rounds: u32) {
    let a = VTree::named(db, "a").await.unwrap();
    let b = VTree::named(db, "b").await.unwrap();
    let raw = db.named_tree("raw").await.unwrap();
    for round in 0..rounds {
        let w = db.begin().await.unwrap();
        let mut conflict = false;
        for _ in 0..30 {
            let k = (h.random_below(700) as u32).to_be_bytes();
            let tree = if h.random_chance(0.7) { a } else { b };
            let r = if h.random_chance(0.3) {
                tree.delete(&w, &k).await.map(|_| ())
            } else {
                tree.put(&w, &k, &[0xEE; 150]).await
            };
            match r {
                Ok(()) => {}
                Err(TxnError::WriteConflict) => {
                    conflict = true;
                    break;
                }
                Err(e) => panic!("{e}"),
            }
        }
        if conflict || h.random_chance(0.2) {
            w.abort().await.unwrap();
        } else {
            w.commit().await.unwrap();
        }
        raw.put(db.trees(), &round.to_be_bytes(), b"later")
            .await
            .unwrap();
        if round % 7 == 6 {
            db.checkpoint().await.unwrap();
        }
    }
}

/// Crash suite: a crash at a random moment of a backup drops, tears and
/// reorders unsynced writes. The database must then open with the same
/// contents and take writes; a backup cut short is never swapped in.
#[test]
fn crashes_during_a_backup_lose_nothing() {
    Runner::new("txn-backup-crash")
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
                let backup = format!("{BACKUP}{round}");
                let task = h.spawn(async move {
                    let Ok(db) = Database::open(&fs2, Path::new(DIR), config()).await else {
                        return;
                    };
                    let _ = db.backup_into(&fs2, Path::new(&backup), config()).await;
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
