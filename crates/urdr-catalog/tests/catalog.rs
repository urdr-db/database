//! P1-13 slice 1 tests: collections and documents are transactional; an
//! abort or a crash leaves no half-made object.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::Path;
use std::rc::Rc;

use urdr_bufmgr::BufferConfig;
use urdr_catalog::{Catalog, CatalogError, CollectionSettings, DocumentKind};
use urdr_fulltext::FullTextDef;
use urdr_index::{KeyForm, NameTest, NodeTest, Step, StepAxis};
use urdr_sim::{FaultConfig, Runner, Sim, SimFs};
use urdr_txn::{Database, DbConfig, Snapshot, TxnError, VTree, WallClock};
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

/// `PathIndex::count_each` counts in the entries what `find` lists:
/// for every document or one, over more entries than it reads at a time,
/// as an older snapshot and a transaction's own see them, and it stops
/// when told to.
#[test]
fn path_counts_agree_with_the_nodes_found() {
    use std::collections::BTreeMap;
    let sim = Sim::new(16);
    let fs = sim.fs();
    let h = sim.handle();
    let step = |axis, kind, name: Option<&str>| Step {
        axis,
        kind,
        name: name.map_or_else(NameTest::default, NameTest::local),
    };
    let (child, below) = (StepAxis::Child, StepAxis::Descendant);
    let (element, attribute) = (NodeTest::Element, NodeTest::Attribute);
    let paths: Vec<Vec<Step>> = vec![
        vec![step(below, element, Some("e"))],
        vec![
            step(child, element, Some("r")),
            step(child, element, Some("e")),
        ],
        vec![
            step(below, element, Some("f")),
            step(child, element, Some("e")),
        ],
        vec![step(below, attribute, Some("n"))],
        vec![step(below, element, None)],
        vec![step(below, attribute, None)],
        vec![step(below, element, Some("nothing"))],
        vec![step(child, element, Some("e"))],
    ];
    // Many nodes on one path in one document (several lists), nodes on
    // several paths that one step finds, and more documents with a node
    // on one path than `count_each` reads entries at a time.
    let big = format!(
        "<r>{}<f><e n='1'/><e/><f><e n='2'/></f></f></r>",
        "<e/>".repeat(3000)
    );
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        cat.store_xml(&t, "c", "big.xml", big.as_bytes())
            .await
            .unwrap();
        for i in 0..1300 {
            let xml = if i % 7 == 0 {
                "<r><g a='1' n='3'/></r>"
            } else {
                "<r><e/><g a='1'/></r>"
            };
            cat.store_xml(&t, "c", &format!("s{i:04}.xml"), xml.as_bytes())
                .await
                .unwrap();
        }
        t.commit().await.unwrap();

        // What `find` lists, by document.
        let found = async |s: &Snapshot, steps: &[Step], doc: Option<u64>| {
            let mut by_doc: BTreeMap<u64, usize> = BTreeMap::new();
            for p in cat.paths().find(s, steps, doc).await.unwrap() {
                *by_doc.entry(p.doc).or_default() += 1;
            }
            by_doc
        };
        let counted = async |s: &Snapshot, steps: &[Step], doc: Option<u64>| {
            let mut by_doc: BTreeMap<u64, usize> = BTreeMap::new();
            cat.paths()
                .count_each(s, steps, doc, |d, n| {
                    assert!(n > 0);
                    *by_doc.entry(d).or_default() += n;
                    true
                })
                .await
                .unwrap();
            by_doc
        };
        let id =
            async |s: &Snapshot, name: &str| cat.document(s, "c", name).await.unwrap().unwrap().id;

        let s = db.snapshot();
        let big_id = id(&s, "big.xml").await;
        let small_id = id(&s, "s0001.xml").await;
        let other_id = id(&s, "s0007.xml").await;
        for steps in &paths {
            let all = found(&s, steps, None).await;
            assert_eq!(counted(&s, steps, None).await, all, "{steps:?}");
            for doc in [big_id, small_id, other_id, u64::MAX] {
                assert_eq!(
                    counted(&s, steps, Some(doc)).await,
                    found(&s, steps, Some(doc)).await,
                    "{steps:?} in document {doc}"
                );
            }
        }
        let e = &paths[0];
        let all = counted(&s, e, None).await;
        assert_eq!(all.get(&big_id), Some(&3003));
        // 1300 small documents, less every seventh: more entries on the
        // one path than are read at a time.
        assert_eq!(all.len(), 1 + 1300 - 186);
        assert_eq!(all.values().sum::<usize>(), 3003 + 1300 - 186);

        // It stops when told to: at the first entry, or part of the way,
        // in a later batch too.
        for stop_after in [1, 5, 1030] {
            let mut calls = 0;
            cat.paths()
                .count_each(&s, e, None, |_, _| {
                    calls += 1;
                    calls < stop_after
                })
                .await
                .unwrap();
            assert_eq!(calls, stop_after);
        }

        // A transaction counts its own changes; a snapshot from before
        // them counts what it saw, also after they commit.
        let t = db.begin().await.unwrap();
        cat.delete_document(&t, "c", "big.xml").await.unwrap();
        cat.store_xml(&t, "c", "s0001.xml", b"<r><e/><e/><e n='4'/></r>")
            .await
            .unwrap();
        cat.store_xml(&t, "c", "new.xml", b"<r><f><e/></f></r>")
            .await
            .unwrap();
        for steps in &paths {
            let mine = found(t.snapshot(), steps, None).await;
            assert_eq!(counted(t.snapshot(), steps, None).await, mine, "{steps:?}");
            assert_eq!(counted(&s, steps, None).await, found(&s, steps, None).await);
        }
        assert_eq!(
            counted(t.snapshot(), e, None).await.values().sum::<usize>(),
            1300 - 186 + 2 + 1
        );
        assert_eq!(counted(&db.snapshot(), e, None).await, all);
        t.commit().await.unwrap();
        assert_eq!(counted(&s, e, None).await, all);
        for steps in &paths {
            let now = db.snapshot();
            assert_eq!(
                counted(&now, steps, None).await,
                found(&now, steps, None).await,
                "{steps:?}"
            );
        }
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

/// A document of the crash tests: `v3` is the first `k` of 6 of the 40
/// and the second of 8.
fn crash_doc(n: usize) -> String {
    format!("<r><k>v{}</k><k>v{}</k><e>{n}</e></r>", n % 7, n % 5)
}

/// Leaves the value index of collection `c` to be built at the next open.
/// With `defer`, as a bulk import cut short does: deferred, with some
/// documents replaced (new IDs, same content) and none of their entries
/// written. Otherwise as built by an older version: no entries and no
/// recorded fold version.
async fn make_stale(db: &Database<SimFs>, cat: &Catalog<SimFs>, defer: bool) {
    if defer {
        assert!(cat.defer_value_index("c").await.unwrap());
        for n in [3, 8, 10, 20, 38] {
            let t = db.begin().await.unwrap();
            cat.store_xml(&t, "c", &format!("d{n}"), crash_doc(n).as_bytes())
                .await
                .unwrap();
            t.commit().await.unwrap();
        }
    } else {
        let t = db.begin().await.unwrap();
        cat.values().clear(&t).await.unwrap();
        VTree::named(db, "idx.value.meta")
            .await
            .unwrap()
            .delete(&t, b"fold-version")
            .await
            .unwrap();
        t.commit().await.unwrap();
    }
    db.checkpoint().await.unwrap();
}

/// Opens the database and its catalog after a crash; whether the value
/// index is current and used for `c`, and how many `k` elements it finds
/// equal to `v3`. Then makes the index stale again.
async fn reopen_and_count(fs: &SimFs, defer: bool) -> Result<(bool, usize), String> {
    let e = |e: &dyn std::fmt::Display| e.to_string();
    let db = Database::open(fs, Path::new(DIR), config())
        .await
        .map_err(|x| e(&x))?;
    let cat = Catalog::open(&db, Rc::new(TestClock::default()))
        .await
        .map_err(|x| e(&x))?;
    let s = db.snapshot();
    let current = cat.values().is_current(&s).await.map_err(|x| e(&x))?
        && cat
            .collection(&s, "c")
            .await
            .map_err(|x| e(&x))?
            .is_some_and(|c| c.has_value_index());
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
    make_stale(&db, &cat, defer).await;
    Ok((current, hits.len()))
}

/// A crash at any moment of a value index build at open (decision
/// `bulk-import`), including its sort, checkpoint and swap, leaves an
/// index that the next open finds complete or builds again: the index of
/// an older version (`defer` false) or one a bulk import deferred.
fn crash_while_building_values(name: &str, defer: bool) {
    Runner::new(name).faults(FaultConfig::default()).run(|sim| {
        let fs = sim.fs();
        let h = sim.handle();
        h.block_on(async {
            let (db, cat) = open(&fs, true).await;
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            for n in 0..40 {
                cat.store_xml(&t, "c", &format!("d{n}"), crash_doc(n).as_bytes())
                    .await
                    .unwrap();
            }
            t.commit().await.unwrap();
            make_stale(&db, &cat, defer).await;
        })
        .map_err(|e| e.to_string())?;
        sim.crash();
        for round in 0..2 {
            // Each round opens the database, which builds the stale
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
                .block_on(reopen_and_count(&fs, defer))
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("round {round}: {e}"))?;
            if !current || hits != 14 {
                return Err(format!("round {round}: current {current}, {hits} hits"));
            }
            sim.crash();
        }
        Ok(())
    });
}

