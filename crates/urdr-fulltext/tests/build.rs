//! A full-text build (`FullTextIndex::build`) makes the same index as
//! adding each document by itself: every query finds the same units with
//! the same scores, also when the build writes its postings in many
//! batches, after documents are removed again, and after packing; and
//! a build on several threads makes the same index as one on one thread.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;
use std::sync::Arc;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_fulltext::{FtQuery, FullTextDef, FullTextHandle, FullTextIndex};
use urdr_index::PathIndex;
use urdr_index::pipeline::BuildDoc;
use urdr_nodestore::{NodeStore, StoredDocument};
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;

const WORDS: [&str; 6] = ["pes", "kočka", "dom", "us", "věc", "a"];

/// A document: its units, each a list of words.
type Doc = Vec<Vec<u8>>;

fn xml(units: &Doc) -> String {
    let mut out = String::from("<r>");
    for u in units {
        out.push_str("<e>");
        for w in u {
            out.push_str(WORDS[usize::from(*w)]);
            out.push(' ');
        }
        out.push_str("</e><x>pes</x>");
    }
    out.push_str("</r>");
    out
}

fn queries() -> Vec<FtQuery> {
    let w = |s: &str| FtQuery::Words(s.into());
    let mut out: Vec<FtQuery> = WORDS.iter().map(|s| w(s)).collect();
    out.extend([
        w("pes kocka"),
        w("a a"),
        w("dom us vec"),
        FtQuery::Prefix("p".into()),
        FtQuery::And(vec![w("pes"), FtQuery::Not(Box::new(w("us")))]),
        FtQuery::Or(vec![w("dom"), w("a")]),
    ]);
    out
}

fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity: 256,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 1024 * 1024,
        },
    }
}

/// Whether both indexes give the same hits, with the same scores, and the
/// same totals; returns how many hits there were.
async fn same(
    db: &Database<SimFs>,
    ft: &FullTextIndex<SimFs>,
    a: &FullTextHandle,
    b: &FullTextHandle,
    when: &str,
) -> Result<usize, TestCaseError> {
    let mut n = 0;
    let s = db.snapshot();
    prop_assert_eq!(
        ft.totals(&s, a).await.unwrap(),
        ft.totals(&s, b).await.unwrap(),
        "totals {}",
        when
    );
    for q in queries() {
        let mut found = Vec::new();
        for h in [a, b] {
            let hits = ft.search(&s, h, &q, usize::MAX).await.unwrap();
            found.push(
                hits.into_iter()
                    .map(|h| (h.doc, h.label, h.score))
                    .collect::<Vec<_>>(),
            );
        }
        prop_assert_eq!(&found[0], &found[1], "{:?} {}", q, when);
        n += found[0].len();
    }
    Ok(n)
}

async fn pack(db: &Database<SimFs>, ft: &FullTextIndex<SimFs>, h: &FullTextHandle) {
    let mut from = Vec::new();
    loop {
        let t = db.begin().await.unwrap();
        let next = ft.pack(&t, h, &from, 3).await.unwrap();
        t.commit().await.unwrap();
        match next {
            Some(k) => from = k,
            None => break,
        }
    }
}

fn run(docs: &[Doc], removed: &[bool], memory: usize) -> Result<(), TestCaseError> {
    let sim = Sim::new(1);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"fulltext-build-t", config())
                .await
                .unwrap();
            let nodes = NodeStore::open(&db).await.unwrap();
            let paths = PathIndex::open(&db).await.unwrap();
            let ft = FullTextIndex::open(&db).await.unwrap();
            let alone = FullTextHandle::new(1, FullTextDef::elements("e")).unwrap();
            let built = FullTextHandle::new(2, FullTextDef::elements("e")).unwrap();
            let threaded = FullTextHandle::new(3, FullTextDef::elements("e")).unwrap();
            let t = db.begin().await.unwrap();
            let mut stored: Vec<Arc<StoredDocument>> = Vec::new();
            for (i, units) in docs.iter().enumerate() {
                let (_, doc) = nodes
                    .store_xml_doc(&t, i as u64 + 1, xml(units).as_bytes())
                    .await
                    .unwrap();
                paths.add(&t, &doc).await.unwrap();
                stored.push(Arc::new(doc));
            }
            // One index document by document, last first; the others built at
            // once, in ID order, on one thread and on several.
            for doc in stored.iter().rev() {
                ft.add(&t, &alone, &paths, doc).await.unwrap();
            }
            // The threaded build gets the documents as stored, for its
            // helpers to decode.
            let names = nodes.name_table().await.unwrap();
            for (h, threads) in [(&built, 1), (&threaded, 4)] {
                let mut build = ft.build(h, memory).threads(threads);
                for (i, doc) in stored.iter().enumerate() {
                    let doc = if threads == 1 {
                        BuildDoc::from(Arc::clone(doc))
                    } else {
                        let id = i as u64 + 1;
                        let encoded = nodes.read_encoded(t.snapshot(), id).await.unwrap();
                        BuildDoc::Encoded(encoded.unwrap(), names.clone())
                    };
                    build.add(&t, &paths, doc).await.unwrap();
                }
                build.finish(&t).await.unwrap();
            }
            t.commit().await.unwrap();
            let found = same(&db, &ft, &alone, &built, "after the build").await?;
            same(&db, &ft, &built, &threaded, "after the threaded build").await?;
            // Every word is searched for, so any unit with words is found.
            prop_assert_eq!(found > 0, docs.iter().flatten().any(|u| !u.is_empty()));

            let t = db.begin().await.unwrap();
            for (doc, _) in stored.iter().zip(removed).filter(|(_, r)| **r) {
                ft.remove(&t, &alone, &paths, doc).await.unwrap();
                ft.remove(&t, &built, &paths, doc).await.unwrap();
                ft.remove(&t, &threaded, &paths, doc).await.unwrap();
            }
            t.commit().await.unwrap();
            same(&db, &ft, &alone, &built, "after removing").await?;
            same(&db, &ft, &built, &threaded, "after removing").await?;

            pack(&db, &ft, &alone).await;
            pack(&db, &ft, &built).await;
            pack(&db, &ft, &threaded).await;
            same(&db, &ft, &alone, &built, "after packing").await?;
            same(&db, &ft, &built, &threaded, "after packing")
                .await
                .map(drop)
        })
        .unwrap()
}

