//! Partial reads (decision 61): a document read for a few target nodes
//! answers navigation inside each target and up its ancestors exactly as
//! the full document does, and holds nothing else.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::BTreeSet;
use std::path::Path;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_nodestore::record::{Body, Record};
use urdr_nodestore::{NodeStore, OrdPath, StoredDocument};
use urdr_sim::Sim;
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;
use urdr_xdm::{NodeKey, TreeSource};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/fixtures")
            .join(name),
    )
    .unwrap()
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

/// A small document with markers inside elements (entity references) and
/// many attributes, so chunk cuts fall inside attribute lists.
fn synthetic() -> Vec<u8> {
    let mut x = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE r [<!ENTITY e \"ent\">]>\n<r a=\"1\" b=\"2\">",
    );
    for i in 0..300 {
        x.push_str(&format!("<s n=\"{i}\""));
        for j in 0..(i % 7) {
            x.push_str(&format!(" a{j}=\"{}\"", "v".repeat(40 * j)));
        }
        x.push_str(&format!(">t{i} &e; <w>x&e;</w>&e;</s>\n"));
    }
    x.push_str("</r>\n<!-- after -->\n");
    x.into_bytes()
}

/// Every record with its label (markers too), in document order.
fn labels(doc: &StoredDocument) -> Vec<OrdPath> {
    doc.records()
        .iter()
        .filter_map(|r| r.label.clone())
        .collect()
}

/// What a partial read for `targets` must hold, taken from the full
/// records: each target's subtree with the markers inside it, and each
/// ancestor with its attributes.
fn expected(full: &[Record], targets: &[OrdPath]) -> Vec<Record> {
    let mut out = Vec::new();
    let mut inside: Option<&OrdPath> = None;
    for r in full {
        match &r.label {
            Some(l) => {
                let keep = targets.iter().any(|t| {
                    l == t
                        || l.is_ancestor_of(t)
                        || t.is_ancestor_of(l)
                        || (matches!(r.body, Body::Attribute { .. })
                            && l.parent().is_some_and(|p| p.is_ancestor_of(t)))
                });
                inside = targets.iter().find(|t| *t == l || t.is_ancestor_of(l));
                if keep {
                    out.push(r.clone());
                }
            }
            None => {
                if let (Some(t), Body::Marker { depth, .. }) = (inside, &r.body) {
                    if *depth as usize >= t.depth() {
                        out.push(r.clone());
                    }
                }
            }
        }
    }
    out
}

/// The node of `doc` labeled `l`, described by kind, name and value.
fn describe(doc: &StoredDocument, k: NodeKey) -> String {
    format!(
        "{:?} {:?} {:?}",
        doc.kind(k),
        doc.name(k).map(|q| q.local_name().to_owned()),
        doc.string_value(k)
    )
}

/// Checks a partial read against the full document.
fn check(full: &StoredDocument, part: &StoredDocument, targets: &[OrdPath]) {
    assert!(part.is_partial());
    assert!(!full.is_partial());
    assert_eq!(part.records(), expected(full.records(), targets).as_slice());
    // The part is written as its events are, like a whole document.
    assert_eq!(
        part.to_xml(),
        urdr_xml_serialize::write_events(&part.events())
    );
    for t in targets {
        let (fk, pk) = (full.find(t).unwrap(), part.find(t).unwrap());
        // The subtree, node by node.
        let mut f = vec![fk];
        let mut p = vec![pk];
        while let (Some(a), Some(b)) = (f.pop(), p.pop()) {
            assert_eq!(describe(full, a), describe(part, b));
            assert_eq!(full.label(a), part.label(b));
            assert_eq!(full.in_scope_namespaces(a), part.in_scope_namespaces(b));
            let kids = |d: &StoredDocument, n: NodeKey| {
                let mut v = Vec::new();
                let mut a = d.first_attribute(n);
                while let Some(x) = a {
                    v.push(x);
                    a = d.next_attribute(x);
                }
                let mut c = d.first_child(n);
                while let Some(x) = c {
                    v.push(x);
                    c = d.next_sibling(x);
                }
                v
            };
            let (fa, pa) = (kids(full, a), kids(part, b));
            assert_eq!(fa.len(), pa.len());
            f.extend(fa);
            p.extend(pa);
        }
        // The ancestors with their attributes.
        let (mut f, mut p) = (full.parent(fk), part.parent(pk));
        while let (Some(a), Some(b)) = (f, p) {
            assert_eq!(describe_shallow(full, a), describe_shallow(part, b));
            (f, p) = (full.parent(a), part.parent(b));
        }
        assert_eq!(f, None);
        assert_eq!(p, None);
    }
}

