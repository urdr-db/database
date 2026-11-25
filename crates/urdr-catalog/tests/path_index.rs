//! P1-14a: the path index always equals a full scan of the stored data,
//! after random loads, replacements, deletes and aborts, for the current
//! snapshot and for older ones. So does the value index, once its
//! uncertain hits (wrapper elements, decision 74) are re-checked in the
//! document, and again after it is rebuilt from the documents.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_catalog::{Catalog, CollectionSettings};
use urdr_collation::fold;
use urdr_index::{
    KeyForm, MAX_KEY_VALUE, NameTest, NodeTest, PathStep, Posting, Step, StepAxis, ValueHit,
};
use urdr_nodestore::StoredDocument;
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig, Snapshot, SystemClock};
use urdr_wal::WalConfig;
use urdr_xdm::{NodeKey, NodeKind, TreeSource};

#[derive(Debug, Clone)]
struct El {
    name: (u8, u8),
    attrs: Vec<(u8, u8)>,
    kids: Vec<El>,
    /// Whitespace instead of text between the children, which makes an
    /// element with children a wrapper.
    wrap: bool,
}

fn el() -> impl Strategy<Value = El> {
    let leaf = (
        (0u8..3, 0u8..2),
        proptest::collection::vec((0u8..2, 0u8..2), 0..3),
    )
        .prop_map(|(name, attrs)| El {
            name,
            attrs,
            kids: vec![],
            wrap: false,
        });
    leaf.prop_recursive(4, 30, 4, |inner| {
        (
            (0u8..3, 0u8..2),
            proptest::collection::vec((0u8..2, 0u8..2), 0..3),
            proptest::collection::vec(inner, 0..4),
            proptest::bool::weighted(0.3),
        )
            .prop_map(|(name, attrs, kids, wrap)| El {
                name,
                attrs,
                kids,
                wrap,
            })
    })
}

const NAMES: [&str; 3] = ["a", "b", "c"];
const ATTRS: [&str; 2] = ["x", "y"];
// Values that differ only in accents and case, so folded lookups merge
// some of them; "ve" is already its own fold.
const ATTR_VALUES: [&str; 3] = ["ve", "Vé", "vě"];
const TEXTS: [&str; 3] = ["t", "Tě", "ť"];

fn write(e: &El, out: &mut String) {
    let pre = if e.name.1 == 1 { "n:" } else { "" };
    out.push_str(&format!(
        "<{pre}{} xmlns:n='urn:n'",
        NAMES[e.name.0 as usize]
    ));
    let mut seen = BTreeSet::new();
    for (a, ns) in &e.attrs {
        if seen.insert((a, ns)) {
            let p = if *ns == 1 { "n:" } else { "" };
            out.push_str(&format!(
                " {p}{}='{}'",
                ATTRS[*a as usize],
                ATTR_VALUES[(a + ns) as usize]
            ));
        }
    }
    out.push('>');
    for k in &e.kids {
        write(k, out);
        out.push_str(if e.wrap {
            "\n  "
        } else {
            TEXTS[k.name.0 as usize]
        });
    }
    out.push_str(&format!("</{pre}{}>", NAMES[e.name.0 as usize]));
}

#[derive(Debug, Clone)]
enum Op {
    Store(u8, El, bool),
    Delete(u8, bool),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        3 => (0u8..4, el(), proptest::bool::weighted(0.2)).prop_map(|(d, e, a)| Op::Store(d, e, a)),
        1 => (0u8..4, proptest::bool::weighted(0.2)).prop_map(|(d, a)| Op::Delete(d, a)),
    ]
}

type Scan = BTreeMap<Vec<PathStep>, BTreeSet<Posting>>;
type Values = BTreeMap<(Vec<PathStep>, String), BTreeSet<Posting>>;
type Docs = BTreeMap<u64, Arc<StoredDocument>>;

