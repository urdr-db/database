//! Searching through the index finds what searching the units directly
//! finds (`FullTextHandle::search_units`), with the same scores and in the
//! same order: phrases of common and rare words, a word twice in a phrase,
//! with postings in documents' own records, in shared records after
//! packing, and in both after more documents come and some go; and units
//! long enough for a word's positions to fill several pieces; pairs of
//! common words, alone and within NEAR; and, in a Czech index with
//! lemmas, searches by lemma (FT-07).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_fulltext::{FtQuery, FullTextDef, FullTextHandle, FullTextIndex, Language, UnitText};
use urdr_index::PathIndex;
use urdr_nodestore::{NodeStore, OrdPath, StoredDocument};
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;

/// Common words first: a document draws them most often.
const WORDS: [&str; 5] = ["a", "i", "pes", "les", "ves"];
/// The words of the index with lemmas: `nebi` and `nebesa` are forms of
/// `nebe`, `psa` of `pes`.
const LEMMA_WORDS: [&str; 5] = ["a", "nebi", "pes", "psa", "nebesa"];

/// A document: its units, each a list of words.
type Doc = Vec<Vec<u8>>;

fn xml(units: &Doc, words: &[&str]) -> String {
    let mut out = String::from("<r>");
    for u in units {
        out.push_str("<e>");
        for w in u {
            out.push_str(words[usize::from(*w)]);
            out.push(' ');
        }
        out.push_str("</e><x>a i</x>");
    }
    out.push_str("</r>");
    out
}