/// Kind, name, attributes and namespaces, without the string value (which
/// for an ancestor depends on the missing siblings).
fn describe_shallow(doc: &StoredDocument, k: NodeKey) -> String {
    let mut attrs = Vec::new();
    let mut a = doc.first_attribute(k);
    while let Some(x) = a {
        attrs.push(describe(doc, x));
        a = doc.next_attribute(x);
    }
    format!(
        "{:?} {:?} {attrs:?} {:?} {:?}",
        doc.kind(k),
        doc.name(k).map(|q| q.local_name().to_owned()),
        doc.in_scope_namespaces(k),
        doc.label(k)
    )
}

/// Stores the three documents and runs `f` with the store and the full
/// documents.
fn with_docs(
    f: impl AsyncFnOnce(&Database<urdr_sim::SimFs>, &NodeStore<urdr_sim::SimFs>, &[StoredDocument]),
) {
    let sim = Sim::new(5);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"nodestore-part!!", config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let txn = db.begin().await.unwrap();
            let docs = [
                fixture("haller1_0001-0017.xml"),
                fixture("Sermo_de_die_iudicii.xml"),
                synthetic(),
            ];
            for (i, x) in docs.iter().enumerate() {
                let s = store.store_xml(&txn, i as u64 + 1, x).await.unwrap();
                assert!(s.chunks > 2, "{s:?}");
            }
            txn.commit().await.unwrap();
            let snap = db.snapshot();
            let mut full = Vec::new();
            for i in 1..=3 {
                full.push(store.read(&snap, i).await.unwrap().unwrap());
            }
            f(&db, &store, &full).await;
        })
        .unwrap();
}

#[test]
fn every_node_alone() {
    with_docs(async |db, store, full| {
        let snap = db.snapshot();
        for (i, d) in full.iter().enumerate() {
            let all = labels(d);
            // Every node of the synthetic document; every 7th elsewhere.
            let step = if i == 2 { 1 } else { 7 };
            for t in all.iter().step_by(step) {
                let part = store
                    .read_partial(&snap, i as u64 + 1, std::slice::from_ref(t))
                    .await
                    .unwrap()
                    .unwrap();
                check(d, &part, std::slice::from_ref(t));
            }
        }
    });
}

