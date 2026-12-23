//! The index build after a bulk import (decision `bulk-import`): one pass
//! over the documents fills the value index, the full-text indexes and
//! the range indexes. It gives the indexes a transaction would have, the
//! same on any number of threads; a crash in it is made good at the next
//! open; and a document stored while it runs leaves the indexes deferred
//! instead of missing from them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::Cell;
use std::ops::Bound;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use urdr_bufmgr::BufferConfig;
use urdr_catalog::{Catalog, CatalogError, CollectionSettings};
use urdr_fulltext::{FtHit, FtQuery, FullTextDef};
use urdr_index::{
    KeyField, KeyForm, KeyType, NameTest, NodeTest, RangeIndexDef, Step, StepAxis, ValueHit,
};
use urdr_sim::{FaultConfig, Runner, Sim, SimFs};
use urdr_txn::{Database, DbConfig, Snapshot, TxnError, VTree, WallClock};
use urdr_wal::WalConfig;

const DIR: &str = "/db";
const ID: [u8; 16] = *b"catalog-build!!!";

/// Every tree a build writes.
const INDEX_TREES: [&str; 7] = [
    "idx.value",
    "idx.range",
    "idx.range.docs",
    "ft.post",
    "ft.shared",
    "ft.units",
    "ft.stats",
];

/// A clock that ticks one second per reading, so stored times do not
/// depend on the machine.
#[derive(Default)]
struct TestClock(Cell<i64>);

impl WallClock for TestClock {
    fn now_micros(&self) -> i64 {
        self.0.set(self.0.get() + 1_000_000);
        self.0.get()
    }
}

/// A small page cache, so pages reach the disk during a build.
fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity: 96,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 4 * 1024 * 1024,
        },
    }
}

async fn open(fs: &SimFs, create: bool, threads: usize) -> (Database<SimFs>, Catalog<SimFs>) {
    let db = if create {
        Database::create(fs, Path::new(DIR), ID, config())
            .await
            .unwrap()
    } else {
        Database::open(fs, Path::new(DIR), config()).await.unwrap()
    };
    let cat = Catalog::open_with_threads(&db, Rc::new(TestClock::default()), threads)
        .await
        .unwrap();
    (db, cat)
}

fn step(name: &str) -> Vec<Step> {
    vec![Step {
        axis: StepAxis::Descendant,
        kind: NodeTest::Element,
        name: NameTest::local(name),
    }]
}

/// A range index on the string value of every `name` element.
fn range_on(name: &str) -> RangeIndexDef {
    RangeIndexDef {
        target: step(name),
        fields: vec![KeyField {
            expr: ".".into(),
            ty: KeyType::String { collation: None },
        }],
    }
}

/// Document `n`: `pes` in every one, `w0` to `w6` in turn, a word of its
/// own, and a `k` with one of five values.
fn doc(n: usize) -> String {
    format!(
        "<r><e>pes w{} Věc</e><k>v{}</k><e>x{n}</e></r>",
        n % 7,
        n % 5
    )
}

/// Three collections, each with a full-text index on `e` and range
/// indexes on `e` and `k`:
///
/// - `a` holds 5 documents and is left alone;
/// - `c` holds 4 documents, then is filled as by a bulk import (`defer`)
///   with `docs` more, one replaced and one deleted;
/// - `v` holds 6 documents and has its value index turned off and on
///   (`defer`), which defers that alone.
///
/// Without `defer` the same documents are stored with every index kept in
/// each transaction.
async fn load(db: &Database<SimFs>, cat: &Catalog<SimFs>, docs: usize, defer: bool) {
    let t = db.begin().await.unwrap();
    for c in ["a", "c", "v"] {
        cat.create_collection(&t, c, CollectionSettings::default())
            .await
            .unwrap();
        cat.create_fulltext_index(&t, c, "ft", FullTextDef::elements("e"))
            .await
            .unwrap();
        cat.create_index(&t, c, "r", range_on("e")).await.unwrap();
        cat.create_index(&t, c, "k", range_on("k")).await.unwrap();
    }
    for (c, count) in [("a", 5), ("c", 4), ("v", 6)] {
        for n in 0..count {
            cat.store_xml(&t, c, &format!("old{n}"), doc(100 + n).as_bytes())
                .await
                .unwrap();
        }
    }
    t.commit().await.unwrap();
    if defer {
        assert!(cat.defer_value_index("c").await.unwrap());
        let t = db.begin().await.unwrap();
        assert!(cat.set_value_index(&t, "v", false).await.unwrap());
        assert!(cat.set_value_index(&t, "v", true).await.unwrap());
        t.commit().await.unwrap();
    }
    for n in 0..docs {
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", &format!("d{n}"), doc(n).as_bytes())
            .await
            .unwrap();
        t.commit().await.unwrap();
    }
    let t = db.begin().await.unwrap();
    cat.store_xml(&t, "c", "old1", doc(201).as_bytes())
        .await
        .unwrap();
    cat.delete_document(&t, "c", "old2").await.unwrap();
    cat.store_xml(&t, "v", "new", doc(300).as_bytes())
        .await
        .unwrap();
    t.commit().await.unwrap();
}

