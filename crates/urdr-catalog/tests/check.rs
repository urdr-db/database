//! The check of a database's indexes (decision `index-check`): it finds
//! nothing in a database however it was filled and changed, also while
//! others write, and it finds each kind of damage done by hand.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use urdr_bufmgr::BufferConfig;
use urdr_catalog::{Catalog, CheckedIndex, CollectionSettings, IndexReport};
use urdr_fulltext::FullTextDef;
use urdr_index::{KeyField, KeyType, NameTest, NodeTest, RangeIndexDef, Step, StepAxis};
use urdr_nodestore::OrdPath;
use urdr_sim::{Sim, SimFs, SimHandle};
use urdr_txn::{Database, DbConfig, VTree, WallClock};
use urdr_wal::WalConfig;
use urdr_xml_parse::Event;

const DIR: &str = "/db";
const ID: [u8; 16] = *b"catalog-check!!!";

/// A clock that ticks one second per reading.
#[derive(Default)]
struct TestClock(Cell<i64>);

impl WallClock for TestClock {
    fn now_micros(&self) -> i64 {
        self.0.set(self.0.get() + 1_000_000);
        self.0.get()
    }
}

async fn open(fs: &SimFs) -> (Database<SimFs>, Catalog<SimFs>) {
    let config = DbConfig {
        buffer: BufferConfig {
            capacity: 2048,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 4 * 1024 * 1024,
        },
    };
    let db = Database::create(fs, Path::new(DIR), ID, config)
        .await
        .unwrap();
    let cat = Catalog::open_with_threads(&db, Rc::new(TestClock::default()), 2)
        .await
        .unwrap();
    (db, cat)
}

fn run<T>(seed: u64, f: impl AsyncFnOnce(&Database<SimFs>, &Catalog<SimFs>, &SimHandle) -> T) -> T {
    let sim = Sim::new(seed);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs).await;
        f(&db, &cat, &h).await
    })
    .unwrap()
}

fn range_on(name: &str) -> RangeIndexDef {
    RangeIndexDef {
        target: vec![Step {
            axis: StepAxis::Descendant,
            kind: NodeTest::Element,
            name: NameTest::local(name),
        }],
        fields: vec![KeyField {
            expr: ".".into(),
            ty: KeyType::String { collation: None },
        }],
    }
}

/// A document with everything the indexes tell apart: accents and case,
/// wrappers, long values, mixed content, attributes, words that come more
/// than once and a unit with many.
fn doc(h: &SimHandle, size: u64) -> String {
    let words = [
        "pes",
        "Věc",
        "kočka",
        "PES",
        "dům",
        "a",
        "\u{0}",
        "Ångström",
    ];
    let mut s = String::from("<r xmlns:p='urn:p'>\n");
    for i in 0..h.random_below(size) + 1 {
        s.push_str(&format!("<e n='{}' p:m='É{i}'>", h.random_below(5)));
        for _ in 0..h.random_below(if i == 0 { 200 } else { 6 }) {
            let w = words[h.random_below(words.len() as u64) as usize];
            s.push_str(if w == "\u{0}" { "&#9;" } else { w });
            s.push(' ');
        }
        s.push_str(&format!("<k>v{}</k>", h.random_below(4)));
        if h.random_below(9) == 0 {
            s.push_str(&format!("<k>{}</k>", "Dlouhá ".repeat(60)));
        }
        s.push_str("<w><k/> <i>x</i></w></e>\n");
    }
    s.push_str("</r>");
    s
}

async fn collection(db: &Database<SimFs>, cat: &Catalog<SimFs>, name: &str) {
    let t = db.begin().await.unwrap();
    cat.create_collection(&t, name, CollectionSettings::default())
        .await
        .unwrap();
    cat.create_fulltext_index(&t, name, "words", FullTextDef::elements("e"))
        .await
        .unwrap();
    cat.create_index(&t, name, "keys", range_on("k"))
        .await
        .unwrap();
    t.commit().await.unwrap();
}

async fn put(db: &Database<SimFs>, cat: &Catalog<SimFs>, coll: &str, name: &str, xml: &str) {
    let t = db.begin().await.unwrap();
    cat.store_xml(&t, coll, name, xml.as_bytes()).await.unwrap();
    t.commit().await.unwrap();
}

fn assert_sound(r: &IndexReport, what: &str) {
    assert!(r.problems.is_empty(), "{what}: {:#?}", r.problems);
}