#[test]
fn a_crash_while_the_value_index_is_rebuilt_loses_nothing() {
    crash_while_building_values("catalog-value-rebuild-crash", false);
}

#[test]
fn a_bulk_import_cut_short_gets_its_value_index_at_open() {
    crash_while_building_values("catalog-value-deferred-crash", true);
}

/// The value entries of documents equal to `value` on path `//k`, by
/// document.
async fn docs_with(cat: &Catalog<SimFs>, s: &Snapshot, value: &str) -> BTreeSet<u64> {
    let k = [Step {
        axis: StepAxis::Descendant,
        kind: NodeTest::Element,
        name: NameTest::local("k"),
    }];
    cat.values()
        .find_eq(s, cat.paths(), &k, value, KeyForm::Exact, None)
        .await
        .unwrap()
        .into_iter()
        .map(|h| h.posting.doc)
        .collect()
}

/// The IDs of documents `names` of `collection`.
async fn ids(
    cat: &Catalog<SimFs>,
    s: &Snapshot,
    collection: &str,
    names: &[&str],
) -> BTreeSet<u64> {
    let mut out = BTreeSet::new();
    for n in names {
        out.insert(cat.document(s, collection, n).await.unwrap().unwrap().id);
    }
    out
}

/// A collection's value index can be turned off and on again after it is
/// created: either way the index is unused until the next build, which
/// drops the old entries or adds the documents' entries.
#[test]
fn the_value_index_setting_can_change_after_creation() {
    let sim = Sim::new(15);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        for c in ["a", "b"] {
            cat.create_collection(&t, c, CollectionSettings::default())
                .await
                .unwrap();
            for d in ["d1", "d2"] {
                cat.store_xml(&t, c, d, b"<r><k>x</k></r>").await.unwrap();
            }
        }
        t.commit().await.unwrap();
        let s = db.snapshot();
        let a = ids(&cat, &s, "a", &["d1", "d2"]).await;
        let b = ids(&cat, &s, "b", &["d1", "d2"]).await;
        drop(s);

        // Off: unused at once, its entries gone after the build.
        let t = db.begin().await.unwrap();
        assert!(cat.set_value_index(&t, "b", false).await.unwrap());
        assert!(!cat.set_value_index(&t, "b", false).await.unwrap());
        assert!(matches!(
            cat.set_value_index(&t, "none", false).await,
            Err(CatalogError::NotFound(_))
        ));
        t.commit().await.unwrap();
        let s = db.snapshot();
        let info = cat.collection(&s, "b").await.unwrap().unwrap();
        assert!(!info.settings.path_index && !info.has_value_index());
        drop(s);
        cat.build_value_indexes().await.unwrap();
        let s = db.snapshot();
        assert_eq!(docs_with(&cat, &s, "x").await, a);
        drop(s);

        // Stored while off: no entries.
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "b", "d3", b"<r><k>x</k></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        let s = db.snapshot();
        assert_eq!(docs_with(&cat, &s, "x").await, a);
        let b3 = ids(&cat, &s, "b", &["d3"]).await;
        drop(s);

        // On: unused until the build, then it has every document.
        let t = db.begin().await.unwrap();
        assert!(cat.set_value_index(&t, "b", true).await.unwrap());
        t.commit().await.unwrap();
        let s = db.snapshot();
        let info = cat.collection(&s, "b").await.unwrap().unwrap();
        assert!(info.settings.path_index && info.values_deferred && !info.has_value_index());
        drop(s);
        cat.build_value_indexes().await.unwrap();
        let s = db.snapshot();
        assert!(
            cat.collection(&s, "b")
                .await
                .unwrap()
                .unwrap()
                .has_value_index()
        );
        let all: BTreeSet<u64> = a.iter().chain(&b).chain(&b3).copied().collect();
        assert_eq!(docs_with(&cat, &s, "x").await, all);
    })
    .unwrap();
}