/// What the indexes answer: full-text hits, every range entry and value
/// lookups, per collection.
#[derive(Debug, PartialEq)]
struct Answers {
    text: Vec<Vec<FtHit>>,
    ranges: Vec<Vec<ValueHit>>,
    values: Vec<Vec<ValueHit>>,
}

async fn answers(cat: &Catalog<SimFs>, s: &Snapshot) -> Answers {
    let mut out = Answers {
        text: Vec::new(),
        ranges: Vec::new(),
        values: Vec::new(),
    };
    for c in ["a", "c", "v"] {
        let info = cat.fulltext_index(s, c, "ft").await.unwrap().unwrap();
        let h = cat.fulltext_handle(&info).unwrap();
        for word in ["pes", "w3", "x17", "vec", "x201", "x102", "x300"] {
            let q = FtQuery::Words(word.into());
            out.text
                .push(cat.fulltext().search(s, &h, &q, usize::MAX).await.unwrap());
        }
        for name in ["r", "k"] {
            let info = cat.index(s, c, name).await.unwrap().unwrap();
            let h = cat.range_handle(&info).unwrap();
            out.ranges.push(
                cat.ranges()
                    .range(s, &h, Bound::Unbounded, Bound::Unbounded, None)
                    .await
                    .unwrap(),
            );
        }
    }
    for (name, value) in [("k", "v3"), ("k", "v0"), ("e", "x17"), ("e", "x300")] {
        out.values.push(
            cat.values()
                .find_eq(s, cat.paths(), &step(name), value, KeyForm::Exact, None)
                .await
                .unwrap(),
        );
    }
    out
}

/// Every record of the index trees, as stored.
async fn index_records(db: &Database<SimFs>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let s = db.snapshot();
    let mut out = Vec::new();
    for name in INDEX_TREES {
        let tree = VTree::named(db, name).await.unwrap();
        out.extend(tree.range_limit(db, &s, &[], None, 1 << 20).await.unwrap());
    }
    out
}

async fn deferred(cat: &Catalog<SimFs>, db: &Database<SimFs>, c: &str) -> (bool, bool) {
    let info = cat.collection(&db.snapshot(), c).await.unwrap().unwrap();
    (info.values_deferred, info.indexes_deferred)
}

/// One build fills the value index, the full-text index and both range
/// indexes of a bulk import's collection, and the value index of a
/// collection that deferred it alone, keeping every other collection's
/// entries. The indexes answer as those kept in each transaction do, and
/// on any number of threads the build does the same disk operations and
/// stores the same bytes (decision `parallel-builds`).
#[test]
fn one_build_fills_every_deferred_index_the_same_on_any_number_of_threads() {
    let kept = {
        let sim = Sim::new(31);
        let fs = sim.fs();
        sim.handle()
            .block_on(async {
                let (db, cat) = open(&fs, true, 1).await;
                load(&db, &cat, 70, false).await;
                answers(&cat, &db.snapshot()).await
            })
            .unwrap()
    };
    assert!(kept.text.iter().any(|hits| hits.len() > 60));
    assert!(kept.ranges.iter().all(|hits| !hits.is_empty()));
    assert!(kept.values.iter().all(|hits| !hits.is_empty()));

    let mut built = Vec::new();
    for threads in [1, 2, 4] {
        let sim = Sim::new(31);
        let fs = sim.fs();
        let h = sim.handle();
        let (found, records) = h
            .block_on(async {
                let (db, cat) = open(&fs, true, threads).await;
                load(&db, &cat, 70, true).await;
                assert_eq!(deferred(&cat, &db, "a").await, (false, false));
                assert_eq!(deferred(&cat, &db, "c").await, (true, true));
                assert_eq!(deferred(&cat, &db, "v").await, (true, false));
                cat.build_value_indexes().await.unwrap();
                for c in ["a", "c", "v"] {
                    assert_eq!(deferred(&cat, &db, c).await, (false, false));
                }
                let found = answers(&cat, &db.snapshot()).await;
                (found, index_records(&db).await)
            })
            .unwrap();
        assert_eq!(found, kept, "{threads} threads");
        built.push((h.trace_hash(), records));
    }
    assert!(built[0].1.len() > 500);
    assert_eq!(built[0], built[1], "2 threads");
    assert_eq!(built[0], built[2], "4 threads");
}