async fn load_docs(cat: &Catalog<SimFs>, s: &Snapshot) -> Docs {
    let mut docs = BTreeMap::new();
    for d in cat.documents(s, "c").await.unwrap() {
        let doc = cat.read_xml(s, "c", &d.name).await.unwrap().unwrap();
        docs.insert(doc.doc_id(), doc);
    }
    docs
}

/// Whether `n` only wraps elements: it has an element child, and all its
/// text children are whitespace.
fn is_wrapper(doc: &StoredDocument, n: NodeKey) -> bool {
    let mut has_element = false;
    let mut c = doc.first_child(n);
    while let Some(k) = c {
        match doc.kind(k) {
            NodeKind::Element => has_element = true,
            NodeKind::Text if !doc.string_value(k).trim().is_empty() => return false,
            _ => {}
        }
        c = doc.next_sibling(k);
    }
    has_element && doc.kind(n) == NodeKind::Element
}

/// The nodes `hits` stand for, resolved the way a caller does: a certain
/// hit counts as it is, and an uncertain one counts when `keep` accepts
/// its value in the document. Only wrappers and values longer than a key
/// may be uncertain, and no node may be found twice.
fn resolve(
    docs: &Docs,
    hits: &[ValueHit],
    keep: impl Fn(&str) -> bool,
) -> Result<BTreeSet<Posting>, String> {
    let mut out = BTreeSet::new();
    for h in hits {
        let doc = &docs[&h.posting.doc];
        let n = doc.find(&h.posting.label).unwrap();
        let value = doc.string_value(n);
        if !h.certain && !is_wrapper(doc, n) && value.len() <= MAX_KEY_VALUE {
            return Err(format!("uncertain hit {h:?} is not a wrapper"));
        }
        if h.certain && is_wrapper(doc, n) {
            return Err(format!("wrapper {h:?} reported as certain"));
        }
        if (h.certain || keep(&value)) && !out.insert(h.posting.clone()) {
            return Err(format!("{h:?} found twice"));
        }
    }
    Ok(out)
}

/// Every element and attribute by path and string value.
async fn scan_values(cat: &Catalog<SimFs>, s: &Snapshot, by_path: &Scan) -> Values {
    let mut out = Values::new();
    let mut docs = BTreeMap::new();
    for d in cat.documents(s, "c").await.unwrap() {
        let doc = cat.read_xml(s, "c", &d.name).await.unwrap().unwrap();
        docs.insert(doc.doc_id(), doc);
    }
    for (path, postings) in by_path {
        for p in postings {
            let doc = &docs[&p.doc];
            let v = doc.string_value(doc.find(&p.label).unwrap());
            out.entry((path.clone(), v)).or_default().insert(p.clone());
        }
    }
    out
}

/// Every element and attribute of every document, by path, read directly.
async fn scan(cat: &Catalog<SimFs>, s: &Snapshot) -> Scan {
    let mut out: Scan = BTreeMap::new();
    for d in cat.documents(s, "c").await.unwrap() {
        let doc = cat.read_xml(s, "c", &d.name).await.unwrap().unwrap();
        fn walk(
            doc: &urdr_nodestore::StoredDocument,
            n: NodeKey,
            path: &mut Vec<PathStep>,
            out: &mut Scan,
        ) {
            let step = |k: NodeKey, kind| {
                let q = TreeSource::name(doc, k).unwrap();
                PathStep {
                    kind,
                    uri: q.namespace().unwrap_or("").to_owned(),
                    local: q.local_name().to_owned(),
                }
            };
            let mut a = doc.first_attribute(n);
            while let Some(k) = a {
                path.push(step(k, NodeTest::Attribute));
                out.entry(path.clone()).or_default().insert(Posting {
                    doc: doc.doc_id(),
                    label: doc.label(k).unwrap().clone(),
                });
                path.pop();
                a = doc.next_attribute(k);
            }
            let mut c = doc.first_child(n);
            while let Some(k) = c {
                if doc.kind(k) == NodeKind::Element {
                    path.push(step(k, NodeTest::Element));
                    out.entry(path.clone()).or_default().insert(Posting {
                        doc: doc.doc_id(),
                        label: doc.label(k).unwrap().clone(),
                    });
                    walk(doc, k, path, out);
                    path.pop();
                }
                c = doc.next_sibling(k);
            }
        }
        walk(&doc, doc.root(), &mut Vec::new(), &mut out);
    }
    out
}