fn queries(lemmas: bool) -> Vec<FtQuery> {
    let mut out = Vec::new();
    let words = if lemmas { LEMMA_WORDS } else { WORDS };
    for a in words {
        out.push(FtQuery::Words(a.into()));
        for b in words {
            out.push(FtQuery::Words(format!("{a} {b}")));
        }
    }
    if lemmas {
        for a in words.into_iter().chain(["nebe"]) {
            out.push(FtQuery::Lemma(a.into()));
            for b in words {
                out.push(FtQuery::Lemma(format!("{a} {b}")));
            }
        }
        out.push(FtQuery::Lemma("nebe a pes a nebe".into()));
    } else {
        for q in ["a i a", "pes a i", "a a a", "i les ves", "a nic"] {
            out.push(FtQuery::Words(q.into()));
        }
    }
    // Pairs of common words within NEAR, whose matches span both words.
    for (a, b, ordered) in [
        ("a i", "pes", true),
        ("pes", "i a", true),
        ("a a", "les", false),
    ] {
        out.push(FtQuery::Near {
            parts: vec![FtQuery::Words(a.into()), FtQuery::Words(b.into())],
            distance: 1,
            ordered,
        });
    }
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

async fn pack(db: &Database<SimFs>, ft: &FullTextIndex<SimFs>, h: &FullTextHandle) {
    let mut from = Vec::new();
    loop {
        let t = db.begin().await.unwrap();
        let next = ft.pack(&t, h, &from, 2).await.unwrap();
        t.commit().await.unwrap();
        match next {
            Some(k) => from = k,
            None => break,
        }
    }
}

/// Whether every query finds the same hits through the index as in the
/// units of `docs` (in document ID order).
async fn same(
    db: &Database<SimFs>,
    ft: &FullTextIndex<SimFs>,
    paths: &PathIndex<SimFs>,
    h: &FullTextHandle,
    docs: &[&StoredDocument],
    when: &str,
) -> Result<(), TestCaseError> {
    let mut units: Vec<UnitText> = Vec::new();
    let mut names: Vec<(u64, OrdPath)> = Vec::new();
    for doc in docs {
        for label in paths.nodes_matching(doc, &h.def().units).await.unwrap() {
            units.push(h.read(doc, doc.find(&label).unwrap()));
            names.push((doc.doc_id(), label));
        }
    }
    let s = db.snapshot();
    for q in queries(h.def().lemmas) {
        let got: Vec<(u64, OrdPath, f64)> = ft
            .search(&s, h, &q, usize::MAX)
            .await
            .unwrap()
            .into_iter()
            .map(|hit| (hit.doc, hit.label, hit.score))
            .collect();
        let want: Vec<(u64, OrdPath, f64)> = h
            .search_units(&units, &q)
            .unwrap()
            .into_iter()
            .map(|(i, score)| (names[i].0, names[i].1.clone(), score))
            .collect();
        prop_assert_eq!(got, want, "{:?} {}", q, when);
    }
    Ok(())
}

fn run(first: &[Doc], later: &[Doc], removed: &[bool], lemmas: bool) -> Result<(), TestCaseError> {
    let sim = Sim::new(1);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"fulltext-phrases", config())
                .await
                .unwrap();
            let nodes = NodeStore::open(&db).await.unwrap();
            let paths = PathIndex::open(&db).await.unwrap();
            let ft = FullTextIndex::open(&db).await.unwrap();
            let mut def = FullTextDef::elements("e");
            let mut words = WORDS;
            if lemmas {
                def.language = Language::Czech;
                def.lemmas = true;
                words = LEMMA_WORDS;
            }
            let h = FullTextHandle::new(1, def).unwrap();
            let mut stored: Vec<StoredDocument> = Vec::new();
            let store = async |docs: &[Doc], stored: &mut Vec<StoredDocument>| {
                let t = db.begin().await.unwrap();
                for units in docs {
                    let id = stored.len() as u64 + 1;
                    let (_, doc) = nodes
                        .store_xml_doc(&t, id, xml(units, &words).as_bytes())
                        .await
                        .unwrap();
                    paths.add(&t, &doc).await.unwrap();
                    ft.add(&t, &h, &paths, &doc).await.unwrap();
                    stored.push(doc);
                }
                t.commit().await.unwrap();
            };
            store(first, &mut stored).await;
            let all: Vec<&StoredDocument> = stored.iter().collect();
            same(&db, &ft, &paths, &h, &all, "in own records").await?;
            pack(&db, &ft, &h).await;
            same(&db, &ft, &paths, &h, &all, "in shared records").await?;

            store(later, &mut stored).await;
            let t = db.begin().await.unwrap();
            for (doc, _) in stored.iter().zip(removed).filter(|(_, r)| **r) {
                ft.remove(&t, &h, &paths, doc).await.unwrap();
            }
            t.commit().await.unwrap();
            let kept: Vec<&StoredDocument> = stored
                .iter()
                .enumerate()
                .filter(|(i, _)| !removed.get(*i).copied().unwrap_or(false))
                .map(|(_, d)| d)
                .collect();
            same(&db, &ft, &paths, &h, &kept, "in both").await
        })
        .unwrap()
}

fn doc() -> impl Strategy<Value = Doc> {
    // `a` and `i` are drawn far more often than the rest.
    let word = prop_oneof![4 => 0u8..2, 1 => 0..WORDS.len() as u8];
    let unit = prop_oneof![
        8 => proptest::collection::vec(word.clone(), 0..10),
        // Long enough for a word's positions to fill several pieces.
        1 => proptest::collection::vec(word, 100..300),
    ];
    proptest::collection::vec(unit, 0..6)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]
    #[test]
    fn index_searches_find_what_searching_the_units_finds(
        first in proptest::collection::vec(doc(), 1..8),
        later in proptest::collection::vec(doc(), 0..5),
        removed in proptest::collection::vec(any::<bool>(), 13),
    ) {
        run(&first, &later, &removed, false)?;
    }

    #[test]
    fn index_searches_by_lemma_find_what_searching_the_units_finds(
        first in proptest::collection::vec(doc(), 1..8),
        later in proptest::collection::vec(doc(), 0..5),
        removed in proptest::collection::vec(any::<bool>(), 13),
    ) {
        run(&first, &later, &removed, true)?;
    }
}
