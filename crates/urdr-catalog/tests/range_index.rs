//! P1-14c: declared range indexes equal a full scan of the stored data,
//! after random loads, replacements, deletes and aborts, for the current
//! snapshot and for older ones; an index declared on a collection that
//! already holds documents is built for them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::BTreeSet;
use std::ops::Bound;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_catalog::{Catalog, CatalogError, CollectionSettings};
use urdr_index::{
    IndexError, KeyEvaluator, KeyField, KeyType, NameTest, NodeTest, Posting, RangeIndexDef, Step,
    StepAxis,
};
use urdr_nodestore::StoredDocument;
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig, Snapshot, SystemClock};
use urdr_wal::WalConfig;
use urdr_xdm::{AtomicValue, NodeKey, NodeKind, TreeSource};

/// One `<e>` element: its `n` attribute (an integer or junk) and the
/// words in its `<k>` children.
#[derive(Debug, Clone)]
struct E {
    n: Option<i64>,
    words: Vec<u8>,
}

const WORDS: [&str; 5] = ["alfa", "Alfa", "beta", "b", "gama"];

fn e() -> impl Strategy<Value = E> {
    (
        proptest::option::weighted(0.8, -20i64..20),
        proptest::collection::vec(0u8..5, 0..3),
    )
        .prop_map(|(n, words)| E { n, words })
}

fn xml(es: &[E]) -> String {
    let mut out = String::from("<r>");
    for e in es {
        match e.n {
            Some(n) => out.push_str(&format!("<e n=' {n} '>")),
            None => out.push_str("<e n='x'>"),
        }
        for w in &e.words {
            out.push_str(&format!("<k>{}</k>", WORDS[*w as usize]));
        }
        out.push_str("</e>");
    }
    out.push_str("</r>");
    out
}

#[derive(Debug, Clone)]
enum Op {
    Store(u8, Vec<E>, bool),
    Delete(u8, bool),
    /// Declare the indexes now (once), on whatever is stored.
    Declare,
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => (0u8..4, proptest::collection::vec(e(), 0..5), proptest::bool::weighted(0.2))
            .prop_map(|(d, es, a)| Op::Store(d, es, a)),
        1 => (0u8..4, proptest::bool::weighted(0.2)).prop_map(|(d, a)| Op::Delete(d, a)),
        1 => Just(Op::Declare),
    ]
}

fn target() -> Vec<Step> {
    vec![Step {
        axis: StepAxis::Descendant,
        kind: NodeTest::Element,
        name: NameTest::local("e"),
    }]
}

/// `n` as an integer; `k` words as codepoint strings; and a composite of
/// the two.
fn defs() -> Vec<(&'static str, RangeIndexDef)> {
    let n = KeyField {
        expr: "@n".into(),
        ty: KeyType::Integer,
    };
    let k = KeyField {
        expr: "k".into(),
        ty: KeyType::String { collation: None },
    };
    vec![
        (
            "n",
            RangeIndexDef {
                target: target(),
                fields: vec![n.clone()],
            },
        ),
        (
            "k",
            RangeIndexDef {
                target: target(),
                fields: vec![k.clone()],
            },
        ),
        (
            "kn",
            RangeIndexDef {
                target: target(),
                fields: vec![k, n],
            },
        ),
    ]
}

/// Every `<e>` with its `n` and its words, read directly.
async fn scan(cat: &Catalog<SimFs>, s: &Snapshot) -> Vec<(Posting, Option<i64>, Vec<String>)> {
    let mut out = Vec::new();
    for d in cat.documents(s, "c").await.unwrap() {
        let doc = cat.read_xml(s, "c", &d.name).await.unwrap().unwrap();
        let root = doc.first_child(doc.root()).unwrap();
        let mut c = doc.first_child(root);
        while let Some(k) = c {
            let n = doc
                .string_value(doc.first_attribute(k).unwrap())
                .trim()
                .parse()
                .ok();
            let mut words = Vec::new();
            let mut w = doc.first_child(k);
            while let Some(x) = w {
                words.push(doc.string_value(x));
                w = doc.next_sibling(x);
            }
            out.push((
                Posting {
                    doc: doc.doc_id(),
                    label: doc.label(k).unwrap().clone(),
                },
                n,
                words,
            ));
            c = doc.next_sibling(k);
        }
    }
    out
}

