//! `StoredDocument::again` gives the same document as a tree of its own:
//! the same content and document URI, another identity, later in the
//! order of trees, for a document as it was stored and as it was read.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{NodeStore, StoredDocument};
use urdr_sim::Sim;
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;
use urdr_xdm::{NodeKey, TreeSource};

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-again.";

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

/// Every node of `doc` as the query engine sees it: kind, name, value and
/// links.
fn seen(doc: &StoredDocument) -> Vec<String> {
    (0..doc.node_count() as u64)
        .map(|n| {
            let n = NodeKey(n);
            format!(
                "{:?} {:?} {:?} {:?} {:?} {:?}",
                doc.kind(n),
                doc.name(n),
                doc.string_value(n),
                doc.parent(n),
                doc.first_child(n),
                doc.next_sibling(n),
            )
        })
        .collect()
}

fn same_document_another_tree(doc: &StoredDocument) {
    let again = doc.again();
    assert_ne!(again.tree_id(), doc.tree_id());
    assert!(again.tree_id() > doc.tree_id(), "a later tree");
    assert!(again.again().tree_id() > again.tree_id());
    assert_eq!(again.doc_id(), doc.doc_id());
    assert_eq!(again.node_count(), doc.node_count());
    assert_eq!(again.is_partial(), doc.is_partial());
    assert_eq!(again.document_uri(NodeKey(0)), doc.document_uri(NodeKey(0)));
    assert_eq!(seen(&again), seen(doc));
    assert_eq!(again.to_xml(), doc.to_xml());
    assert_eq!(again.events(), doc.events());
    // Given a place, it is the same document standing there, and a tree
    // of its own again has none.
    let under = urdr_xdm::Place::new(&[1]);
    let (b, a) = (
        doc.again().at(&urdr_xdm::TreeMark::at(under.named("b"))),
        doc.again().at(&urdr_xdm::TreeMark::at(under.named("a"))),
    );
    assert_eq!(a.place(), Some(&under.named("a")));
    assert!(a.tree_id().is_placed() && a.tree_id() != b.tree_id());
    assert!(
        a.place() < b.place(),
        "by their places, not as they were made"
    );
    assert_eq!(seen(&a), seen(doc));
    assert_eq!(a.document_uri(NodeKey(0)), doc.document_uri(NodeKey(0)));
    assert!(a.again().place().is_none() && doc.place().is_none());
    // The first tree is as it was.
    drop(again);
    assert_eq!(seen(doc).len(), doc.node_count());
}

#[test]
fn again_is_the_same_document_as_another_tree() {
    let xml = br#"<?xml version="1.0"?>
<!DOCTYPE r [<!ENTITY e "ent">]>
<!--before--><r xmlns:x="urn:x" a="1" x:b="2">t&e;<x:s q="3">u<![CDATA[<c>]]></x:s><?p d?><s/></r>"#;
    let sim = Sim::new(5);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new(DIR), ID, config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let txn = db.begin().await.unwrap();
            let (_, stored) = store.store_xml_doc(&txn, 1, xml).await.unwrap();
            same_document_another_tree(&stored);
            txn.commit().await.unwrap();
            let snap = db.snapshot();
            let read = store.read(&snap, 1).await.unwrap().unwrap();
            same_document_another_tree(&read);
            let named = read.with_document_uri("/d/c/a.xml");
            assert_eq!(
                named.again().document_uri(NodeKey(0)).as_deref(),
                Some("/d/c/a.xml")
            );
            same_document_another_tree(&named);
        })
        .unwrap();
}