/// Changes some attribute values and texts of a document in place, as an
/// updating query does.
async fn edit(db: &Database<SimFs>, cat: &Catalog<SimFs>, h: &SimHandle, coll: &str, name: &str) {
    let s = db.snapshot();
    let Some(old) = cat.read_xml(&s, coll, name).await.unwrap() else {
        return;
    };
    drop(s);
    let kept: Vec<Option<OrdPath>> = old
        .records()
        .iter()
        .filter_map(|r| r.label.clone())
        // The document node keeps its own.
        .skip(1)
        .map(Some)
        .collect();
    let mut events = old.events();
    for e in &mut events {
        if h.random_below(10) != 0 {
            continue;
        }
        match e {
            Event::StartElement(e) => {
                for a in &mut e.attributes {
                    a.value = format!("Nový{}", h.random_below(3));
                    a.raw = None;
                }
            }
            Event::Text(t) if !t.trim().is_empty() => *t = "nové slovo pes".into(),
            _ => {}
        }
    }
    let t = db.begin().await.unwrap();
    cat.update_xml(&t, coll, name, &old, &events, &kept)
        .await
        .unwrap();
    t.commit().await.unwrap();
}

/// Every way a document or an index comes, changes and goes leaves every
/// index right.
#[test]
fn every_kind_of_write_leaves_the_indexes_right() {
    for seed in 0..12 {
        run(seed, async |db, cat, h| {
            // Some documents are stored, indexed and removed in parts.
            cat.set_stream_min_bytes(3000);
            for c in ["a", "b"] {
                collection(db, cat, c).await;
            }
            let names = ["d0", "d1", "d2", "d3"];
            let mut kinds = [0; 12];
            for step in 0..60 {
                let c = ["a", "b"][h.random_below(2) as usize];
                let other = if c == "a" { "b" } else { "a" };
                let name = names[h.random_below(4) as usize];
                let to = names[h.random_below(4) as usize];
                let s = db.snapshot();
                let there = cat.document(&s, c, name).await.unwrap().is_some();
                let free = cat.document(&s, c, to).await.unwrap().is_none();
                let free_there = cat.document(&s, other, to).await.unwrap().is_none();
                drop(s);
                let kind = h.random_below(12) as usize;
                kinds[kind] += 1;
                let t = match kind {
                    0..=2 => {
                        put(db, cat, c, name, &doc(h, 30)).await;
                        None
                    }
                    3 | 4 => {
                        edit(db, cat, h, c, name).await;
                        None
                    }
                    5 => {
                        cat.pack_fulltext().await.unwrap();
                        None
                    }
                    6 => {
                        cat.index_pending().await.unwrap();
                        cat.defer_value_index(c).await.unwrap();
                        None
                    }
                    7 => {
                        cat.build_value_indexes().await.unwrap();
                        None
                    }
                    _ => Some(db.begin().await.unwrap()),
                };
                if let Some(t) = t {
                    match kind {
                        8 if there => {
                            cat.delete_document(&t, c, name).await.unwrap();
                        }
                        9 if there && free => {
                            cat.rename_document(&t, c, name, to).await.unwrap();
                        }
                        9 if there && free_there => {
                            cat.move_document(&t, (c, name), (other, to)).await.unwrap();
                        }
                        10 => {
                            let on = h.random_below(2) == 0;
                            cat.set_value_index(&t, c, on).await.unwrap();
                        }
                        11 => {
                            cat.drop_index(&t, c, "keys").await.unwrap();
                            cat.create_index(&t, c, "keys", range_on("k"))
                                .await
                                .unwrap();
                            cat.drop_fulltext_index(&t, c, "words").await.unwrap();
                            cat.create_fulltext_index(&t, c, "words", FullTextDef::elements("w"))
                                .await
                                .unwrap();
                        }
                        _ => {}
                    }
                    // Now and then the transaction leaves nothing.
                    if h.random_below(5) == 0 {
                        t.abort().await.unwrap();
                    } else {
                        t.commit().await.unwrap();
                    }
                }
                let r = cat.check_indexes().await.unwrap();
                assert_sound(&r, &format!("seed {seed}, step {step}, write {kind}"));
            }
            assert!(kinds.iter().filter(|n| **n > 0).count() > 9);
            // With nothing left to build, every index is checked.
            cat.index_pending().await.unwrap();
            cat.build_value_indexes().await.unwrap();
            let r = cat.check_indexes().await.unwrap();
            assert_sound(&r, "at the end");
            assert_eq!(r.waiting, Vec::<String>::new());
            let t = db.begin().await.unwrap();
            cat.drop_collection(&t, "a").await.unwrap();
            t.commit().await.unwrap();
            assert_sound(&cat.check_indexes().await.unwrap(), "after a drop");
        });
    }
}