fn in_range<T: Ord>(v: &T, lo: &Bound<T>, hi: &Bound<T>) -> bool {
    (match lo {
        Bound::Included(l) => v >= l,
        Bound::Excluded(l) => v > l,
        Bound::Unbounded => true,
    }) && (match hi {
        Bound::Included(h) => v <= h,
        Bound::Excluded(h) => v < h,
        Bound::Unbounded => true,
    })
}

fn bounds<T: Clone>(a: T, b: T) -> Vec<(Bound<T>, Bound<T>)> {
    vec![
        (Bound::Included(a.clone()), Bound::Included(b.clone())),
        (Bound::Excluded(a.clone()), Bound::Excluded(b.clone())),
        (Bound::Included(a.clone()), Bound::Unbounded),
        (Bound::Unbounded, Bound::Excluded(b)),
        (Bound::Excluded(a.clone()), Bound::Included(a)),
    ]
}

fn map_bound<T, U>(b: &Bound<T>, f: impl Fn(&T) -> U) -> Bound<U> {
    match b {
        Bound::Included(v) => Bound::Included(f(v)),
        Bound::Excluded(v) => Bound::Excluded(f(v)),
        Bound::Unbounded => Bound::Unbounded,
    }
}

async fn query(
    cat: &Catalog<SimFs>,
    s: &Snapshot,
    name: &str,
    lo: Bound<Vec<AtomicValue>>,
    hi: Bound<Vec<AtomicValue>>,
) -> BTreeSet<Posting> {
    let info = cat.index(s, "c", name).await.unwrap().unwrap();
    let h = cat.range_handle(&info).unwrap();
    let hits = cat
        .ranges()
        .range(
            s,
            &h,
            lo.as_ref().map(Vec::as_slice),
            hi.as_ref().map(Vec::as_slice),
            None,
        )
        .await
        .unwrap();
    assert!(hits.iter().all(|h| h.certain));
    let set: BTreeSet<Posting> = hits.iter().map(|h| h.posting.clone()).collect();
    assert_eq!(set.len(), hits.len(), "a node came back twice");
    // `first` returns the same nodes in key order; a smaller limit gives
    // a prefix of that order.
    let first = |limit: usize| {
        cat.ranges().first(
            s,
            &h,
            lo.as_ref().map(Vec::as_slice),
            hi.as_ref().map(Vec::as_slice),
            None,
            limit,
        )
    };
    let all: Vec<Posting> = first(usize::MAX)
        .await
        .unwrap()
        .into_iter()
        .map(|h| h.posting)
        .collect();
    assert_eq!(all.iter().cloned().collect::<BTreeSet<_>>(), set);
    assert_eq!(all.len(), set.len(), "a node came back twice from first");
    for limit in [0, 1, 2, 17, set.len()] {
        let some: Vec<Posting> = first(limit)
            .await
            .unwrap()
            .into_iter()
            .map(|h| h.posting)
            .collect();
        assert_eq!(some, all[..limit.min(all.len())], "first({limit})");
    }
    set
}

