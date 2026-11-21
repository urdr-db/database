//! P1-13 slice 1 tests: collections and documents are transactional; an
//! abort or a crash leaves no half-made object.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use urdr_bufmgr::BufferConfig;
use urdr_catalog::{Catalog, CatalogError, CollectionSettings, DocumentKind};
use urdr_index::{KeyForm, NameTest, NodeTest, Step, StepAxis};
use urdr_sim::{FaultConfig, Runner, Sim, SimFs};
use urdr_txn::{Database, DbConfig, VTree, WallClock};
use urdr_wal::WalConfig;
use urdr_xdm::TreeSource;
use urdr_xml_parse::{ParseOptions, parse_to_events};

const DIR: &str = "/db";
const ID: [u8; 16] = *b"catalog-test!!!!";

/// A clock that ticks one second per reading.
#[derive(Default)]
struct TestClock(Cell<i64>);

impl WallClock for TestClock {
    fn now_micros(&self) -> i64 {
        self.0.set(self.0.get() + 1_000_000);
        self.0.get()
    }
}

fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity: 256,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 4 * 1024 * 1024,
        },
    }
}

fn haller() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures/haller1_0001-0017.xml"),
    )
    .unwrap()
}

async fn open(fs: &SimFs, create: bool) -> (Database<SimFs>, Catalog<SimFs>) {
    let db = if create {
        Database::create(fs, Path::new(DIR), ID, config())
            .await
            .unwrap()
    } else {
        Database::open(fs, Path::new(DIR), config()).await.unwrap()
    };
    let cat = Catalog::open(&db, Rc::new(TestClock::default()))
        .await
        .unwrap();
    (db, cat)
}