fn doc() -> impl Strategy<Value = Doc> {
    let unit = prop_oneof![
        8 => proptest::collection::vec(0..WORDS.len() as u8, 0..8),
        // Long enough for a term's positions to fill several pieces.
        1 => proptest::collection::vec(0..WORDS.len() as u8, 100..300),
    ];
    proptest::collection::vec(unit, 0..6)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn a_build_makes_the_same_index_as_adding_each_document(
        docs in proptest::collection::vec(doc(), 1..7),
        removed in proptest::collection::vec(any::<bool>(), 7),
        // From a batch per document to one for all.
        memory in prop_oneof![Just(1usize), 1..2000usize, Just(usize::MAX)],
    ) {
        run(&docs, &removed, memory)?;
    }
}

#[test]
fn a_build_takes_documents_in_id_order_only() {
    let sim = Sim::new(1);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"fulltext-build-t", config())
                .await
                .unwrap();
            let nodes = NodeStore::open(&db).await.unwrap();
            let paths = PathIndex::open(&db).await.unwrap();
            let ft = FullTextIndex::open(&db).await.unwrap();
            let h = FullTextHandle::new(1, FullTextDef::elements("e")).unwrap();
            let t = db.begin().await.unwrap();
            let mut build = ft.build(&h, usize::MAX);
            for id in [2, 1] {
                let (_, doc) = nodes
                    .store_xml_doc(&t, id, b"<r><e>pes</e></r>")
                    .await
                    .unwrap();
                paths.add(&t, &doc).await.unwrap();
                let added = build.add(&t, &paths, Arc::new(doc)).await;
                assert_eq!(added.is_ok(), id == 2);
            }
            t.abort().await.unwrap();
        })
        .unwrap();
}

/// The trace of every disk operation of storing `docs` documents and then
/// building an index over them, read back from storage, on `threads`
/// threads, in a fresh simulation with a small page cache.
fn build_trace(docs: u64, threads: usize) -> u64 {
    let sim = Sim::new(7);
    let fs = sim.fs();
    let handle = sim.handle();
    handle
        .block_on(async {
            let mut config = config();
            // Pages leave the cache during the build, so when documents are
            // read and records written shows in the disk operations.
            config.buffer.capacity = 24;
            let db = Database::create(&fs, Path::new("/db"), *b"fulltext-build-t", config)
                .await
                .unwrap();
            let nodes = NodeStore::open(&db).await.unwrap();
            let paths = PathIndex::open(&db).await.unwrap();
            let ft = FullTextIndex::open(&db).await.unwrap();
            let h = FullTextHandle::new(1, FullTextDef::elements("e")).unwrap();
            let t = db.begin().await.unwrap();
            let mut seed = 1u32;
            for id in 1..=docs {
                let units: Doc = (0..12)
                    .map(|_| {
                        (0..20)
                            .map(|_| {
                                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                                ((seed >> 16) % WORDS.len() as u32) as u8
                            })
                            .collect()
                    })
                    .collect();
                let (_, doc) = nodes
                    .store_xml_doc(&t, id, xml(&units).as_bytes())
                    .await
                    .unwrap();
                paths.add(&t, &doc).await.unwrap();
            }
            t.commit().await.unwrap();
            let t = db.begin().await.unwrap();
            let s = t.snapshot().clone();
            let names = nodes.name_table().await.unwrap();
            let mut build = ft.build(&h, 4096).threads(threads);
            for id in 1..=docs {
                let doc = nodes.read_encoded(&s, id).await.unwrap().unwrap();
                build
                    .add(&t, &paths, BuildDoc::Encoded(doc, names.clone()))
                    .await
                    .unwrap();
            }
            build.finish(&t).await.unwrap();
            t.commit().await.unwrap();
        })
        .unwrap();
    handle.trace_hash()
}

/// However many threads a build uses and however fast they are, the
/// database sees the same reads and writes in the same order, so a
/// simulated run replays exactly.
#[test]
fn a_build_does_the_same_disk_operations_on_any_number_of_threads() {
    let one = build_trace(120, 1);
    for threads in [1, 2, 4, 8] {
        assert_eq!(build_trace(120, threads), one, "{threads} threads");
    }
}