/// The chunks a partial read needs, fetched as stored and decoded on
/// another thread, give the document the partial read gives.
#[test]
fn decoded_elsewhere_it_is_the_same() {
    with_docs(async |db, store, full| {
        let snap = db.snapshot();
        let names = store.name_table().await.unwrap();
        for (i, d) in full.iter().enumerate() {
            let doc = i as u64 + 1;
            let all = labels(d);
            let step = if i == 2 { 1 } else { 13 };
            for (n, t) in all.iter().enumerate().step_by(step) {
                // One target, and a few spread over the document.
                let mut targets = vec![t.clone()];
                if n % 3 == 0 {
                    targets.push(all[(n * 7 + 5) % all.len()].clone());
                    targets.push(all[(n * 11 + 3) % all.len()].clone());
                }
                let part = store
                    .read_partial(&snap, doc, &targets)
                    .await
                    .unwrap()
                    .unwrap();
                let encoded = store
                    .read_partial_encoded(&snap, doc, &targets)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(encoded.doc_id(), doc);
                assert!(encoded.stored_bytes() > 0);
                let table = names.clone();
                let decoded = std::thread::spawn(move || encoded.decode(&table).unwrap())
                    .join()
                    .unwrap()
                    .unwrap();
                assert!(decoded.is_partial());
                assert_eq!(decoded.doc_id(), doc);
                assert_eq!(
                    decoded.records(),
                    part.records(),
                    "document {doc}, node {n}"
                );
            }
        }
        // No document, no target, and a target that is not there.
        let t = labels(&full[0])[5].clone();
        let none = store.read_partial_encoded(&snap, 99, &[t]).await.unwrap();
        assert!(none.is_none());
        let empty = store.read_partial_encoded(&snap, 1, &[]).await.unwrap();
        assert!(empty.unwrap().decode(&names).unwrap().is_none());
        let past = OrdPath::from_ordinals(&[901, 3]);
        let part = store
            .read_partial_encoded(&snap, 1, &[past])
            .await
            .unwrap()
            .unwrap()
            .decode(&names)
            .unwrap()
            .unwrap();
        assert_eq!(part.node_count(), 1);
    });
}

/// An element's attributes may run on into the next chunks, so a partial
/// read looks at the chunk after an ancestor's when that one ends in a
/// child of the ancestor. Children that are not attributes must not pull
/// the next chunk in: in a flat document every chunk ends in a child of
/// the root, and reading one node would read them all.
#[test]
fn a_flat_document_is_not_read_whole_for_one_node() {
    let mut xml = String::from("<list>");
    for i in 0..4000 {
        xml.push_str(&format!("<!--{i:04} {}-->", "c".repeat(i % 23)));
    }
    xml.push_str("</list>");
    let sim = Sim::new(7);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"nodestore-flat!!", config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let txn = db.begin().await.unwrap();
            let stats = store.store_xml(&txn, 1, xml.as_bytes()).await.unwrap();
            assert!(stats.chunks > 8, "{stats:?}");
            txn.commit().await.unwrap();
            let snap = db.snapshot();
            let names = store.name_table().await.unwrap();
            let full = store.read(&snap, 1).await.unwrap().unwrap();
            let all = labels(&full);
            for t in [&all[2], &all[all.len() / 2], &all[all.len() - 1]] {
                let encoded = store
                    .read_partial_encoded(&snap, 1, std::slice::from_ref(t))
                    .await
                    .unwrap()
                    .unwrap();
                // The root's chunk, the node's, and the one after each.
                assert!(
                    encoded.stored_bytes() * stats.chunks <= stats.stored * 4,
                    "{} of {} bytes in {} chunks",
                    encoded.stored_bytes(),
                    stats.stored,
                    stats.chunks
                );
                let part = encoded.decode(&names).unwrap().unwrap();
                check(&full, &part, std::slice::from_ref(t));
            }
        })
        .unwrap();
}

#[test]
fn missing_documents_and_labels() {
    with_docs(async |db, store, full| {
        let snap = db.snapshot();
        let t = labels(&full[0])[5].clone();
        assert!(store.read_partial(&snap, 99, &[t]).await.unwrap().is_none());
        // A label past the document: nothing of it, but the document node
        // is its ancestor.
        let past = OrdPath::from_ordinals(&[901, 3]);
        let part = store
            .read_partial(&snap, 1, &[past])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(part.node_count(), 1);
        assert!(store.read_partial(&snap, 1, &[]).await.unwrap().is_none());
    });
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn several_targets(doc in 0usize..3, picks in proptest::collection::vec(any::<prop::sample::Index>(), 1..5)) {
        with_docs(async |db, store, full| {
            let all = labels(&full[doc]);
            let targets: Vec<OrdPath> = picks
                .iter()
                .map(|p| all[p.index(all.len())].clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let part = store
                .read_partial(&db.snapshot(), doc as u64 + 1, &targets)
                .await
                .unwrap()
                .unwrap();
            check(&full[doc], &part, &targets);
        });
    }
}
