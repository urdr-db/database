//! Documents read a few chunks at a time (`NodeStore::open_cursor` and
//! `NodeStore::read_next`) and turned into events record by record
//! (`RecordEvents`), as streamed transformations read them, give the
//! events of the whole document, as the snapshot they were opened with
//! sees it.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{ChunkCursor, NameTable, NodeStore, RecordEvents};
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig, Snapshot};
use urdr_wal::WalConfig;
use urdr_xml_parse::{Event, QName};

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-cursor";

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

/// Many small elements with attributes, so that attributes and the
/// elements they belong to fall in different chunks.
fn records(n: usize) -> Vec<u8> {
    let mut xml =
        String::from(r#"<?xml version="1.0"?><!--top--><r xmlns="urn:a" xmlns:b="urn:b">"#);
    for i in 0..n {
        xml.push_str(&format!(
            r#"<b:e id="{i}" b:x="{i}" y="&lt;{i}&gt;">text {i} &amp; more<![CDATA[<c>]]></b:e><?p {i}?>"#
        ));
    }
    xml.push_str("</r><!--end-->");
    xml.into_bytes()
}

fn name(names: &NameTable) -> impl Fn(u32) -> QName + '_ {
    |id| {
        let n = names.get(id).unwrap();
        QName {
            prefix: n.prefix.clone(),
            local: n.local.clone(),
            uri: n.uri.clone(),
        }
    }
}

/// The events of the document `cursor` reads, `batch` chunks at a time.
async fn streamed(
    store: &NodeStore<SimFs>,
    snap: &Snapshot,
    mut cursor: ChunkCursor,
    names: &NameTable,
    batch: usize,
) -> Vec<Event> {
    let name = name(names);
    let mut events = RecordEvents::default();
    let mut out = Vec::new();
    let mut reads = 0;
    while !cursor.is_done() {
        let chunks = store.read_next(snap, &mut cursor, batch).await.unwrap();
        for r in chunks.into_records().unwrap() {
            events.push(&r, &name, &mut out);
        }
        reads += 1;
    }
    events.finish(&name, &mut out);
    assert!(reads >= 1);
    out
}

#[test]
fn a_document_read_chunk_by_chunk_gives_its_events() {
    let sim = Sim::new(7);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    let docs = [haller(), records(3_000), b"<e/>".to_vec()];
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        for (i, xml) in docs.iter().enumerate() {
            store.store_xml(&txn, i as u64 + 1, xml).await.unwrap();
        }
        txn.commit().await.unwrap();

        let snap = db.snapshot();
        let names = store.name_table().await.unwrap();
        for doc in 1..=docs.len() as u64 {
            let whole = store.read(&snap, doc).await.unwrap().unwrap().events();
            for batch in [1, 3, 1_000] {
                let cursor = store.open_cursor(&snap, doc).await.unwrap().unwrap();
                assert_eq!(cursor.doc_id(), doc);
                let got = streamed(&store, &snap, cursor, &names, batch).await;
                assert_eq!(got, whole, "document {doc}, {batch} chunks at a time");
            }
        }
        assert!(store.open_cursor(&snap, 9).await.unwrap().is_none());
    })
    .unwrap();
}

/// Pieces read up to a number of stored bytes at a time, put together
/// again, decode as the document read whole.
#[test]
fn pieces_read_by_size_make_the_document() {
    let sim = Sim::new(9);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    let docs = [haller(), records(3_000), b"<e/>".to_vec()];
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        for (i, xml) in docs.iter().enumerate() {
            store.store_xml(&txn, i as u64 + 1, xml).await.unwrap();
        }
        txn.commit().await.unwrap();

        let snap = db.snapshot();
        let names = store.name_table().await.unwrap();
        for doc in 1..=docs.len() as u64 {
            let whole = store.read(&snap, doc).await.unwrap().unwrap();
            let stored = store.read_encoded(&snap, doc).await.unwrap().unwrap();
            for bytes in [0, 1, 5_000, 20_000, usize::MAX] {
                let mut cursor = store.open_cursor(&snap, doc).await.unwrap().unwrap();
                let mut all = store
                    .read_next_bytes(&snap, &mut cursor, bytes)
                    .await
                    .unwrap();
                let mut reads = 1;
                while !cursor.is_done() {
                    let next = store
                        .read_next_bytes(&snap, &mut cursor, bytes)
                        .await
                        .unwrap();
                    // Each piece holds a chunk, and stops at the first
                    // chunk that takes it to the size asked for.
                    assert!(next.stored_bytes() > 0);
                    all.append(next).unwrap();
                    reads += 1;
                }
                assert_eq!(all.stored_bytes(), stored.stored_bytes());
                if bytes == usize::MAX {
                    assert_eq!(reads, 1);
                } else if bytes >= 5_000 {
                    assert!(reads <= stored.stored_bytes() / bytes + 1, "{reads} reads");
                }
                // Nothing is left once the cursor is done.
                let rest = store
                    .read_next_bytes(&snap, &mut cursor, bytes)
                    .await
                    .unwrap();
                assert_eq!(rest.stored_bytes(), 0);
                let decoded = all.decode(&names).unwrap();
                assert_eq!(decoded.records(), whole.records(), "document {doc}");
            }
        }
        // Pieces of two documents do not go together.
        let mut one = store.read_encoded(&snap, 1).await.unwrap().unwrap();
        let other = store.read_encoded(&snap, 2).await.unwrap().unwrap();
        assert!(one.append(other).is_err());
    })
    .unwrap();
}

#[test]
fn a_cursor_reads_the_document_its_snapshot_sees() {
    let sim = Sim::new(8);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        store.store_xml(&txn, 1, &records(2_000)).await.unwrap();
        txn.commit().await.unwrap();

        let snap = db.snapshot();
        let names = store.name_table().await.unwrap();
        let before = store.read(&snap, 1).await.unwrap().unwrap().events();
        let mut cursor = store.open_cursor(&snap, 1).await.unwrap().unwrap();
        // Part of the document is read, then it is replaced.
        let first = store.read_next(&snap, &mut cursor, 2).await.unwrap();
        let txn = db.begin().await.unwrap();
        store.delete(&txn, 1).await.unwrap();
        store.store_xml(&txn, 1, b"<other/>").await.unwrap();
        txn.commit().await.unwrap();

        // The same cursor goes on reading the document as it was.
        let name = name(&names);
        let mut events = RecordEvents::default();
        let mut out = Vec::new();
        for r in first.into_records().unwrap() {
            events.push(&r, &name, &mut out);
        }
        while !cursor.is_done() {
            let chunks = store.read_next(&snap, &mut cursor, 4).await.unwrap();
            for r in chunks.into_records().unwrap() {
                events.push(&r, &name, &mut out);
            }
        }
        events.finish(&name, &mut out);
        assert_eq!(out, before);
        // A new snapshot sees the new document.
        let now = db.snapshot();
        let names = store.name_table().await.unwrap();
        let cursor = store.open_cursor(&now, 1).await.unwrap().unwrap();
        let got = streamed(&store, &now, cursor, &names, 4).await;
        assert_eq!(got, store.read(&now, 1).await.unwrap().unwrap().events());
    })
    .unwrap();
}
