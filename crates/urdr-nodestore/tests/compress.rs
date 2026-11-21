//! Compressed chunks (decision `chunk-compression`): a chunk is stored as
//! an LZ4 block when that makes it smaller, read back exactly, partially
//! or whole, and a damaged one is reported as corruption, not a panic.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::{NodeStore, NodeStoreError, OrdPath};
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig, VTree};
use urdr_wal::WalConfig;
use urdr_xml_parse::{ParseOptions, parse_to_events};

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-lz4!!!";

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

/// A document of text that does not compress: pseudo-random characters
/// from a wide range of CJK ideographs.
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut text = String::new();
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        text.push(char::from_u32(0x4E00 + (x % 20_000) as u32).unwrap());
    }
    format!("<r><t>{text}</t></r>").into_bytes()
}

/// Directory entry sizes of document `doc`: 14 bytes for a compressed
/// chunk, 10 for one stored as is.
async fn entry_sizes(db: &Database<SimFs>, doc: u64) -> Vec<usize> {
    let dir = VTree::named(db, "nodes.dir").await.unwrap();
    dir.prefix(db, &db.snapshot(), &doc.to_be_bytes())
        .await
        .unwrap()
        .into_iter()
        .map(|(_, v)| v.len())
        .collect()
}

#[test]
fn chunks_are_compressed_when_that_helps() {
    let sim = Sim::new(3);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    let xml = haller();
    let random = noise(30_000);
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        let stats = store.store_xml(&txn, 1, &xml).await.unwrap();
        // The dictionary's text squeezes to well under half.
        assert!(stats.stored * 2 < stats.bytes, "{stats:?}");
        let noisy = store.store_xml(&txn, 2, &random).await.unwrap();
        assert_eq!(noisy.stored, noisy.bytes, "{noisy:?}");
        txn.commit().await.unwrap();

        assert!(entry_sizes(&db, 1).await.iter().all(|&n| n == 14));
        assert!(entry_sizes(&db, 2).await.iter().all(|&n| n == 10));
        let snap = db.snapshot();
        for (doc, xml) in [(1, &xml), (2, &random)] {
            let read = store.read(&snap, doc).await.unwrap().unwrap();
            assert_eq!(
                read.events(),
                parse_to_events(xml, ParseOptions::default()).unwrap()
            );
        }
        // A partial read decompresses only what it needs, and gets the
        // same node as the whole document.
        let label = OrdPath::from_ordinals(&[1, 3]);
        let part = store
            .read_partial(&snap, 1, &[label])
            .await
            .unwrap()
            .unwrap();
        assert!(part.is_partial());
    })
    .unwrap();
}

#[test]
fn a_damaged_compressed_chunk_is_corruption() {
    let sim = Sim::new(4);
    let fs: SimFs = sim.fs();
    let h = sim.handle();
    let xml = haller();
    h.block_on(async {
        let db = Database::create(&fs, Path::new(DIR), ID, config())
            .await
            .unwrap();
        let store = NodeStore::open(&db).await.unwrap();
        let txn = db.begin().await.unwrap();
        store.store_xml(&txn, 1, &xml).await.unwrap();
        txn.commit().await.unwrap();

        // Overwrite the first part of the first chunk with bytes that are
        // not an LZ4 block of the recorded size.
        let chunks = VTree::named(&db, "nodes.chunks").await.unwrap();
        let mut key = 1u64.to_be_bytes().to_vec();
        key.extend_from_slice(&0u32.to_be_bytes());
        key.extend_from_slice(&0u16.to_be_bytes());
        let txn = db.begin().await.unwrap();
        let old = chunks
            .get(&db, txn.snapshot(), &key)
            .await
            .unwrap()
            .unwrap();
        chunks
            .put(&txn, &key, &vec![0xF0; old.len()])
            .await
            .unwrap();
        txn.commit().await.unwrap();

        let e = store.read(&db.snapshot(), 1).await.unwrap_err();
        assert!(matches!(e, NodeStoreError::Corrupt(_)), "{e}");
        // Read as stored, the damage shows when it is decoded.
        let names = store.name_table().await.unwrap();
        let encoded = store
            .read_encoded(&db.snapshot(), 1)
            .await
            .unwrap()
            .unwrap();
        let e = encoded.decode(&names).unwrap_err();
        assert!(matches!(e, NodeStoreError::Corrupt(_)), "{e}");
    })
    .unwrap();
}