async fn check(cat: &Catalog<SimFs>, s: &Snapshot) -> Result<(), String> {
    let expected = scan(cat, s).await;
    let docs = load_docs(cat, s).await;
    let paths = cat.paths();
    let mut got: Scan = BTreeMap::new();
    for id in paths.path_ids() {
        let entries = paths.lookup(s, &[id], None).await.unwrap();
        if !entries.is_empty() {
            got.insert(paths.path(id).unwrap(), entries.into_iter().collect());
        }
    }
    if got != expected {
        return Err(format!("index differs from scan:\n{got:#?}\n{expected:#?}"));
    }
    // Value lookups equal the scan for every (path, value).
    let ids: BTreeMap<Vec<PathStep>, u32> = paths
        .path_ids()
        .into_iter()
        .map(|id| (paths.path(id).unwrap(), id))
        .collect();
    let mut folded: Values = BTreeMap::new();
    for ((path, value), postings) in scan_values(cat, s, &expected).await {
        let hits = cat
            .values()
            .eq(s, &[ids[&path]], &value, KeyForm::Exact, None)
            .await
            .unwrap();
        let got = resolve(&docs, &hits, |v| v == value)?;
        if got != postings {
            return Err(format!("value index differs for {path:?} = {value:?}"));
        }
        // Exact prefix search on the first character finds every value on
        // the path starting with it.
        let first: String = value.chars().take(1).collect();
        let hits = cat
            .values()
            .starts_with(s, &[ids[&path]], &first, KeyForm::Exact, None)
            .await
            .unwrap();
        let got = resolve(&docs, &hits, |v| v.starts_with(&first))?;
        let expect: BTreeSet<Posting> = expected[&path]
            .iter()
            .filter(|p| {
                let doc = &docs[&p.doc];
                doc.string_value(doc.find(&p.label).unwrap())
                    .starts_with(&first)
            })
            .cloned()
            .collect();
        if got != expect {
            return Err(format!("exact prefix {first:?} differs for {path:?}"));
        }
        folded
            .entry((path.clone(), fold(&value)))
            .or_default()
            .extend(postings);
    }
    // Folded lookups, by any spelling, equal the scan grouped by fold.
    for ((path, f), postings) in &folded {
        for query in [f.clone(), f.to_uppercase()] {
            let hits = cat
                .values()
                .eq(s, &[ids[path]], &query, KeyForm::Folded, None)
                .await
                .unwrap();
            let got = resolve(&docs, &hits, |v| fold(v) == fold(&query))?;
            if &got != postings {
                return Err(format!("folded lookup differs for {path:?} = {query:?}"));
            }
        }
        // Prefix search on the first character finds every value starting
        // with it after folding.
        let first: String = f.chars().take(1).collect();
        let expect: BTreeSet<Posting> = folded
            .iter()
            .filter(|((p, g), _)| p == path && g.starts_with(&first))
            .flat_map(|(_, v)| v.iter().cloned())
            .collect();
        let hits = cat
            .values()
            .starts_with(s, &[ids[path]], &first, KeyForm::Folded, None)
            .await
            .unwrap();
        let got = resolve(&docs, &hits, |v| fold(v).starts_with(&fold(&first)))?;
        if got != expect {
            return Err(format!("folded prefix {first:?} differs for {path:?}"));
        }
    }
    // Name queries: //b and //n:a/@x merge several paths.
    let all = |kind, uri: &str, local: &str| -> BTreeSet<Posting> {
        expected
            .iter()
            .filter(|(p, _)| {
                p.last()
                    .is_some_and(|l| l.kind == kind && l.uri == uri && l.local == local)
            })
            .flat_map(|(_, v)| v.iter().cloned())
            .collect()
    };
    let q = |kind, uri: &str, local: &str| Step {
        axis: StepAxis::Descendant,
        kind,
        name: NameTest {
            uri: Some(uri.to_owned()),
            local: Some(local.to_owned()),
        },
    };
    let b: BTreeSet<Posting> = paths
        .find(s, &[q(NodeTest::Element, "", "b")], None)
        .await
        .unwrap()
        .into_iter()
        .collect();
    if b != all(NodeTest::Element, "", "b") {
        return Err("//b differs".into());
    }
    let x: BTreeSet<Posting> = paths
        .find(s, &[q(NodeTest::Attribute, "urn:n", "x")], None)
        .await
        .unwrap()
        .into_iter()
        .collect();
    if x != all(NodeTest::Attribute, "urn:n", "x") {
        return Err("//@n:x differs".into());
    }
    Ok(())
}