/// A bulk import defers a collection's value index (decision
/// `bulk-import`): documents stored, replaced and deleted meanwhile write
/// no value entries, the collection reports it, and the build at the end
/// gives the index a transaction would have, keeping the other
/// collections' entries.
#[test]
fn a_deferred_value_index_is_skipped_until_it_is_built() {
    let sim = Sim::new(14);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        for (c, path_index) in [("a", true), ("b", true), ("off", false)] {
            let settings = CollectionSettings {
                path_index,
                ..CollectionSettings::default()
            };
            cat.create_collection(&t, c, settings).await.unwrap();
            for d in ["d1", "d2", "d3"] {
                cat.store_xml(&t, c, d, b"<r><k>x</k></r>").await.unwrap();
            }
        }
        t.commit().await.unwrap();

        assert!(cat.defer_value_index("b").await.unwrap());
        assert!(!cat.defer_value_index("off").await.unwrap());
        assert!(matches!(
            cat.defer_value_index("none").await,
            Err(CatalogError::NotFound(_))
        ));
        let s = db.snapshot();
        let b = cat.collection(&s, "b").await.unwrap().unwrap();
        assert!(b.values_deferred && !b.has_value_index());
        let listed: Vec<bool> = cat
            .collections(&s)
            .await
            .unwrap()
            .iter()
            .map(|c| c.has_value_index())
            .collect();
        assert_eq!(listed, [true, false, false]);
        let old_b = ids(&cat, &s, "b", &["d1", "d2", "d3"]).await;
        drop(s);

        // Stored, replaced, deleted and aborted while deferred.
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "b", "d4", b"<r><k>x</k><k>y</k></r>")
            .await
            .unwrap();
        cat.store_xml(&t, "b", "d1", b"<r><k>y</k></r>")
            .await
            .unwrap();
        cat.delete_document(&t, "b", "d2").await.unwrap();
        t.commit().await.unwrap();
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "b", "d5", b"<r><k>x</k></r>")
            .await
            .unwrap();
        t.abort().await.unwrap();
        // The index has no entries of the new documents and still those of
        // the old ones.
        let s = db.snapshot();
        let a = ids(&cat, &s, "a", &["d1", "d2", "d3"]).await;
        let x = docs_with(&cat, &s, "x").await;
        assert_eq!(x, a.union(&old_b).copied().collect());
        assert!(docs_with(&cat, &s, "y").await.is_empty());
        drop(s);

        // The build waits for running transactions.
        let t = db.begin().await.unwrap();
        assert!(matches!(
            cat.build_value_indexes().await,
            Err(CatalogError::Txn(TxnError::Busy(_)))
        ));
        t.abort().await.unwrap();
        cat.build_value_indexes().await.unwrap();

        let s = db.snapshot();
        assert!(
            cat.collection(&s, "b")
                .await
                .unwrap()
                .unwrap()
                .has_value_index()
        );
        let b_x = ids(&cat, &s, "b", &["d3", "d4"]).await;
        assert_eq!(
            docs_with(&cat, &s, "x").await,
            a.union(&b_x).copied().collect()
        );
        let b_y = ids(&cat, &s, "b", &["d1", "d4"]).await;
        assert_eq!(docs_with(&cat, &s, "y").await, b_y);
        drop(s);
        // Nothing left to build; changes are indexed in their transaction
        // again.
        cat.build_value_indexes().await.unwrap();
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "b", "d6", b"<r><k>y</k></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        let s = db.snapshot();
        let b_y = ids(&cat, &s, "b", &["d1", "d4", "d6"]).await;
        assert_eq!(docs_with(&cat, &s, "y").await, b_y);
    })
    .unwrap();
}