/// What a finished build of the crash test's collection answers: full-text
/// hits of `pes`, entries of range index `r`, and `k` elements equal to
/// `v3`.
async fn counts(cat: &Catalog<SimFs>, s: &Snapshot) -> (usize, usize, usize) {
    let info = cat.fulltext_index(s, "c", "ft").await.unwrap().unwrap();
    let h = cat.fulltext_handle(&info).unwrap();
    let text = cat
        .fulltext()
        .search(s, &h, &FtQuery::Words("pes".into()), usize::MAX)
        .await
        .unwrap()
        .len();
    let info = cat.index(s, "c", "r").await.unwrap().unwrap();
    let h = cat.range_handle(&info).unwrap();
    let ranges = cat
        .ranges()
        .range(s, &h, Bound::Unbounded, Bound::Unbounded, None)
        .await
        .unwrap()
        .len();
    let values = cat
        .values()
        .find_eq(s, cat.paths(), &step("k"), "v3", KeyForm::Exact, None)
        .await
        .unwrap()
        .len();
    (text, ranges, values)
}

/// Marks collection `c` as a bulk import cut short does and replaces some
/// of its documents (new IDs, same content), so none of their entries are
/// written.
async fn cut_short(db: &Database<SimFs>, cat: &Catalog<SimFs>) {
    assert!(cat.defer_value_index("c").await.unwrap());
    for n in [3, 8, 10, 20, 38] {
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", &format!("d{n}"), doc(n).as_bytes())
            .await
            .unwrap();
        t.commit().await.unwrap();
    }
    db.checkpoint().await.unwrap();
}

/// A crash at any moment of the build at open, in its pass, its
/// transactions, either swap or the clearing of the marks, leaves indexes
/// that the next open finds complete or builds again from the start: no
/// index is ever used half built.
#[test]
fn a_crash_during_the_build_is_made_good_at_the_next_open() {
    Runner::new("catalog-shared-build-crash")
        .faults(FaultConfig::default())
        .run(|sim| {
            let fs = sim.fs();
            let h = sim.handle();
            h.block_on(async {
                let (db, cat) = open(&fs, true, 2).await;
                let t = db.begin().await.unwrap();
                cat.create_collection(&t, "c", CollectionSettings::default())
                    .await
                    .unwrap();
                cat.create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
                    .await
                    .unwrap();
                cat.create_index(&t, "c", "r", range_on("e")).await.unwrap();
                for n in 0..40 {
                    cat.store_xml(&t, "c", &format!("d{n}"), doc(n).as_bytes())
                        .await
                        .unwrap();
                }
                t.commit().await.unwrap();
                cut_short(&db, &cat).await;
            })
            .map_err(|e| e.to_string())?;
            sim.crash();
            for round in 0..2 {
                // Each round opens the database, which builds the deferred
                // indexes, and crashes at a random moment.
                let fs2 = fs.clone();
                let task = h.spawn(async move {
                    let Ok(db) = Database::open(&fs2, Path::new(DIR), config()).await else {
                        return;
                    };
                    let _ = Catalog::open_with_threads(&db, Rc::new(TestClock::default()), 2).await;
                });
                let wait = h.random_below(20_000_000);
                h.block_on(h.sleep(Duration::from_nanos(wait)))
                    .map_err(|e| e.to_string())?;
                drop(task);
                sim.crash();
                let found = h
                    .block_on(async {
                        let e = |e: &dyn std::fmt::Display| e.to_string();
                        let db = Database::open(&fs, Path::new(DIR), config())
                            .await
                            .map_err(|x| e(&x))?;
                        let cat = Catalog::open_with_threads(&db, Rc::new(TestClock::default()), 2)
                            .await
                            .map_err(|x| e(&x))?;
                        let found = (
                            deferred(&cat, &db, "c").await,
                            counts(&cat, &db.snapshot()).await,
                        );
                        cut_short(&db, &cat).await;
                        Ok::<_, String>(found)
                    })
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("round {round}: {e}"))?;
                // 40 documents with `pes`, two `e` each, and `v3` in 8.
                if found != ((false, false), (40, 80, 8)) {
                    return Err(format!("round {round}: {found:?}"));
                }
                sim.crash();
            }
            Ok(())
        });
}