fn run(ops: Vec<Op>) -> Result<(), String> {
    run_with(ops, None)
}

/// [`run`], storing documents over `stream_min` bytes in batches.
fn run_with(ops: Vec<Op>, stream_min: Option<usize>) -> Result<(), String> {
    let sim = Sim::new(1);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let config = DbConfig {
                buffer: BufferConfig {
                    capacity: 128,
                    max_pages: 1 << 16,
                },
                wal: WalConfig {
                    segment_size: 1024 * 1024,
                },
            };
            let db = Database::create(&fs, Path::new("/db"), *b"path-index-test!", config)
                .await
                .unwrap();
            let cat = Catalog::open(&db, Rc::new(SystemClock)).await.unwrap();
            if let Some(n) = stream_min {
                cat.set_stream_min_bytes(n);
            }
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            t.commit().await.unwrap();
            let mut snapshots = Vec::new();
            for op in ops {
                let t = db.begin().await.unwrap();
                let abort = match op {
                    Op::Store(d, e, abort) => {
                        let mut xml = String::new();
                        write(&e, &mut xml);
                        cat.store_xml(&t, "c", &format!("d{d}"), xml.as_bytes())
                            .await
                            .unwrap();
                        abort
                    }
                    Op::Delete(d, abort) => {
                        cat.delete_document(&t, "c", &format!("d{d}"))
                            .await
                            .unwrap();
                        abort
                    }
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
            // Older snapshots still see the index as it was.
            for s in &snapshots {
                check(&cat, s).await?;
            }
            drop(snapshots);
            // A rebuild from the documents (decision `bulk-import`) gives
            // the same index: first of half the documents, keeping the
            // entries of the others, then of all, sorting through run
            // files.
            for half in [true, false] {
                let mut r = cat.values().rebuild(256).await.unwrap();
                let s = r.snapshot().unwrap().clone();
                for d in cat.documents(&s, "c").await.unwrap() {
                    if !half || d.id % 2 == 0 {
                        let doc = cat.read_xml(&s, "c", &d.name).await.unwrap().unwrap();
                        r.add(cat.paths(), &doc).await.unwrap();
                    }
                }
                if half {
                    r.finish_keeping(|d| d % 2 == 1).await.unwrap();
                } else {
                    r.finish().await.unwrap();
                }
                check(&cat, &db.snapshot()).await?;
            }
            Ok(())
        })
        .unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn path_index_equals_a_full_scan(ops in proptest::collection::vec(op(), 1..12)) {
        run(ops).map_err(TestCaseError::fail)?;
    }

    /// The same with documents over 100 bytes stored in batches.
    #[test]
    fn path_index_of_documents_stored_in_batches_equals_a_full_scan(
        ops in proptest::collection::vec(op(), 1..12)
    ) {
        run_with(ops, Some(100)).map_err(TestCaseError::fail)?;
    }
}
