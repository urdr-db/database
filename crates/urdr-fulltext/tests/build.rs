//! A full-text build (`FullTextIndex::build`) makes the same index as
//! adding each document by itself: every query finds the same units with
//! the same scores, also when the build writes its postings in many
//! batches, after documents are removed again, and after packing.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_fulltext::{FtQuery, FullTextDef, FullTextHandle, FullTextIndex};
use urdr_index::PathIndex;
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
            let t = db.begin().await.unwrap();
            let mut stored: Vec<StoredDocument> = Vec::new();
            for (i, units) in docs.iter().enumerate() {
                let (_, doc) = nodes
                    .store_xml_doc(&t, i as u64 + 1, xml(units).as_bytes())
                    .await
                    .unwrap();
                paths.add(&t, &doc).await.unwrap();
                stored.push(doc);
            }
            // One index document by document, last first; the other built at
            // once, in ID order.
            for doc in stored.iter().rev() {
                ft.add(&t, &alone, &paths, doc).await.unwrap();
            }
            let mut build = ft.build(&built, memory);
            for doc in &stored {
                build.add(&t, &paths, doc).await.unwrap();
            }
            build.finish(&t).await.unwrap();
            t.commit().await.unwrap();
            let found = same(&db, &ft, &alone, &built, "after the build").await?;
            // Every word is searched for, so any unit with words is found.
            prop_assert_eq!(found > 0, docs.iter().flatten().any(|u| !u.is_empty()));

            let t = db.begin().await.unwrap();
            for (doc, _) in stored.iter().zip(removed).filter(|(_, r)| **r) {
                ft.remove(&t, &alone, &paths, doc).await.unwrap();
                ft.remove(&t, &built, &paths, doc).await.unwrap();
            }
            t.commit().await.unwrap();
            same(&db, &ft, &alone, &built, "after removing").await?;

            pack(&db, &ft, &alone).await;
            pack(&db, &ft, &built).await;
            same(&db, &ft, &alone, &built, "after packing")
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
                let added = build.add(&t, &paths, &doc).await;
                assert_eq!(added.is_ok(), id == 2);
            }
            t.abort().await.unwrap();
        })
        .unwrap();
}