/// Runs a build as a task of its own and, once it has read which documents
/// to build from and begun to write, stores document `name` in
/// `collection` in another transaction. Returns what the build returned.
async fn build_with_a_store_meanwhile(
    h: &urdr_sim::SimHandle,
    db: &Database<SimFs>,
    cat: &Rc<Catalog<SimFs>>,
    collection: &str,
    name: &str,
) -> Result<(), CatalogError> {
    // Read as stored, without a snapshot: a build that commits does not
    // start while a snapshot is in use.
    let units = VTree::named(db, "ft.units").await.unwrap().tree();
    let stored = async || {
        let mut records = Vec::new();
        units
            .scan(db.trees(), b"", |k, v| {
                records.push((k.to_vec(), v.to_vec()));
                true
            })
            .await
            .unwrap();
        records
    };
    let before = stored().await;
    let build = h.spawn({
        let cat = Rc::clone(cat);
        async move { cat.build_value_indexes().await }
    });
    // The build takes its snapshot, then clears the full-text index of
    // `c` and writes it again: wait until it has begun to.
    for turn in 0.. {
        assert!(turn < 200_000, "the build never began to write");
        // Simulated time must pass for the build's reads and writes.
        h.sleep(Duration::from_micros(20)).await;
        if stored().await != before {
            break;
        }
    }
    let t = db.begin().await.unwrap();
    cat.store_xml(&t, collection, name, doc(300).as_bytes())
        .await
        .unwrap();
    t.commit().await.unwrap();
    // One build at a time.
    assert!(matches!(
        cat.build_value_indexes().await,
        Err(CatalogError::Txn(TxnError::Busy(_)))
    ));
    build.await
}

/// A document stored in the collection while its deferred indexes are
/// built would be missing from them. The build notices before it turns
/// the indexes on: it fails as busy and leaves them deferred, and the next
/// build has the document.
#[test]
fn a_document_stored_during_the_build_leaves_the_indexes_deferred() {
    let sim = Sim::new(32);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true, 2).await;
        load(&db, &cat, 120, true).await;
        let cat = Rc::new(cat);
        let built = build_with_a_store_meanwhile(&h, &db, &cat, "c", "slipped").await;
        assert!(
            matches!(built, Err(CatalogError::Txn(TxnError::Busy(_)))),
            "{built:?}"
        );
        assert_eq!(deferred(&cat, &db, "c").await, (true, true));
        assert_eq!(deferred(&cat, &db, "v").await, (true, false));

        cat.build_value_indexes().await.unwrap();
        for c in ["a", "c", "v"] {
            assert_eq!(deferred(&cat, &db, c).await, (false, false));
        }
        // The indexes are those of a database that kept them all along.
        let found = answers(&cat, &db.snapshot()).await;
        let kept = {
            let sim = Sim::new(32);
            let fs = sim.fs();
            sim.handle()
                .block_on(async {
                    let (db, cat) = open(&fs, true, 1).await;
                    load(&db, &cat, 120, false).await;
                    let t = db.begin().await.unwrap();
                    cat.store_xml(&t, "c", "slipped", doc(300).as_bytes())
                        .await
                        .unwrap();
                    t.commit().await.unwrap();
                    answers(&cat, &db.snapshot()).await
                })
                .unwrap()
        };
        assert_eq!(found, kept);
    })
    .unwrap();
}