#[test]
fn collections_and_documents_are_transactional() {
    let sim = Sim::new(11);
    let fs = sim.fs();
    let h = sim.handle();
    let xml = haller();
    let expected = parse_to_events(&xml, ParseOptions::default()).unwrap();
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        // An aborted transaction leaves nothing behind.
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "dict", CollectionSettings::default())
            .await
            .unwrap();
        cat.store_xml(&t, "dict", "haller.xml", &xml).await.unwrap();
        t.abort().await.unwrap();
        let s = db.snapshot();
        assert!(cat.collections(&s).await.unwrap().is_empty());

        let t = db.begin().await.unwrap();
        let c = cat
            .create_collection(&t, "dict", CollectionSettings::default())
            .await
            .unwrap();
        assert!(matches!(
            cat.create_collection(&t, "dict", CollectionSettings::default())
                .await,
            Err(CatalogError::Exists(_))
        ));
        assert!(matches!(
            cat.create_collection(&t, "", CollectionSettings::default())
                .await,
            Err(CatalogError::InvalidName(_))
        ));
        let d = cat.store_xml(&t, "dict", "haller.xml", &xml).await.unwrap();
        assert_eq!(d.kind, DocumentKind::Xml);
        assert!(d.size > 0);
        cat.store_binary(&t, "dict", "logo.png", &[7u8; 5000])
            .await
            .unwrap();
        t.commit().await.unwrap();

        let s = db.snapshot();
        assert_eq!(cat.collections(&s).await.unwrap(), vec![c.clone()]);
        let docs = cat.documents(&s, "dict").await.unwrap();
        assert_eq!(
            docs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            vec!["haller.xml", "logo.png"]
        );
        let doc = cat
            .read_xml(&s, "dict", "haller.xml")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(doc.events(), expected);
        // The path index finds every lemma, and each label resolves to one.
        let lemmas = cat
            .paths()
            .find(
                &s,
                &[Step {
                    axis: StepAxis::Descendant,
                    kind: NodeTest::Element,
                    name: NameTest::local("lemma"),
                }],
                Some(d.id),
            )
            .await
            .unwrap();
        assert!(lemmas.len() > 100, "{}", lemmas.len());
        // The value index answers //lemma[. = 'všemír'] in one lookup.
        let hits = cat
            .values()
            .find_eq(
                &s,
                cat.paths(),
                &[Step {
                    axis: StepAxis::Descendant,
                    kind: NodeTest::Element,
                    name: NameTest::local("lemma"),
                }],
                "všemír",
                KeyForm::Exact,
                None,
            )
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].certain);
        assert!(lemmas.iter().any(|p| *p == hits[0].posting));
        // Folded, it is found without accents and in capitals too.
        let folded = cat
            .values()
            .find_eq(
                &s,
                cat.paths(),
                &[Step {
                    axis: StepAxis::Descendant,
                    kind: NodeTest::Element,
                    name: NameTest::local("lemma"),
                }],
                "VSEMIR",
                KeyForm::Folded,
                None,
            )
            .await
            .unwrap();
        assert!(folded.contains(&hits[0]), "{folded:?}");
        for h in &folded {
            assert!(h.certain);
            let k = doc.find(&h.posting.label).unwrap();
            assert_eq!(urdr_collation::fold(&doc.string_value(k)), "vsemir");
        }
        for p in &lemmas {
            let k = doc.find(&p.label).unwrap();
            assert_eq!(TreeSource::name(&*doc, k).unwrap().local_name(), "lemma");
        }
        assert_eq!(
            cat.read_binary(&s, "dict", "logo.png")
                .await
                .unwrap()
                .unwrap(),
            vec![7u8; 5000]
        );

        // A transaction cut off by a crash leaves nothing behind either.
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "half", CollectionSettings::default())
            .await
            .unwrap();
        cat.store_xml(&t, "half", "x.xml", b"<x/>").await.unwrap();
        cat.rename_collection(&t, "dict", "dictionary")
            .await
            .unwrap();
        db.trees().flush_log().await.unwrap();
        std::mem::forget(t);
    })
    .unwrap();
    sim.crash();
    h.block_on(async {
        let (db, cat) = open(&fs, false).await;
        let s = db.snapshot();
        let names: Vec<String> = cat
            .collections(&s)
            .await
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, vec!["dict".to_owned()]);
        let doc = cat
            .read_xml(&s, "dict", "haller.xml")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(doc.events(), expected);

        // Renames and drops.
        let t = db.begin().await.unwrap();
        cat.rename_collection(&t, "dict", "dictionary")
            .await
            .unwrap();
        cat.rename_document(&t, "dictionary", "haller.xml", "h1.xml")
            .await
            .unwrap();
        assert!(
            cat.delete_document(&t, "dictionary", "logo.png")
                .await
                .unwrap()
        );
        t.commit().await.unwrap();
        let s2 = db.snapshot();
        assert!(
            cat.read_xml(&s2, "dictionary", "h1.xml")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            cat.read_binary(&s2, "dictionary", "logo.png")
                .await
                .unwrap()
                .is_none()
        );
        // The snapshot from before still sees the old names.
        assert!(
            cat.read_binary(&s, "dict", "logo.png")
                .await
                .unwrap()
                .is_some()
        );

        let t = db.begin().await.unwrap();
        cat.drop_collection(&t, "dictionary").await.unwrap();
        t.commit().await.unwrap();
        assert!(cat.collections(&db.snapshot()).await.unwrap().is_empty());
        db.checkpoint().await.unwrap();
    })
    .unwrap();
    sim.crash();
    h.block_on(async {
        let (db, cat) = open(&fs, false).await;
        assert!(cat.collections(&db.snapshot()).await.unwrap().is_empty());
        // IDs are never reused after a crash.
        let t = db.begin().await.unwrap();
        let c = cat
            .create_collection(&t, "again", CollectionSettings::default())
            .await
            .unwrap();
        assert!(c.id > 3);
        t.commit().await.unwrap();
    })
    .unwrap();
}