async fn check(cat: &Catalog<SimFs>, s: &Snapshot) -> Result<(), String> {
    if cat.index(s, "c", "n").await.unwrap().is_none() {
        return Ok(());
    }
    let rows = scan(cat, s).await;
    let int = |i: &i64| vec![AtomicValue::untyped(i.to_string())];
    let st = |w: &String| vec![AtomicValue::string(w.as_str())];
    for (a, b) in [(-5i64, 5i64), (0, 0), (-30, -10), (3, 19)] {
        for (lo, hi) in bounds(a, b) {
            let want: BTreeSet<Posting> = rows
                .iter()
                .filter(|(_, n, _)| n.is_some_and(|n| in_range(&n, &lo, &hi)))
                .map(|(p, _, _)| p.clone())
                .collect();
            let got = query(cat, s, "n", map_bound(&lo, int), map_bound(&hi, int)).await;
            if got != want {
                return Err(format!("n in {lo:?}..{hi:?}: {got:?} != {want:?}"));
            }
        }
    }
    // `first` walks the index in key order: `n` never goes down.
    let info = cat.index(s, "c", "n").await.unwrap().unwrap();
    let h = cat.range_handle(&info).unwrap();
    let order: Vec<Option<i64>> = cat
        .ranges()
        .first(s, &h, Bound::Unbounded, Bound::Unbounded, None, usize::MAX)
        .await
        .unwrap()
        .iter()
        .map(|hit| {
            rows.iter()
                .find(|(p, _, _)| *p == hit.posting)
                .and_then(|r| r.1)
        })
        .collect();
    if order.windows(2).any(|w| w[0] > w[1]) || order.contains(&None) {
        return Err(format!("first is not in key order: {order:?}"));
    }
    for (a, b) in [("alfa", "b"), ("Alfa", "beta"), ("b", "b"), ("", "z")] {
        let (a, b) = (a.to_owned(), b.to_owned());
        for (lo, hi) in bounds(a, b) {
            let want: BTreeSet<Posting> = rows
                .iter()
                .filter(|(_, _, ws)| ws.iter().any(|w| in_range(w, &lo, &hi)))
                .map(|(p, _, _)| p.clone())
                .collect();
            let got = query(cat, s, "k", map_bound(&lo, st), map_bound(&hi, st)).await;
            if got != want {
                return Err(format!("k in {lo:?}..{hi:?}: {got:?} != {want:?}"));
            }
            // The composite index with a bound on its first field only.
            let got = query(cat, s, "kn", map_bound(&lo, st), map_bound(&hi, st)).await;
            let want: BTreeSet<Posting> = rows
                .iter()
                .filter(|(_, n, ws)| n.is_some() && ws.iter().any(|w| in_range(w, &lo, &hi)))
                .map(|(p, _, _)| p.clone())
                .collect();
            if got != want {
                return Err(format!("kn prefix in {lo:?}..{hi:?}: {got:?} != {want:?}"));
            }
        }
    }
    // Composite equality on both fields, and a range on the second.
    for w in WORDS {
        for n in [-3i64, 0, 7] {
            let key = vec![AtomicValue::string(w), AtomicValue::untyped(n.to_string())];
            let got = query(
                cat,
                s,
                "kn",
                Bound::Included(key.clone()),
                Bound::Included(key),
            )
            .await;
            let want: BTreeSet<Posting> = rows
                .iter()
                .filter(|(_, m, ws)| *m == Some(n) && ws.iter().any(|x| x == w))
                .map(|(p, _, _)| p.clone())
                .collect();
            if got != want {
                return Err(format!("kn = ({w}, {n}): {got:?} != {want:?}"));
            }
        }
        let lo = vec![AtomicValue::string(w), AtomicValue::untyped("0")];
        let hi = vec![AtomicValue::string(w)];
        let got = query(cat, s, "kn", Bound::Excluded(lo), Bound::Included(hi)).await;
        let want: BTreeSet<Posting> = rows
            .iter()
            .filter(|(_, m, ws)| m.is_some_and(|m| m > 0) && ws.iter().any(|x| x == w))
            .map(|(p, _, _)| p.clone())
            .collect();
        if got != want {
            return Err(format!("kn = ({w}, > 0): {got:?} != {want:?}"));
        }
    }
    Ok(())
}

fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity: 128,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 1024 * 1024,
        },
    }
}