/// Every index entry fits in a B+tree entry, also for long values that
/// start the same and come back in one document, and for nodes deep in
/// it. Storing `Aenigma--Floribus_et_lignis.xml` failed with "record of
/// 1048 bytes exceeds the limit of 987" (`urdr:STOR0001`): a value index
/// list only watched its own length, so a few long values with capitals,
/// each kept in full, passed the limit together with the key.
#[test]
fn long_repeated_values_and_deep_nodes_fit_in_index_entries() {
    let sim = Sim::new(16);
    let fs = sim.fs();
    let h = sim.handle();
    let long = "Floribus et lignis ".repeat(15);
    let mut xml = String::from("<r>");
    // Values the keys cut to the same first bytes: one shared list.
    for i in 0..20 {
        xml.push_str(&format!("<e>{long}{i}</e>"));
    }
    // A long label: 300 levels deep, then siblings with one long value.
    xml.push_str(&"<d>".repeat(300));
    for _ in 0..300 {
        xml.push_str(&format!("<x n='{long}'>{long}</x>"));
    }
    xml.push_str(&"</d>".repeat(300));
    xml.push_str("</r>");
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        cat.store_xml(&t, "c", "aenigma.xml", xml.as_bytes())
            .await
            .unwrap();
        t.commit().await.unwrap();
        let find = |s: Snapshot, name: &'static str, value: String| {
            let cat = &cat;
            async move {
                let steps = [Step {
                    axis: StepAxis::Descendant,
                    kind: NodeTest::Element,
                    name: NameTest::local(name),
                }];
                let all = cat.paths().find(&s, &steps, None).await.unwrap().len();
                let hits = cat
                    .values()
                    .find_eq(&s, cat.paths(), &steps, &value, KeyForm::Exact, None)
                    .await
                    .unwrap();
                (all, hits.len())
            }
        };
        let s = db.snapshot();
        assert_eq!(find(s.clone(), "e", format!("{long}7")).await, (20, 20));
        assert_eq!(find(s.clone(), "x", long.clone()).await, (300, 300));
        // Removing the document finds and deletes every entry it made.
        let t = db.begin().await.unwrap();
        cat.delete_document(&t, "c", "aenigma.xml").await.unwrap();
        t.commit().await.unwrap();
        let s = db.snapshot();
        assert_eq!(find(s.clone(), "x", long.clone()).await, (0, 0));
        for tree in ["idx.path", "idx.value"] {
            let entries = VTree::named(&db, tree).await.unwrap();
            assert!(
                entries.range(&db, &s, b"", None).await.unwrap().is_empty(),
                "{tree}"
            );
        }
    })
    .unwrap();
}