#[test]
fn value_index_can_be_turned_off_per_collection() {
    let sim = Sim::new(12);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (db, cat) = open(&fs, true).await;
            let t = db.begin().await.unwrap();
            let off = CollectionSettings {
                path_index: false,
                ..CollectionSettings::default()
            };
            cat.create_collection(&t, "on", CollectionSettings::default())
                .await
                .unwrap();
            cat.create_collection(&t, "off", off).await.unwrap();
            cat.store_xml(&t, "on", "a.xml", b"<r><k>x</k></r>")
                .await
                .unwrap();
            cat.store_xml(&t, "off", "a.xml", b"<r><k>x</k></r>")
                .await
                .unwrap();
            t.commit().await.unwrap();
            let s = db.snapshot();
            let k = [Step {
                axis: StepAxis::Descendant,
                kind: NodeTest::Element,
                name: NameTest::local("k"),
            }];
            // The path index is always on; the value index only where asked.
            assert_eq!(cat.paths().find(&s, &k, None).await.unwrap().len(), 2);
            let hits = cat
                .values()
                .find_eq(&s, cat.paths(), &k, "x", KeyForm::Exact, None)
                .await
                .unwrap();
            let on = cat.document(&s, "on", "a.xml").await.unwrap().unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].posting.doc, on.id);
            // Deleting from the opted-out collection is fine.
            let t = db.begin().await.unwrap();
            cat.drop_collection(&t, "off").await.unwrap();
            t.commit().await.unwrap();
        })
        .unwrap();
}

#[test]
fn value_index_is_rebuilt_when_its_fold_version_is_missing() {
    let sim = Sim::new(13);
    let fs = sim.fs();
    let h = sim.handle();
    let k = [Step {
        axis: StepAxis::Descendant,
        kind: NodeTest::Element,
        name: NameTest::local("k"),
    }];
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        cat.store_xml(&t, "c", "a.xml", "<r><k>Žluť</k><k>zlut</k></r>".as_bytes())
            .await
            .unwrap();
        t.commit().await.unwrap();
        let s = db.snapshot();
        assert!(cat.values().is_current(&s).await.unwrap());
        let found = |s| {
            let cat = &cat;
            let k = &k;
            async move {
                cat.values()
                    .find_eq(&s, cat.paths(), k, "zluť", KeyForm::Folded, None)
                    .await
                    .unwrap()
                    .len()
            }
        };
        assert_eq!(found(s).await, 2);
        // Simulate an index built by an older version: no entries and no
        // recorded fold version.
        let t = db.begin().await.unwrap();
        cat.values().clear(&t).await.unwrap();
        VTree::named(&db, "idx.value.meta")
            .await
            .unwrap()
            .delete(&t, b"fold-version")
            .await
            .unwrap();
        t.commit().await.unwrap();
        assert_eq!(found(db.snapshot()).await, 0);
        db.checkpoint().await.unwrap();
    })
    .unwrap();
    sim.crash();
    h.block_on(async {
        let (db, cat) = open(&fs, false).await;
        let s = db.snapshot();
        assert!(cat.values().is_current(&s).await.unwrap());
        let hits = cat
            .values()
            .find_eq(&s, cat.paths(), &k, "ZLUT", KeyForm::Folded, None)
            .await
            .unwrap();
        assert_eq!(hits.len(), 2);
        let exact = cat
            .values()
            .find_eq(&s, cat.paths(), &k, "Žluť", KeyForm::Exact, None)
            .await
            .unwrap();
        assert_eq!(exact.len(), 1);
    })
    .unwrap();
}

