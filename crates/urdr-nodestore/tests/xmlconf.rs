//! The W3C XML conformance suite (xmlts20130923) through the node store.
//!
//! Every document of the suite that Urðr's parser accepts is stored and
//! read back. It must give the exact events it was stored from (invariant
//! 21), and the same nodes as the in-memory tree built from the same bytes
//! (P1-01): the two trees are written apart, so an odd document that one of
//! them reads wrongly shows up as a difference. Then the document is
//! stored again as a new version in which nothing changed (U-03), which
//! must keep every label, name and character.
//!
//! One difference is known and left out of the comparison: records keep no
//! attribute types from the DTD, so an attribute that the DTD declares `ID`,
//! `IDREF` or `IDREFS` is an ordinary one in a stored document, and only
//! `xml:id` is an ID (`docs/storage/nodestore.md`, "Not yet").
//!
//! The suite is not in the repository: `scripts/fetch-xmlconf.sh` fetches
//! it. Without it the test is skipped, except where
//! `URDR_REQUIRE_TESTDATA` is set, as in CI.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{NodeStore, OrdPath, StoredDocument};
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;
use urdr_xdm::{NodeHandle, NodeKind, TreeSource};
use urdr_xml_parse::{AttributeType, Event, ParseOptions, parse_to_events, parse_tree};
use urdr_xml_serialize::write_events;

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-xconf!";

/// Fewest documents the suite must give: a wrong path or a parser that
/// refuses everything must not pass as "nothing differs".
const AT_LEAST: usize = 1500;

/// Documents stored in one transaction.
const BATCH: usize = 64;

fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity: 1024,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 4 * 1024 * 1024,
        },
    }
}

fn suite_dir() -> PathBuf {
    match std::env::var_os("URDR_XMLCONF_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xmlconf"),
    }
}

fn required() -> bool {
    std::env::var("URDR_REQUIRE_TESTDATA").is_ok_and(|v| v != "0" && !v.is_empty())
}

/// The `.xml` files below `dir`, in order of their paths.
fn xml_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            xml_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "xml") {
            out.push(path);
        }
    }
}

/// The events of `xml` as a stored document can give them: without the
/// attribute types of the DTD. `None` if it is not well-formed.
fn events_of(xml: &[u8]) -> Option<Vec<Event>> {
    let mut events = parse_to_events(xml, ParseOptions::default()).ok()?;
    for e in &mut events {
        let Event::StartElement(s) = e else { continue };
        for a in &mut s.attributes {
            let xml_id = a.name.prefix.as_deref() == Some("xml") && a.name.local == "id";
            a.declared = if xml_id {
                AttributeType::Id
            } else {
                AttributeType::Cdata
            };
        }
    }
    Some(events)
}

/// What two trees must agree on for one node.
fn describe(n: &NodeHandle) -> String {
    let tree = n.tree();
    let name = n.name().map(|q| {
        format!(
            "{}{{{}}}{}",
            q.prefix().unwrap_or(""),
            q.namespace().unwrap_or(""),
            q.local_name()
        )
    });
    let mut scope: Vec<(String, String)> = match n.kind() {
        NodeKind::Element => tree
            .in_scope_namespaces(n.key())
            .iter()
            .map(|(p, u)| (p.to_string(), u.to_string()))
            .collect(),
        _ => Vec::new(),
    };
    scope.sort();
    format!("{:?} {name:?} {scope:?} {:?}", n.kind(), n.string_value())
}

/// The first difference between two trees, node by node: kind, name,
/// namespaces in scope, value, attributes and children, in order.
fn difference(stored: &NodeHandle, parsed: &NodeHandle) -> Option<String> {
    let mut stack = vec![(stored.clone(), parsed.clone())];
    while let Some((a, b)) = stack.pop() {
        let (x, y) = (describe(&a), describe(&b));
        if x != y {
            return Some(format!("stored {x}\n      parsed {y}"));
        }
        for (what, xs, ys) in [
            (
                "attributes",
                a.attributes().collect::<Vec<_>>(),
                b.attributes().collect::<Vec<_>>(),
            ),
            (
                "children",
                a.children().collect::<Vec<_>>(),
                b.children().collect::<Vec<_>>(),
            ),
        ] {
            if xs.len() != ys.len() {
                return Some(format!(
                    "{x}: {} {what} stored, {} parsed",
                    xs.len(),
                    ys.len()
                ));
            }
            stack.extend(xs.into_iter().zip(ys));
        }
    }
    None
}