/// Indexes that wait to be built are named, not reported as wrong.
#[test]
fn indexes_that_wait_are_named() {
    run(1, async |db, cat, h| {
        for c in ["a", "b", "off"] {
            collection(db, cat, c).await;
            put(db, cat, c, "d", &doc(h, 5)).await;
        }
        cat.defer_value_index("b").await.unwrap();
        put(db, cat, "b", "e", &doc(h, 5)).await;
        let t = db.begin().await.unwrap();
        cat.set_value_index(&t, "off", false).await.unwrap();
        cat.delete_document(&t, "off", "d").await.unwrap();
        t.commit().await.unwrap();
        let r = cat.check_indexes().await.unwrap();
        assert_sound(&r, "deferred");
        assert_eq!(r.waiting, ["b", "off"]);
        assert_eq!(r.documents, 3);
        cat.set_stream_min_bytes(10);
        put(db, cat, "a", "big", &doc(h, 5)).await;
        let r = cat.check_indexes().await.unwrap();
        assert_sound(&r, "pending");
        assert_eq!(r.waiting, ["a", "b", "off"]);
        cat.index_pending().await.unwrap();
        cat.build_value_indexes().await.unwrap();
        let r = cat.check_indexes().await.unwrap();
        assert_sound(&r, "built");
        assert_eq!(r.waiting, Vec::<String>::new());
    });
}

/// Writes made while a check runs change nothing it reports.
#[test]
fn a_check_sees_one_moment() {
    run(3, async |db, cat, h| {
        collection(db, cat, "a").await;
        for n in 0..12 {
            put(db, cat, "a", &format!("d{n}"), &doc(h, 20)).await;
        }
        let (mut check, mut checker) = cat.begin_index_check(Some(1)).await.unwrap();
        let mut pieces = 0;
        loop {
            // Each piece is one read; between two, someone writes.
            let piece = cat.check_next(&mut check, || true).await.unwrap();
            let last = piece.is_last();
            checker.take(piece).unwrap();
            if last {
                break;
            }
            let name = format!("d{}", pieces % 14);
            match pieces % 3 {
                0 => put(db, cat, "a", &name, &doc(h, 5)).await,
                1 => edit(db, cat, h, "a", &name).await,
                _ => {
                    let t = db.begin().await.unwrap();
                    cat.delete_document(&t, "a", &name).await.unwrap();
                    t.commit().await.unwrap();
                }
            }
            pieces += 1;
        }
        assert!(pieces > 20, "{pieces} pieces");
        let r = checker.finish().unwrap();
        assert_sound(&r, "beside writes");
        assert_eq!(r.documents, 12);
        assert!(r.entries > 0);
    });
}

/// How a record is damaged.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Damage {
    /// It goes.
    Lost,
    /// Its last byte is another one.
    Changed,
    /// A copy of it is there under another document's ID.
    Extra,
}

/// Each tree with where its keys keep the document: from the end of the
/// key when it is short, and which index a report names.
const TREES: [(&str, CheckedIndex); 8] = [
    ("idx.path", CheckedIndex::Paths),
    ("idx.value", CheckedIndex::Values),
    ("idx.range", CheckedIndex::Range),
    ("idx.range.docs", CheckedIndex::Range),
    ("ft.post", CheckedIndex::FullText),
    ("ft.shared", CheckedIndex::FullText),
    ("ft.units", CheckedIndex::FullText),
    ("ft.stats", CheckedIndex::FullText),
];

/// Every single record of every index tree: taken away or changed, the
/// check says so, in the right index, and names the document.
#[test]
fn damage_to_any_record_is_found() {
    run(5, async |db, cat, h| {
        collection(db, cat, "a").await;
        put(db, cat, "a", "packed", &doc(h, 4)).await;
        cat.pack_fulltext().await.unwrap();
        put(db, cat, "a", "own", &doc(h, 4)).await;
        assert_sound(&cat.check_indexes().await.unwrap(), "before");
        for (name, kind) in TREES {
            let tree = VTree::named(db, name).await.unwrap();
            let records = tree.range(db, &db.snapshot(), &[], None).await.unwrap();
            assert!(records.len() > 1, "{name} is empty");
            let every = (records.len() / 40).max(1);
            for (n, (k, v)) in records.iter().enumerate().step_by(every) {
                for damage in [Damage::Lost, Damage::Changed, Damage::Extra] {
                    let t = db.begin().await.unwrap();
                    let (key, value) = match damage {
                        Damage::Lost => {
                            tree.delete(&t, k).await.unwrap();
                            (None, None)
                        }
                        Damage::Changed if v.is_empty() => {
                            t.abort().await.unwrap();
                            continue;
                        }
                        Damage::Changed => {
                            let mut v = v.clone();
                            *v.last_mut().unwrap() ^= 1;
                            (Some(k.clone()), Some(v))
                        }
                        Damage::Extra => {
                            // A key that no document of the catalog has.
                            let mut k = k.clone();
                            let at = document_at(name, &k);
                            k[at] = 0x7E;
                            (Some(k), Some(v.clone()))
                        }
                    };
                    if let (Some(k), Some(v)) = (key, value) {
                        tree.put(&t, &k, &v).await.unwrap();
                    }
                    t.commit().await.unwrap();
                    let r = cat.check_indexes().await.unwrap();
                    let what = format!("{damage:?} record {n} of {name}");
                    assert!(!r.problems.is_empty(), "{what} was not found");
                    for p in &r.problems {
                        assert_eq!(p.kind, kind, "{what}: {p:?}");
                        if damage == Damage::Lost {
                            assert!(p.stored < p.expected || !p.detail.is_empty(), "{p:?}");
                            assert!(["own", "packed"].contains(&&*p.document), "{p:?}");
                            assert_eq!(p.collection, "a");
                        }
                        // A shared record names its documents in its
                        // value: a second one doubles them.
                        if damage == Damage::Extra && name != "ft.shared" {
                            assert!(p.detail.contains("gone"), "{what}: {p:?}");
                        }
                        let named = matches!(kind, CheckedIndex::Range | CheckedIndex::FullText);
                        assert_eq!(named, !p.index.is_empty(), "{what}: {p:?}");
                    }
                    // As it was.
                    let t = db.begin().await.unwrap();
                    for (k, _) in tree.range(db, t.snapshot(), &[], None).await.unwrap() {
                        if !records.iter().any(|(old, _)| *old == k) {
                            tree.delete(&t, &k).await.unwrap();
                        }
                    }
                    tree.put(&t, k, v).await.unwrap();
                    t.commit().await.unwrap();
                }
            }
            assert_sound(&cat.check_indexes().await.unwrap(), name);
        }
    });
}