/// The path index keeps a document's nodes on one path in lists
/// (decision `path-index-lists`): many nodes on one path come back whole, are removed with
/// their document, and an index of an older layout is rebuilt on open.
#[test]
fn path_lists_hold_many_nodes_and_are_rebuilt_from_an_older_layout() {
    let sim = Sim::new(14);
    let fs = sim.fs();
    let h = sim.handle();
    let e = [Step {
        axis: StepAxis::Descendant,
        kind: NodeTest::Element,
        name: NameTest::local("e"),
    }];
    let big = format!("<r>{}</r>", "<e/>".repeat(3000));
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        cat.store_xml(&t, "c", "big.xml", big.as_bytes())
            .await
            .unwrap();
        cat.store_xml(&t, "c", "small.xml", b"<r><e/></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        let s = db.snapshot();
        assert!(cat.paths().is_current(&s).await.unwrap());
        assert_eq!(cat.paths().find(&s, &e, None).await.unwrap().len(), 3001);

        // Replacing and deleting the big one removes all its lists.
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", "big.xml", b"<r><e/><e/></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        assert_eq!(
            cat.paths()
                .find(&db.snapshot(), &e, None)
                .await
                .unwrap()
                .len(),
            3
        );
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", "big.xml", big.as_bytes())
            .await
            .unwrap();
        t.commit().await.unwrap();
        // An older snapshot still sees the old lists.
        assert_eq!(cat.paths().find(&s, &e, None).await.unwrap().len(), 3001);

        // Simulate an index of an older layout: no entries and no
        // recorded layout.
        let t = db.begin().await.unwrap();
        cat.paths().clear(&t).await.unwrap();
        VTree::named(&db, "idx.path.meta")
            .await
            .unwrap()
            .delete(&t, b"layout")
            .await
            .unwrap();
        t.commit().await.unwrap();
        assert!(
            cat.paths()
                .find(&db.snapshot(), &e, None)
                .await
                .unwrap()
                .is_empty()
        );
        db.checkpoint().await.unwrap();
    })
    .unwrap();
    sim.crash();
    h.block_on(async {
        let (db, cat) = open(&fs, false).await;
        let s = db.snapshot();
        assert!(cat.paths().is_current(&s).await.unwrap());
        assert_eq!(cat.paths().find(&s, &e, None).await.unwrap().len(), 3001);
        let t = db.begin().await.unwrap();
        cat.delete_document(&t, "c", "big.xml").await.unwrap();
        t.commit().await.unwrap();
        assert_eq!(
            cat.paths()
                .find(&db.snapshot(), &e, None)
                .await
                .unwrap()
                .len(),
            1
        );
    })
    .unwrap();
}

#[test]
fn value_lists_hold_many_nodes_with_one_value() {
    let sim = Sim::new(15);
    let fs = sim.fs();
    let h = sim.handle();
    let step = |name: &str| {
        [Step {
            axis: StepAxis::Descendant,
            kind: NodeTest::Element,
            name: NameTest::local(name),
        }]
    };
    // 3000 `e` elements of one folded value, every seventh with a capital
    // and an accent, and 1000 wrappers `w`.
    let mut big = String::from("<r>");
    for i in 0..3000 {
        big.push_str(if i % 7 == 0 { "<e>Á</e>" } else { "<e>a</e>" });
    }
    big.push_str(&"<w>\n<e>b</e>\n</w>".repeat(1000));
    big.push_str("</r>");
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        cat.store_xml(&t, "c", "big.xml", big.as_bytes())
            .await
            .unwrap();
        cat.store_xml(&t, "c", "small.xml", b"<r><e>a</e><w><e/></w></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        let count = |s, name: &str, value: &str, form| {
            let cat = &cat;
            let steps = step(name);
            let value = value.to_owned();
            async move {
                let hits = cat
                    .values()
                    .find_eq(&s, cat.paths(), &steps, &value, form, None)
                    .await
                    .unwrap();
                let certain = hits.iter().filter(|h| h.certain).count();
                (hits.len(), certain)
            }
        };
        let s = db.snapshot();
        assert_eq!(
            count(s.clone(), "e", "A", KeyForm::Folded).await,
            (3001, 3001)
        );
        assert_eq!(
            count(s.clone(), "e", "a", KeyForm::Exact).await,
            (2572, 2572)
        );
        assert_eq!(count(s.clone(), "e", "Á", KeyForm::Exact).await, (429, 429));
        assert_eq!(
            count(s.clone(), "e", "b", KeyForm::Exact).await,
            (1000, 1000)
        );
        // Wrappers are candidates for any value.
        assert_eq!(
            count(s.clone(), "w", "zzz", KeyForm::Exact).await,
            (1001, 0)
        );

        // Replacing the big document removes all its lists; an older
        // snapshot still sees them.
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", "big.xml", "<r><e>Á</e></r>".as_bytes())
            .await
            .unwrap();
        t.commit().await.unwrap();
        let now = db.snapshot();
        assert_eq!(count(now.clone(), "e", "a", KeyForm::Folded).await, (2, 2));
        assert_eq!(count(now.clone(), "e", "b", KeyForm::Folded).await, (0, 0));
        assert_eq!(count(now.clone(), "w", "b", KeyForm::Folded).await, (1, 0));
        assert_eq!(count(s.clone(), "e", "Á", KeyForm::Exact).await, (429, 429));
        let t = db.begin().await.unwrap();
        cat.delete_document(&t, "c", "big.xml").await.unwrap();
        cat.delete_document(&t, "c", "small.xml").await.unwrap();
        t.commit().await.unwrap();
        let entries = VTree::named(&db, "idx.value").await.unwrap();
        assert!(
            entries
                .range(&db, &db.snapshot(), b"", None)
                .await
                .unwrap()
                .is_empty()
        );
    })
    .unwrap();
}