/// The labels of a document's nodes in document order, without the
/// document node's.
fn labels(doc: &StoredDocument) -> Vec<OrdPath> {
    doc.records()
        .iter()
        .filter_map(|r| r.label.clone())
        .skip(1)
        .collect()
}

/// Holds a document read back to the bytes it was stored from.
fn check(doc: StoredDocument, xml: &[u8], events: &[Event]) -> Result<(), String> {
    let read = doc.events();
    if read != events {
        let at = read.iter().zip(events).position(|(a, b)| a != b);
        let at = at.unwrap_or(read.len().min(events.len()));
        return Err(format!(
            "the events differ:\n      stored {:?}\n      parsed {:?}",
            read.get(at),
            events.get(at)
        ));
    }
    if doc.to_xml() != write_events(events) {
        return Err("the text differs from the text of the events".into());
    }
    let parsed = parse_tree(xml, ParseOptions::default()).map_err(|e| e.to_string())?;
    let parsed: Arc<dyn TreeSource> = parsed;
    let stored: Arc<dyn TreeSource> = Arc::new(doc);
    let root = |t: &Arc<dyn TreeSource>| NodeHandle::new(Arc::clone(t), t.root());
    match difference(&root(&stored), &root(&parsed)) {
        Some(d) => Err(format!("the trees differ:\n      {d}")),
        None => Ok(()),
    }
}

#[test]
fn the_conformance_suite_comes_back_as_it_was_stored() {
    let dir = suite_dir();
    if !dir.join("xmlconf.xml").is_file() {
        assert!(
            !required(),
            "XML conformance suite not found in {}",
            dir.display()
        );
        eprintln!(
            "SKIPPED: XML conformance suite not found in {}",
            dir.display()
        );
        return;
    }
    let mut files = Vec::new();
    xml_files(&dir, &mut files);
    // The suite also holds documents that are not well-formed.
    let documents: Vec<(PathBuf, Vec<u8>, Vec<Event>)> = files
        .into_iter()
        .filter_map(|path| {
            let xml = std::fs::read(&path).unwrap();
            let events = events_of(&xml)?;
            Some((path, xml, events))
        })
        .collect();
    let mut failures = Vec::new();
    let sim = Sim::new(21);
    let fs: SimFs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new(DIR), ID, config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            for (b, batch) in documents.chunks(BATCH).enumerate() {
                // Document IDs only grow: the first versions of a batch,
                // then the second ones.
                let first = |i: usize| (2 * BATCH * b + i) as u64 + 1;
                let second = |i: usize| first(i) + BATCH as u64;
                let name = |i: usize| batch[i].0.display().to_string();

                let txn = db.begin().await.unwrap();
                for (i, (_, xml, _)) in batch.iter().enumerate() {
                    if let Err(e) = store.store_xml(&txn, first(i), xml).await {
                        failures.push(format!("{}: not stored: {e}", name(i)));
                    }
                }
                txn.commit().await.unwrap();

                let snapshot = db.snapshot();
                let txn = db.begin().await.unwrap();
                for (i, (_, xml, events)) in batch.iter().enumerate() {
                    let Some(doc) = store.read(&snapshot, first(i)).await.unwrap() else {
                        continue;
                    };
                    let kept: Vec<Option<OrdPath>> = labels(&doc).into_iter().map(Some).collect();
                    if let Err(e) = store
                        .store_version(&txn, &doc, second(i), second(i), events, &kept)
                        .await
                    {
                        failures.push(format!("{}: no second version: {e}", name(i)));
                    }
                    store.delete(&txn, first(i)).await.unwrap();
                    if let Err(e) = check(doc, xml, events) {
                        failures.push(format!("{}: {e}", name(i)));
                    }
                }
                txn.commit().await.unwrap();

                for (i, (_, xml, events)) in batch.iter().enumerate() {
                    let old = store.read(&snapshot, first(i)).await.unwrap();
                    let new = store.read(&db.snapshot(), second(i)).await.unwrap();
                    let (Some(old), Some(new)) = (old, new) else {
                        continue;
                    };
                    if labels(&old) != labels(&new) {
                        failures.push(format!("{}: the second version's labels", name(i)));
                    }
                    if let Err(e) = check(new, xml, events) {
                        failures.push(format!("{}, second version: {e}", name(i)));
                    }
                }
            }
        })
        .unwrap();
    println!(
        "{} documents, {} differences",
        documents.len(),
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} differences:\n  {}",
        failures.len(),
        failures.join("\n  ")
    );
    assert!(
        documents.len() >= AT_LEAST,
        "only {} documents read",
        documents.len()
    );
}