/// An update (U-04) stores a new version: the document keeps its ID and
/// kept nodes their labels, its version changes, and the path and value indexes hold the new
/// content and nothing of the old. A stale version is refused.
#[test]
fn new_versions_replace_content_and_index_entries() {
    let sim = Sim::new(21);
    let fs = sim.fs();
    let h = sim.handle();
    let step = |name: &str| {
        [Step {
            axis: StepAxis::Descendant,
            kind: NodeTest::Element,
            name: NameTest::local(name),
        }]
    };
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        let first = cat
            .store_xml(&t, "c", "d", b"<r><e>a</e><f>b</f></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        let old = cat
            .read_xml(&db.snapshot(), "c", "d")
            .await
            .unwrap()
            .unwrap();
        let labels: Vec<_> = old
            .records()
            .iter()
            .filter_map(|r| r.label.clone())
            .collect();
        // /, r, e, its text, f, its text.
        let (r, e, a) = (labels[1].clone(), labels[2].clone(), labels[3].clone());
        let events = parse_to_events(b"<r><e>a</e><g>z</g></r>", ParseOptions::default()).unwrap();
        let kept = [Some(r.clone()), Some(e.clone()), Some(a), None, None];
        let t = db.begin().await.unwrap();
        let info = cat
            .update_xml(&t, "c", "d", &old, &events, &kept)
            .await
            .unwrap();
        t.commit().await.unwrap();
        assert_eq!((first.id, first.version), (old.doc_id(), old.version()));
        assert_eq!(info.id, first.id);
        assert!(info.version > first.version);
        assert_eq!(info.created, first.created);
        let s = db.snapshot();
        let entry = cat.document(&s, "c", "d").await.unwrap().unwrap();
        assert_eq!(entry, info);
        let new = cat.read_xml(&s, "c", "d").await.unwrap().unwrap();
        assert_eq!(new.events(), events);
        assert_eq!((new.doc_id(), new.version()), (info.id, info.version));
        let paths = |name: &str| {
            let (cat, s) = (&cat, &s);
            let steps = step(name);
            async move {
                cat.paths()
                    .find(s, &steps, None)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|p| (p.doc, p.label))
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(paths("r").await, [(info.id, r)]);
        assert_eq!(paths("e").await, [(info.id, e)]);
        assert!(paths("f").await.is_empty());
        let g = paths("g").await;
        assert_eq!(g.len(), 1);
        assert_eq!(
            new.find(&g[0].1).map(|k| new.string_value(k)).as_deref(),
            Some("z")
        );
        let value = |name: &str, v: &str| {
            let (cat, s) = (&cat, &s);
            let (steps, v) = (step(name), v.to_owned());
            async move {
                cat.values()
                    .find_eq(s, cat.paths(), &steps, &v, KeyForm::Exact, None)
                    .await
                    .unwrap()
                    .len()
            }
        };
        assert_eq!(value("g", "z").await, 1);
        assert_eq!(value("f", "b").await, 0);
        assert_eq!(value("e", "a").await, 1);
        // The old version is gone, so an update of it is refused.
        let t = db.begin().await.unwrap();
        assert!(matches!(
            cat.update_xml(&t, "c", "d", &old, &events, &kept).await,
            Err(CatalogError::Changed(_))
        ));
        t.abort().await.unwrap();
    })
    .unwrap();
}