/// Where a key of tree `name` has the last byte of its document's ID.
fn document_at(name: &str, k: &[u8]) -> usize {
    match name {
        "idx.path" => 11,
        // A folded value ends in two zeros; a marker has none.
        "idx.value" if k[4] == 2 => 6,
        "idx.value" => {
            let end = (5..k.len()).find(|&i| k[i..].starts_with(&[0, 0])).unwrap();
            end + 3
        }
        // Before the label, which starts where the summary's key ends: the
        // document is the last eight bytes that begin with seven zeros.
        "idx.range" => {
            let at = (8..k.len() - 8)
                .rev()
                .find(|&i| k[i..].starts_with(&[0; 7]) && k[i + 7] != 0)
                .unwrap();
            at + 7
        }
        "idx.range.docs" | "ft.units" | "ft.stats" => 15,
        // Index ID, term, two zeros, then the document.
        "ft.post" => (2..k.len()).find(|&i| k[i..].starts_with(&[0, 0])).unwrap() + 3,
        _ => k.len() - 1,
    }
}

/// A document that cannot be read is named, and its index entries are not
/// reported on top.
#[test]
fn a_document_that_cannot_be_read_is_named() {
    run(6, async |db, cat, h| {
        collection(db, cat, "a").await;
        put(db, cat, "a", "bad", &doc(h, 40)).await;
        put(db, cat, "a", "good", &doc(h, 4)).await;
        let chunks = VTree::named(db, "nodes.chunks").await.unwrap();
        let records = chunks.range(db, &db.snapshot(), &[], None).await.unwrap();
        let t = db.begin().await.unwrap();
        chunks.delete(&t, &records[0].0).await.unwrap();
        t.commit().await.unwrap();
        let r = cat.check_indexes().await.unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        let p = &r.problems[0];
        assert_eq!((p.kind, &*p.document), (CheckedIndex::Document, "bad"));
        assert!(p.detail.contains("chunk"), "{p:?}");
    });
}

/// An index declared while a big document waits for its entries leaves
/// that document out, as the others it waits for do: it gets its entries
/// once, when its turn comes, and none stay behind when it goes first.
#[test]
fn an_index_declared_while_a_document_waits_gets_it_once() {
    run(7, async |db, cat, h| {
        collection(db, cat, "a").await;
        for gone in [true, false] {
            cat.set_stream_min_bytes(10);
            put(db, cat, "a", "big", &doc(h, 5)).await;
            let t = db.begin().await.unwrap();
            let name = format!("late-{gone}");
            cat.create_fulltext_index(&t, "a", &name, FullTextDef::elements("e"))
                .await
                .unwrap();
            cat.create_index(&t, "a", &name, range_on("i"))
                .await
                .unwrap();
            t.commit().await.unwrap();
            if gone {
                let t = db.begin().await.unwrap();
                cat.delete_document(&t, "a", "big").await.unwrap();
                t.commit().await.unwrap();
            }
            cat.index_pending().await.unwrap();
            let r = cat.check_indexes().await.unwrap();
            assert_sound(&r, &name);
            assert_eq!(r.waiting, Vec::<String>::new());
            assert_eq!(r.entries == 0, gone);
        }
    });
}