fn run(ops: Vec<Op>) -> Result<(), String> {
    let sim = Sim::new(1);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"range-index-test", config())
                .await
                .unwrap();
            let cat = Catalog::open(&db, Rc::new(SystemClock)).await.unwrap();
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            t.commit().await.unwrap();
            let mut snapshots = Vec::new();
            let mut declared = false;
            for op in ops.into_iter().chain([Op::Declare]) {
                let t = db.begin().await.unwrap();
                let abort = match op {
                    Op::Store(d, es, abort) => {
                        cat.store_xml(&t, "c", &format!("d{d}"), xml(&es).as_bytes())
                            .await
                            .unwrap();
                        abort
                    }
                    Op::Delete(d, abort) => {
                        if cat
                            .document(t.snapshot(), "c", &format!("d{d}"))
                            .await
                            .unwrap()
                            .is_some()
                        {
                            cat.delete_document(&t, "c", &format!("d{d}"))
                                .await
                                .unwrap();
                        }
                        abort
                    }
                    Op::Declare if !declared => {
                        declared = true;
                        for (name, def) in defs() {
                            cat.create_index(&t, "c", name, def).await.unwrap();
                        }
                        false
                    }
                    Op::Declare => false,
                };
                if abort {
                    t.abort().await.unwrap();
                } else {
                    t.commit().await.unwrap();
                }
                let s = db.snapshot();
                check(&cat, &s).await?;
                snapshots.push(s);
            }
            for s in &snapshots {
                check(&cat, s).await?;
            }
            Ok(())
        })
        .unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn range_indexes_equal_a_full_scan(ops in proptest::collection::vec(op(), 1..10)) {
        run(ops).map_err(TestCaseError::fail)?;
    }
}

/// A key evaluator standing in for the engine's: it supports one made-up
/// function to show that any evaluator can be plugged in, and fails on
/// demand.
struct Upper;

impl KeyEvaluator for Upper {
    fn check(&self, expr: &str) -> Result<(), String> {
        match expr {
            "upper-case(k)" | "error()" => Ok(()),
            _ => Err(format!("unknown expression {expr}")),
        }
    }

    fn evaluate(
        &self,
        expr: &str,
        doc: &Arc<StoredDocument>,
        node: NodeKey,
    ) -> Result<Vec<AtomicValue>, String> {
        if expr == "error()" {
            return Err("FOER0000".into());
        }
        let mut out = Vec::new();
        let mut c = doc.first_child(node);
        while let Some(k) = c {
            if doc.kind(k) == NodeKind::Element
                && TreeSource::name(&**doc, k).is_some_and(|q| q.local_name() == "k")
            {
                out.push(AtomicValue::string(doc.string_value(k).to_uppercase()));
            }
            c = doc.next_sibling(k);
        }
        Ok(out)
    }
}

#[test]
fn computed_keys_use_the_plugged_in_evaluator() {
    let sim = Sim::new(3);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"range-index-test", config())
                .await
                .unwrap();
            let cat = Catalog::open(&db, Rc::new(SystemClock)).await.unwrap();
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            let def = |expr: &str| RangeIndexDef {
                target: target(),
                fields: vec![KeyField {
                    expr: expr.into(),
                    ty: KeyType::String { collation: None },
                }],
            };
            // The default evaluator only takes plain paths.
            let err = cat
                .create_index(&t, "c", "u", def("upper-case(k)"))
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                CatalogError::Index(IndexError::Definition(_))
            ));
            cat.set_key_evaluator(Rc::new(Upper));
            cat.create_index(&t, "c", "u", def("upper-case(k)"))
                .await
                .unwrap();
            cat.store_xml(&t, "c", "a", b"<r><e><k>alfa</k></e><e><k>beta</k></e></r>")
                .await
                .unwrap();
            t.commit().await.unwrap();
            let s = db.snapshot();
            let k = [AtomicValue::string("ALFA")];
            let info = cat.index(&s, "c", "u").await.unwrap().unwrap();
            let h = cat.range_handle(&info).unwrap();
            let hits = cat
                .ranges()
                .range(&s, &h, Bound::Included(&k), Bound::Included(&k), None)
                .await
                .unwrap();
            assert_eq!(hits.len(), 1);
            // A failing key expression refuses to build the index over
            // stored documents, and refuses later stores.
            let t = db.begin().await.unwrap();
            let err = cat
                .create_index(&t, "c", "bad", def("error()"))
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                CatalogError::Index(IndexError::Evaluation(_))
            ));
            t.abort().await.unwrap();
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "d", CollectionSettings::default())
                .await
                .unwrap();
            cat.create_index(&t, "d", "bad", def("error()"))
                .await
                .unwrap();
            t.commit().await.unwrap();
            let t = db.begin().await.unwrap();
            let err = cat
                .store_xml(&t, "d", "a", b"<r><e/></r>")
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                CatalogError::Index(IndexError::Evaluation(_))
            ));
            t.abort().await.unwrap();
            // Documents without target nodes store fine.
            let t = db.begin().await.unwrap();
            cat.store_xml(&t, "d", "b", b"<r/>").await.unwrap();
            t.commit().await.unwrap();
            // Dropping the index removes its entries; dropping the
            // collection removes the rest.
            let t = db.begin().await.unwrap();
            cat.drop_index(&t, "c", "u").await.unwrap();
            t.commit().await.unwrap();
            let s = db.snapshot();
            assert!(cat.index(&s, "c", "u").await.unwrap().is_none());
            let hits = cat
                .ranges()
                .range(&s, &h, Bound::Unbounded, Bound::Unbounded, None)
                .await
                .unwrap();
            assert!(hits.is_empty());
        })
        .unwrap();
}