/// Version 1 of the big document of the update crash test, and version
/// 2: a `k` element added after every one of the `n` that `added` picks.
fn update_crash_versions(n: usize, added: fn(usize) -> bool) -> (String, String) {
    let (mut v1, mut v2) = (String::from("<r>"), String::from("<r>"));
    for i in 0..n {
        let k = format!("<k>v{i}</k>");
        v1.push_str(&k);
        v2.push_str(&k);
        if added(i) {
            v2.push_str("<k>new</k>");
        }
    }
    v1.push_str("</r>");
    v2.push_str("</r>");
    (v1, v2)
}

/// The labels version 2 keeps: every node of version 1, with the new
/// elements and their text in between.
fn update_crash_kept(
    old: &urdr_nodestore::StoredDocument,
    n: usize,
    added: fn(usize) -> bool,
) -> Vec<Option<urdr_nodestore::OrdPath>> {
    let mut labels = old.records().iter().filter_map(|r| r.label.clone()).skip(1);
    let mut kept = vec![labels.next()];
    for i in 0..n {
        // k, its text.
        kept.extend(labels.by_ref().take(2).map(Some));
        if added(i) {
            kept.extend([None, None]);
        }
    }
    kept
}

/// How many `k` elements equal to `value` the value index finds.
async fn k_hits(cat: &Catalog<SimFs>, s: &Snapshot, value: &str) -> usize {
    let k = [Step {
        axis: StepAxis::Descendant,
        kind: NodeTest::Element,
        name: NameTest::local("k"),
    }];
    cat.values()
        .find_eq(s, cat.paths(), &k, value, KeyForm::Exact, None)
        .await
        .unwrap()
        .len()
}

/// The names of the documents in a collection, sorted.
async fn names(cat: &Catalog<SimFs>, s: &Snapshot, collection: &str) -> Vec<String> {
    let mut out: Vec<String> = cat
        .documents(s, collection)
        .await
        .unwrap()
        .into_iter()
        .map(|d| d.name)
        .collect();
    out.sort();
    out
}

/// What an update query saves (U-04), cut off by a crash at a random
/// moment: a new version of one document, a move to another collection,
/// a deletion and a new document, in one transaction. After the crash
/// either all of it is there, documents and index entries alike, or none
/// of it; and all of it once the commit returned.
#[test]
fn an_update_cut_off_by_a_crash_is_all_or_nothing() {
    update_cut_off_by_a_crash("catalog-update-crash", 400, |i| i % 10 == 0);
}

