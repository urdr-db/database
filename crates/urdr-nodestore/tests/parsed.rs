//! A document parsed into records apart from its store
//! (`ParsedDocument::parse`, as the server does on the caller's thread)
//! is stored exactly as one stored from its text or from its events.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{NodeStore, NodeStoreError, ParsedDocument};
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;
use urdr_xml_parse::{ParseOptions, parse_to_events};

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-parsed";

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

#[test]
fn a_parsed_document_is_stored_like_its_text_and_events() {
    let sim = Sim::new(7);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    let docs: Vec<Vec<u8>> = vec![
        haller(),
        // Declaration, doctype, entities, CDATA, namespaces, attributes
        // with references, comments and PIs inside and outside the root.
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<!DOCTYPE r [<!ENTITY e "ent">]>
<!--before--><?p before?>
<r xmlns="urn:a" xmlns:b="urn:b" b:x="a&amp;b" y='&e;'>t&e;<![CDATA[<c>]]><b:s/><!--c--><?q d?>
  <s>x</s></r>
<!--after-->"#
            .to_vec(),
        b"<e/>".to_vec(),
    ];
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        for (i, xml) in docs.iter().enumerate() {
            let base = 3 * i as u64;
            let (a, from_text) = store.store_xml_doc(&txn, base + 1, xml).await.unwrap();
            let events = parse_to_events(xml, ParseOptions::default()).unwrap();
            let (b, from_events) = store
                .store_events_doc(&txn, base + 2, &events)
                .await
                .unwrap();
            // Parsed on another thread, as the server does.
            let owned = xml.clone();
            let parsed = std::thread::spawn(move || ParsedDocument::parse(&owned).unwrap())
                .join()
                .unwrap();
            let (c, from_parsed) = store
                .store_parsed_doc(&txn, base + 3, parsed)
                .await
                .unwrap();
            assert_eq!(from_parsed.records(), from_text.records(), "document {i}");
            assert_eq!(from_parsed.records(), from_events.records(), "document {i}");
            assert_eq!(from_parsed.events(), events, "document {i}");
            assert_eq!((a.nodes, a.bytes), (c.nodes, c.bytes));
            assert_eq!((b.nodes, b.bytes), (c.nodes, c.bytes));
        }
        txn.commit().await.unwrap();
        let snap = db.snapshot();
        for (i, xml) in docs.iter().enumerate() {
            let read = store.read(&snap, 3 * i as u64 + 3).await.unwrap().unwrap();
            let events = parse_to_events(xml, ParseOptions::default()).unwrap();
            assert_eq!(read.events(), events, "document {i}");
        }
    })
    .unwrap();
}

#[test]
fn a_document_that_is_not_well_formed_fails_to_parse() {
    for xml in [&b"<a><b></a>"[..], b"<a>", b"", b"<a/><b/>"] {
        assert!(matches!(
            ParsedDocument::parse(xml),
            Err(NodeStoreError::Xml(_))
        ));
    }
}
