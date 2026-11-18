//! Slice 1 (decision 28), data services part: store the Haller fixture,
//! read it back exactly, navigate it, and survive a restart.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;
use std::sync::Arc;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{NodeStore, StoredDocument};
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;
use urdr_xdm::{NodeHandle, NodeKind, TreeSource};
use urdr_xml_parse::{Event, ParseOptions, parse_to_events};

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-test!!";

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

fn events(xml: &[u8]) -> Vec<Event> {
    parse_to_events(xml, ParseOptions::default()).unwrap()
}

/// `//lemma[. = 'všemír']/ancestor::entry/@num`, walked by hand.
fn entry_num_of_lemma(doc: &Arc<StoredDocument>, lemma: &str) -> Vec<String> {
    let tree: Arc<dyn TreeSource> = doc.clone();
    let mut out = Vec::new();
    let mut stack = vec![NodeHandle::new(Arc::clone(&tree), tree.root())];
    while let Some(n) = stack.pop() {
        let kids: Vec<_> = n.children().collect();
        stack.extend(kids.into_iter().rev());
        if n.kind() == NodeKind::Element
            && n.name().is_some_and(|q| q.local_name() == "lemma")
            && n.string_value() == lemma
        {
            let mut up = n.parent();
            while let Some(a) = up {
                if a.name().is_some_and(|q| q.local_name() == "entry") {
                    for at in a.attributes() {
                        if at.name().is_some_and(|q| q.local_name() == "num") {
                            out.push(at.string_value());
                        }
                    }
                }
                up = a.parent();
            }
        }
    }
    out
}

#[test]
fn haller_round_trips_and_survives_restart() {
    let sim = Sim::new(7);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    let haller = fixture("haller1_0001-0017.xml");
    let sermo = fixture("Sermo_de_die_iudicii.xml");
    let (haller_events, sermo_events) = (events(&haller), events(&sermo));

    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        let stats = store.store_xml(&txn, 1, &haller).await.unwrap();
        assert!(stats.chunks > 5, "{stats:?}");
        store.store_xml(&txn, 2, &sermo).await.unwrap();
        // Not visible to others before commit.
        assert!(store.read(&db.snapshot(), 1).await.unwrap().is_none());
        txn.commit().await.unwrap();

        let doc = store.read(&db.snapshot(), 1).await.unwrap().unwrap();
        assert_eq!(doc.events(), haller_events);
        let doc = Arc::new(doc);
        assert_eq!(entry_num_of_lemma(&doc, "všemír"), vec!["1".to_owned()]);
        let doc2 = store.read(&db.snapshot(), 2).await.unwrap().unwrap();
        assert_eq!(doc2.events(), sermo_events);
        // No checkpoint: the restart must replay the log.
    })
    .unwrap();
    sim.crash();
    h.block_on(async {
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let snap = db.snapshot();
        let doc = store.open_tree(&snap, 1).await.unwrap().unwrap();
        assert_eq!(doc.events(), haller_events);
        assert_eq!(entry_num_of_lemma(&doc, "všemír"), vec!["1".to_owned()]);
        assert_eq!(
            store.read(&snap, 2).await.unwrap().unwrap().events(),
            sermo_events
        );

        // Delete one, checkpoint, restart again.
        let txn = db.begin().await.unwrap();
        assert!(store.delete(&txn, 2).await.unwrap());
        txn.commit().await.unwrap();
        // The old snapshot still sees it (MVCC).
        assert!(store.read(&snap, 2).await.unwrap().is_some());
        assert!(store.read(&db.snapshot(), 2).await.unwrap().is_none());
        db.checkpoint().await.unwrap();
    })
    .unwrap();
    sim.crash();
    h.block_on(async {
        let db = Database::open(&fs, Path::new(DIR), config()).await.unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let snap = db.snapshot();
        assert_eq!(
            store.read(&snap, 1).await.unwrap().unwrap().events(),
            haller_events
        );
        assert!(store.read(&snap, 2).await.unwrap().is_none());
    })
    .unwrap();
}

#[test]
fn labels_follow_document_order_and_find_their_nodes() {
    let sim = Sim::new(8);
    let fs: SimFs = sim.fs();
    let haller = fixture("haller1_0001-0017.xml");
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new(DIR), ID, config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let txn = db.begin().await.unwrap();
            store.store_xml(&txn, 9, &haller).await.unwrap();
            txn.commit().await.unwrap();
            let doc = store.read(&db.snapshot(), 9).await.unwrap().unwrap();
            let mut prev = None;
            for i in 0..doc.node_count() as u64 {
                let key = urdr_xdm::NodeKey(i);
                let label = doc.label(key).unwrap().clone();
                assert_eq!(doc.find(&label), Some(key));
                if let Some(p) = doc.parent(key) {
                    assert!(doc.label(p).unwrap().is_parent_of(&label));
                }
                assert!(prev.as_ref().is_none_or(|p| p < &label));
                prev = Some(label);
            }
        })
        .unwrap();
}

#[test]
fn markup_choices_survive() {
    let xml = br#"<?xml version="1.0" standalone="yes"?>
<!DOCTYPE r [<!ENTITY eacute "&#233;"><!ENTITY b "<b>x</b>">]>
<?xml-model href="r.rng"?>
<!-- top -->
<r xmlns="urn:r" xmlns:p="urn:p" p:a="v&eacute;" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="t">Ha&eacute;ller <![CDATA[<raw>]]> &b; <e/><e></e>
  mixed <p:q>text</p:q>
</r>
"#;
    let sim = Sim::new(9);
    let fs: SimFs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new(DIR), ID, config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let txn = db.begin().await.unwrap();
            store.store_xml(&txn, 3, xml).await.unwrap();
            txn.commit().await.unwrap();
            let doc = store.read(&db.snapshot(), 3).await.unwrap().unwrap();
            assert_eq!(doc.events(), events(xml));
            let root = doc.first_child(doc.root()).unwrap();
            // The PI and comment before the root element are nodes.
            assert_eq!(doc.kind(root), NodeKind::ProcessingInstruction);
            let r = doc.next_sibling(doc.next_sibling(root).unwrap()).unwrap();
            assert_eq!(doc.name(r).unwrap().local_name(), "r");
            let text = doc.first_child(r).unwrap();
            assert!(doc.string_value(text).starts_with("Haéller <raw> "));
            let ns = doc.in_scope_namespaces(r);
            assert!(ns.iter().any(|(p, u)| &**p == "p" && &**u == "urn:p"));
            assert!(ns.iter().any(|(p, u)| p.is_empty() && &**u == "urn:r"));
        })
        .unwrap();
}