/// The same with a document of many parts, of which the update writes a
/// few (decision `partial-writes`).
#[test]
fn an_update_of_parts_cut_off_by_a_crash_is_all_or_nothing() {
    update_cut_off_by_a_crash("catalog-update-parts-crash", 4000, |i| i % 2500 == 100);
}

fn update_cut_off_by_a_crash(name: &str, n: usize, added: fn(usize) -> bool) {
    let (v1, v2) = update_crash_versions(n, added);
    let new = (0..n).filter(|i| added(*i)).count();
    let e2 = parse_to_events(v2.as_bytes(), ParseOptions::default()).unwrap();
    Runner::new(name).faults(FaultConfig::default()).run(|sim| {
        let fs = sim.fs();
        let h = sim.handle();
        h.block_on(async {
            let (db, cat) = open(&fs, true).await;
            let t = db.begin().await.unwrap();
            for c in ["c", "o"] {
                cat.create_collection(&t, c, CollectionSettings::default())
                    .await
                    .unwrap();
                // The words of 4,000 units would take most of the time.
                if n < 1000 {
                    let def = FullTextDef::elements("k");
                    cat.create_fulltext_index(&t, c, "words", def)
                        .await
                        .unwrap();
                }
            }
            cat.store_xml(&t, "c", "big", v1.as_bytes()).await.unwrap();
            for n in ["moved", "deleted", "kept"] {
                let xml = format!("<r><k>{n}</k></r>");
                cat.store_xml(&t, "c", n, xml.as_bytes()).await.unwrap();
            }
            t.commit().await.unwrap();
        })
        .map_err(|e| e.to_string())?;
        sim.crash();
        let committed = Rc::new(Cell::new(false));
        let (fs2, e2c, done) = (fs.clone(), e2.clone(), Rc::clone(&committed));
        let task = h.spawn(async move {
            let (db, cat) = open(&fs2, false).await;
            let old = cat
                .read_xml(&db.snapshot(), "c", "big")
                .await
                .unwrap()
                .unwrap();
            let kept = update_crash_kept(&old, n, added);
            let t = db.begin().await.unwrap();
            cat.update_xml(&t, "c", "big", &old, &e2c, &kept)
                .await
                .unwrap();
            cat.move_document(&t, ("c", "moved"), ("o", "moved"))
                .await
                .unwrap();
            assert!(cat.delete_document(&t, "c", "deleted").await.unwrap());
            cat.store_xml(&t, "c", "put", b"<r><k>new</k></r>")
                .await
                .unwrap();
            t.commit().await.unwrap();
            done.set(true);
        });
        // About half the crashes land before the commit.
        let wait = h.random_below(15_000_000);
        h.block_on(h.sleep(std::time::Duration::from_nanos(wait)))
            .map_err(|e| e.to_string())?;
        drop(task);
        let committed = committed.get();
        sim.crash();
        h.block_on(async {
            let (db, cat) = open(&fs, false).await;
            let s = db.snapshot();
            let state = (
                names(&cat, &s, "c").await,
                names(&cat, &s, "o").await,
                cat.read_xml(&s, "c", "big")
                    .await
                    .unwrap()
                    .unwrap()
                    .events(),
                k_hits(&cat, &s, "new").await,
                k_hits(&cat, &s, "moved").await,
                k_hits(&cat, &s, "deleted").await,
            );
            let before = (
                vec![
                    "big".into(),
                    "deleted".into(),
                    "kept".into(),
                    "moved".into(),
                ],
                vec![],
                parse_to_events(v1.as_bytes(), ParseOptions::default()).unwrap(),
                0,
                1,
                1,
            );
            let after = (
                vec!["big".into(), "kept".into(), "put".into()],
                vec!["moved".into()],
                e2.clone(),
                new + 1,
                1,
                0,
            );
            let report = cat.check_indexes().await.unwrap();
            if !report.problems.is_empty() {
                return Err(format!("after the crash: {:?}", report.problems));
            }
            if state == after || (state == before && !committed) {
                Ok(())
            } else {
                Err(format!(
                    "after the crash (committed: {committed}): documents {:?} and {:?}, \
                         hits {:?}",
                    state.0,
                    state.1,
                    (state.3, state.4, state.5)
                ))
            }
        })
        .map_err(|e| e.to_string())?
    });
}