/// A document stored meanwhile in a collection the build only keeps the
/// value entries of was indexed in its own transaction: the build keeps
/// its entries too, and finishes.
#[test]
fn a_document_stored_elsewhere_during_the_build_keeps_its_entries() {
    let sim = Sim::new(33);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true, 2).await;
        load(&db, &cat, 120, true).await;
        let cat = Rc::new(cat);
        build_with_a_store_meanwhile(&h, &db, &cat, "a", "meanwhile")
            .await
            .unwrap();
        for c in ["a", "c", "v"] {
            assert_eq!(deferred(&cat, &db, c).await, (false, false));
        }
        let found = answers(&cat, &db.snapshot()).await;
        let kept = {
            let sim = Sim::new(33);
            let fs = sim.fs();
            sim.handle()
                .block_on(async {
                    let (db, cat) = open(&fs, true, 1).await;
                    load(&db, &cat, 120, false).await;
                    let t = db.begin().await.unwrap();
                    cat.store_xml(&t, "a", "meanwhile", doc(300).as_bytes())
                        .await
                        .unwrap();
                    t.commit().await.unwrap();
                    answers(&cat, &db.snapshot()).await
                })
                .unwrap()
        };
        assert_eq!(found, kept);
    })
    .unwrap();
}

/// A build that commits transactions of its own refuses to start while a
/// transaction or any snapshot is open, before it does any work: its
/// commits would leave the snapshot behind, and the swap at its end would
/// be refused. A build of the value index alone commits nothing, and runs
/// beside a reader of the newest commit, as it always has.
#[test]
fn a_build_that_commits_waits_for_open_snapshots() {
    let sim = Sim::new(34);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true, 2).await;
        load(&db, &cat, 20, true).await;
        let before = index_records(&db).await;

        let reader = db.snapshot();
        assert!(matches!(
            cat.build_value_indexes().await,
            Err(CatalogError::Txn(TxnError::Busy(_)))
        ));
        drop(reader);
        let t = db.begin().await.unwrap();
        assert!(matches!(
            cat.build_value_indexes().await,
            Err(CatalogError::Txn(TxnError::Busy(_)))
        ));
        t.abort().await.unwrap();
        // Refused before anything was cleared or written.
        assert_eq!(index_records(&db).await, before);
        assert_eq!(deferred(&cat, &db, "c").await, (true, true));
        cat.build_value_indexes().await.unwrap();
        assert_eq!(deferred(&cat, &db, "c").await, (false, false));

        // The value index alone.
        let t = db.begin().await.unwrap();
        assert!(cat.set_value_index(&t, "v", false).await.unwrap());
        assert!(cat.set_value_index(&t, "v", true).await.unwrap());
        t.commit().await.unwrap();
        assert_eq!(deferred(&cat, &db, "v").await, (true, false));
        let reader = db.snapshot();
        cat.build_value_indexes().await.unwrap();
        drop(reader);
        assert_eq!(deferred(&cat, &db, "v").await, (false, false));
        let s = db.snapshot();
        let hits = cat
            .values()
            .find_eq(&s, cat.paths(), &step("e"), "x300", KeyForm::Exact, None)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
    })
    .unwrap();
}

/// A caller that says there is no room for the deferred indexes gets the
/// catalog without them, and is asked for the space of what is built and
/// what is copied: `c` with all its indexes, `v` with its value index
/// alone, and the value entries of `a`.
#[test]
fn deferred_indexes_wait_for_room_when_a_database_opens() {
    let sim = Sim::new(33);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true, 1).await;
        assert_eq!(cat.build_space().await.unwrap(), None);
        load(&db, &cat, 40, true).await;
        let mut stored = Vec::new();
        for c in ["a", "c", "v"] {
            let docs = cat.documents(&db.snapshot(), c).await.unwrap();
            stored.push(docs.iter().map(|d| d.size).sum::<u64>());
        }
        drop((db, cat));

        let asked = Cell::new(0);
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        let open_with = |room: bool| {
            let asked = &asked;
            Catalog::open_if_room(&db, Rc::new(TestClock::default()), 1, move |space| {
                asked.set(space);
                room
            })
        };
        let cat = open_with(false).await.unwrap();
        assert_eq!(asked.get(), 2 * stored[0] + 5 * stored[1] + 3 * stored[2]);
        assert_eq!(deferred(&cat, &db, "c").await, (true, true));
        assert_eq!(deferred(&cat, &db, "v").await, (true, false));
        drop(cat);

        let cat = open_with(true).await.unwrap();
        for c in ["a", "c", "v"] {
            assert_eq!(deferred(&cat, &db, c).await, (false, false));
        }
        assert_eq!(cat.build_space().await.unwrap(), None);
    })
    .unwrap();
}
