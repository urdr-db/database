//! Documents read as stored (`NodeStore::read_encoded`) and decoded apart
//! from their store (`EncodedDocument::decode`), as builds that decode on
//! several threads do, give what `NodeStore::read` gives.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;
use std::sync::Arc;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{NodeStore, NodeStoreError};
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-encode";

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

/// Text that does not compress, so its chunks are stored as they are.
fn noise(len: usize) -> String {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut text = String::new();
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        text.push(char::from_u32(0x4E00 + (x % 20_000) as u32).unwrap());
    }
    text
}

#[test]
fn a_decoded_document_is_the_one_read() {
    let sim = Sim::new(5);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    let docs: Vec<Vec<u8>> = vec![
        // Many compressed chunks.
        haller(),
        // Chunks stored as they are, with namespaces and attributes.
        format!(
            r#"<r xmlns="urn:a" xmlns:b="urn:b" b:x="1"><b:t y="2">{}</b:t><!--c--><?p q?></r>"#,
            noise(30_000)
        )
        .into_bytes(),
        // One small chunk.
        b"<e/>".to_vec(),
    ];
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
        assert!(!names.is_empty());
        for doc in 1..=docs.len() as u64 {
            let read = store.read(&snap, doc).await.unwrap().unwrap();
            let encoded = store.read_encoded(&snap, doc).await.unwrap().unwrap();
            assert_eq!(encoded.doc_id(), doc);
            assert!(encoded.stored_bytes() > 0);
            // Decoded on another thread, as a build does.
            let table = names.clone();
            let decoded = std::thread::spawn(move || encoded.decode(&table).unwrap())
                .join()
                .unwrap();
            assert_eq!(decoded.doc_id(), doc);
            assert_eq!(decoded.records(), read.records(), "document {doc}");
            assert_eq!(decoded.events(), read.events(), "document {doc}");
        }
        assert!(store.read_encoded(&snap, 9).await.unwrap().is_none());
    })
    .unwrap();
}

/// A table read before a name was first used does not have it; decoding a
/// document using it then fails instead of giving a wrong name.
#[test]
fn a_name_missing_from_the_table_is_an_error() {
    let sim = Sim::new(6);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        store.store_xml(&txn, 1, b"<a/>").await.unwrap();
        txn.commit().await.unwrap();
        let before = Arc::new(store.name_table().await.unwrap());

        let txn = db.begin().await.unwrap();
        store.store_xml(&txn, 2, b"<a><new/></a>").await.unwrap();
        txn.commit().await.unwrap();
        let snap = db.snapshot();
        let encoded = store.read_encoded(&snap, 2).await.unwrap().unwrap();
        let e = encoded.clone().decode(&before).unwrap_err();
        assert!(matches!(e, NodeStoreError::Corrupt(_)), "{e}");
        let after = store.name_table().await.unwrap();
        assert_eq!(after.len(), before.len() + 1);
        let decoded = encoded.decode(&after).unwrap();
        assert_eq!(
            decoded.records(),
            store.read(&snap, 2).await.unwrap().unwrap().records()
        );
    })
    .unwrap();
}