/// A key evaluator whose answers change over time, as an expression
/// reading the clock would: `gen()` returns the current generation, and
/// fails in generation 2.
struct Drift(std::cell::Cell<u32>);

impl KeyEvaluator for Drift {
    fn check(&self, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn evaluate(
        &self,
        _: &str,
        _: &Arc<StoredDocument>,
        _: NodeKey,
    ) -> Result<Vec<AtomicValue>, String> {
        match self.0.get() {
            2 => Err("FOER0000".into()),
            g => Ok(vec![AtomicValue::string(format!("gen{g}"))]),
        }
    }
}

/// Removing a document computes its keys again (decision `range-index-removal`); when they
/// come out differently, or fail, its entries are still all removed and
/// other documents' entries stay.
#[test]
fn entries_go_with_their_document_when_keys_answer_differently_now() {
    let sim = Sim::new(5);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"range-index-test", config())
                .await
                .unwrap();
            let cat = Catalog::open(&db, Rc::new(SystemClock)).await.unwrap();
            let drift = Rc::new(Drift(std::cell::Cell::new(0)));
            cat.set_key_evaluator(drift.clone());
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            let def = RangeIndexDef {
                target: target(),
                fields: vec![KeyField {
                    expr: "gen()".into(),
                    ty: KeyType::String { collation: None },
                }],
            };
            cat.create_index(&t, "c", "g", def).await.unwrap();
            for name in ["a", "b", "c"] {
                cat.store_xml(&t, "c", name, b"<r><e/><e/></r>")
                    .await
                    .unwrap();
            }
            t.commit().await.unwrap();
            let info = cat.index(&db.snapshot(), "c", "g").await.unwrap().unwrap();
            let h = cat.range_handle(&info).unwrap();
            let docs = |s: Snapshot| {
                let (cat, h) = (&cat, &h);
                async move {
                    let hits = cat
                        .ranges()
                        .range(&s, h, Bound::Unbounded, Bound::Unbounded, None)
                        .await
                        .unwrap();
                    hits.iter()
                        .map(|x| x.posting.doc)
                        .collect::<BTreeSet<_>>()
                        .len()
                }
            };
            assert_eq!(docs(db.snapshot()).await, 3);
            // The keys come out differently now: "a" goes all the same.
            drift.0.set(1);
            let t = db.begin().await.unwrap();
            cat.delete_document(&t, "c", "a").await.unwrap();
            t.commit().await.unwrap();
            assert_eq!(docs(db.snapshot()).await, 2);
            // The key expression fails now: "b" goes all the same.
            drift.0.set(2);
            let t = db.begin().await.unwrap();
            cat.delete_document(&t, "c", "b").await.unwrap();
            t.commit().await.unwrap();
            assert_eq!(docs(db.snapshot()).await, 1);
            // The same keys again: the quick way.
            drift.0.set(0);
            let t = db.begin().await.unwrap();
            cat.delete_document(&t, "c", "c").await.unwrap();
            t.commit().await.unwrap();
            assert_eq!(docs(db.snapshot()).await, 0);
        })
        .unwrap();
}