/// Makes the value index look built by an older version: no entries and
/// no recorded fold version.
async fn make_stale(db: &Database<SimFs>, cat: &Catalog<SimFs>) {
    let t = db.begin().await.unwrap();
    cat.values().clear(&t).await.unwrap();
    VTree::named(db, "idx.value.meta")
        .await
        .unwrap()
        .delete(&t, b"fold-version")
        .await
        .unwrap();
    t.commit().await.unwrap();
    db.checkpoint().await.unwrap();
}

/// Opens the database and its catalog after a crash; whether the value
/// index is current and how many `k` elements it finds equal to `v3`.
async fn reopen_and_count(fs: &SimFs) -> Result<(bool, usize), String> {
    let e = |e: &dyn std::fmt::Display| e.to_string();
    let db = Database::open(fs, Path::new(DIR), config())
        .await
        .map_err(|x| e(&x))?;
    let cat = Catalog::open(&db, Rc::new(TestClock::default()))
        .await
        .map_err(|x| e(&x))?;
    let s = db.snapshot();
    let current = cat.values().is_current(&s).await.map_err(|x| e(&x))?;
    let k = [Step {
        axis: StepAxis::Descendant,
        kind: NodeTest::Element,
        name: NameTest::local("k"),
    }];
    let hits = cat
        .values()
        .find_eq(&s, cat.paths(), &k, "v3", KeyForm::Exact, None)
        .await
        .map_err(|x| e(&x))?;
    drop(s);
    make_stale(&db, &cat).await;
    Ok((current, hits.len()))
}

/// A crash at any moment of the value index rebuild at open (decision
/// `bulk-import`), including its sort, checkpoint and swap, leaves an
/// index that the next open finds complete or builds again.
#[test]
fn a_crash_while_the_value_index_is_rebuilt_loses_nothing() {
    Runner::new("catalog-value-rebuild-crash")
        .faults(FaultConfig::default())
        .run(|sim| {
            let fs = sim.fs();
            let h = sim.handle();
            h.block_on(async {
                let (db, cat) = open(&fs, true).await;
                let t = db.begin().await.unwrap();
                cat.create_collection(&t, "c", CollectionSettings::default())
                    .await
                    .unwrap();
                for n in 0..40 {
                    let xml = format!("<r><k>v{}</k><k>v{}</k><e>{n}</e></r>", n % 7, n % 5);
                    cat.store_xml(&t, "c", &format!("d{n}"), xml.as_bytes())
                        .await
                        .unwrap();
                }
                t.commit().await.unwrap();
                make_stale(&db, &cat).await;
            })
            .map_err(|e| e.to_string())?;
            sim.crash();
            for round in 0..2 {
                // Each round opens the database, which rebuilds the stale
                // index, and crashes at a random moment.
                let fs2 = fs.clone();
                let task = h.spawn(async move {
                    let Ok(db) = Database::open(&fs2, Path::new(DIR), config()).await else {
                        return;
                    };
                    let _ = Catalog::open(&db, Rc::new(TestClock::default())).await;
                });
                // About half the crashes land before the open is done.
                let wait = h.random_below(10_000_000);
                h.block_on(h.sleep(std::time::Duration::from_nanos(wait)))
                    .map_err(|e| e.to_string())?;
                drop(task);
                sim.crash();
                let (current, hits) = h
                    .block_on(reopen_and_count(&fs))
                    .map_err(|e| e.to_string())?
                    .map_err(|e| format!("round {round}: {e}"))?;
                // `v3` is the first `k` of 6 documents and the second of 8.
                if !current || hits != 14 {
                    return Err(format!("round {round}: current {current}, {hits} hits"));
                }
                sim.crash();
            }
            Ok(())
        });
}