/// Two transactions open side by side, taking their steps in turns with
/// pauses between them, as clients' requests do (U-05), cut off by a
/// crash at a random moment. Each is wholly there or wholly gone after
/// the crash, and there if its commit returned.
#[test]
fn interleaved_open_transactions_survive_a_crash_whole_or_not_at_all() {
    Runner::new("catalog-open-txns-crash")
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
                cat.store_xml(&t, "c", "base", b"<r>base</r>")
                    .await
                    .unwrap();
                t.commit().await.unwrap();
            })
            .map_err(|e| e.to_string())?;
            sim.crash();
            let committed = Rc::new([Cell::new(false), Cell::new(false)]);
            let (fs2, h2, done) = (fs.clone(), h.clone(), Rc::clone(&committed));
            let task = h.spawn(async move {
                let pause = || h2.sleep(std::time::Duration::from_micros(500));
                let (db, cat) = open(&fs2, false).await;
                let a = db.begin().await.unwrap();
                let b = db.begin().await.unwrap();
                cat.store_xml(&a, "c", "a1", b"<r>a1</r>").await.unwrap();
                pause().await;
                cat.store_xml(&b, "c", "b1", b"<r>b1</r>").await.unwrap();
                pause().await;
                cat.store_xml(&a, "c", "a2", b"<r>a2</r>").await.unwrap();
                pause().await;
                a.commit().await.unwrap();
                done[0].set(true);
                pause().await;
                cat.store_xml(&b, "c", "b2", b"<r>b2</r>").await.unwrap();
                pause().await;
                assert!(cat.delete_document(&b, "c", "base").await.unwrap());
                pause().await;
                b.commit().await.unwrap();
                done[1].set(true);
            });
            let wait = h.random_below(12_000_000);
            h.block_on(h.sleep(std::time::Duration::from_nanos(wait)))
                .map_err(|e| e.to_string())?;
            drop(task);
            let (a_done, b_done) = (committed[0].get(), committed[1].get());
            sim.crash();
            h.block_on(async {
                let (db, cat) = open(&fs, false).await;
                let have = names(&cat, &db.snapshot(), "c").await;
                let has = |n: &str| have.iter().any(|h| h == n);
                let a = match (has("a1"), has("a2")) {
                    (true, true) => true,
                    (false, false) => false,
                    _ => return Err(format!("half of a: {have:?}")),
                };
                let b = match (has("b1"), has("b2"), has("base")) {
                    (true, true, false) => true,
                    (false, false, true) => false,
                    _ => return Err(format!("half of b: {have:?}")),
                };
                if (a_done && !a) || (b_done && !b) || (b && !a) {
                    return Err(format!(
                        "committed a {a_done}, b {b_done}; after the crash {have:?}"
                    ));
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?
        });
}

/// Path matches are kept per expression; a path that appears later, in a
/// new document or one that was aborted, is matched as soon as it exists.
#[test]
fn path_matches_follow_new_paths() {
    let sim = Sim::new(13);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (db, cat) = open(&fs, true).await;
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            cat.store_xml(&t, "c", "a.xml", b"<r><a/></r>")
                .await
                .unwrap();
            t.commit().await.unwrap();
            let b = [Step {
                axis: StepAxis::Descendant,
                kind: NodeTest::Element,
                name: NameTest::local("b"),
            }];
            let any = [Step {
                axis: StepAxis::Descendant,
                kind: NodeTest::Element,
                name: NameTest::default(),
            }];
            assert!(cat.paths().match_paths(&b).is_empty());
            let before = cat.paths().match_paths(&any);
            assert_eq!(before.len(), 2);
            // Asked again, the same answer.
            assert_eq!(cat.paths().match_paths(&any), before);

            let t = db.begin().await.unwrap();
            cat.store_xml(&t, "c", "b.xml", b"<r><b/><a/></r>")
                .await
                .unwrap();
            t.commit().await.unwrap();
            assert_eq!(cat.paths().match_paths(&b).len(), 1);
            assert_eq!(cat.paths().match_paths(&any).len(), 3);
            let s = db.snapshot();
            let found = cat.paths().find(&s, &b, None).await.unwrap();
            assert_eq!(found.len(), 1);
        })
        .unwrap();
}
