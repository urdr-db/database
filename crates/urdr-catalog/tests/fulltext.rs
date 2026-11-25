//! FT-02: full-text search results equal a brute-force scan of the data
//! after random loads, replacements, deletes and aborts, for the current
//! snapshot and for older ones; the index survives a crash, is rebuilt
//! when its versions change, and ranks with BM25.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_catalog::{Catalog, CatalogError, CollectionSettings};
use urdr_fulltext::{FtQuery, FullTextDef, FullTextHandle, UnitText, snippet};
use urdr_index::IndexError;
use urdr_nodestore::OrdPath;
use urdr_sim::{Sim, SimFs};
use urdr_txn::{Database, DbConfig, Snapshot, SystemClock, VTree};
use urdr_wal::WalConfig;
use urdr_xdm::{NodeKind, TreeSource};

const WORDS: [&str; 8] = ["pes", "Pes", "kočka", "kocka", "caelum", "dom", "us", "věc"];

/// One piece of a unit's text.
#[derive(Debug, Clone)]
enum Piece {
    /// A plain word.
    Word(u8),
    /// `a<hi>b</hi>`: one word, joined by an inline element.
    Joined(u8, u8),
    /// `a<b>b</b>`: two words, broken by an element that is not inline.
    Broken(u8, u8),
    /// `<s xml:lang='la'>w</s>`: a Latin word.
    Latin(u8),
}

fn piece() -> impl Strategy<Value = Piece> {
    let w = || 0u8..WORDS.len() as u8;
    prop_oneof![
        4 => w().prop_map(Piece::Word),
        1 => (w(), w()).prop_map(|(a, b)| Piece::Joined(a, b)),
        1 => (w(), w()).prop_map(|(a, b)| Piece::Broken(a, b)),
        1 => w().prop_map(Piece::Latin),
    ]
}

type Unit = Vec<Piece>;

fn xml(units: &[Unit]) -> String {
    let mut out = String::from("<r>");
    for u in units {
        out.push_str("<e>");
        for p in u {
            let w = |i: &u8| WORDS[*i as usize];
            match p {
                Piece::Word(a) => out.push_str(w(a)),
                Piece::Joined(a, b) => out.push_str(&format!("{}<hi>{}</hi>", w(a), w(b))),
                Piece::Broken(a, b) => out.push_str(&format!("{}<b>{}</b>", w(a), w(b))),
                Piece::Latin(a) => out.push_str(&format!("<s xml:lang='la'>{}</s>", w(a))),
            }
            out.push(' ');
        }
        out.push_str("</e>");
    }
    out.push_str("</r>");
    out
}

/// The search form of a word of the model's vocabulary.
fn fold(w: &str) -> String {
    w.to_lowercase().replace('č', "c").replace('ě', "e")
}

/// The search form in Latin text: of the medieval rules, only `ae` → `e`
/// and `v` → `u` touch this vocabulary.
fn latin(w: &str) -> String {
    fold(w).replace("ae", "e").replace('v', "u")
}

/// The terms of a unit, in order.
fn terms(u: &Unit) -> Vec<String> {
    let w = |i: &u8| WORDS[*i as usize];
    let mut out = Vec::new();
    for p in u {
        match p {
            Piece::Word(a) => out.push(fold(w(a))),
            Piece::Joined(a, b) => out.push(fold(&format!("{}{}", w(a), w(b)))),
            Piece::Broken(a, b) => {
                out.push(fold(w(a)));
                out.push(fold(w(b)));
            }
            Piece::Latin(a) => out.push(latin(w(a))),
        }
    }
    out
}

/// Whether unit `t` matches `q`, by brute force: a word or phrase in any
/// language's search form, a prefix likewise.
fn matches(t: &[String], q: &FtQuery) -> bool {
    match q {
        // Without lemmas in the index, a lemma search finds the words'
        // own forms.
        FtQuery::Words(text) | FtQuery::Lemma(text) => {
            let words: Vec<&str> = text.split_whitespace().collect();
            [fold, latin].iter().any(|f| {
                let seq: Vec<String> = words.iter().map(|w| f(w)).collect();
                t.windows(seq.len()).any(|w| w == seq.as_slice())
            })
        }
        FtQuery::Prefix(p) => [fold(p), latin(p)]
            .iter()
            .any(|p| t.iter().any(|x| x.starts_with(p.as_str()))),
        FtQuery::And(qs) => qs.iter().all(|q| match q {
            FtQuery::Not(inner) => !matches(t, inner),
            q => matches(t, q),
        }),
        FtQuery::Or(qs) => qs.iter().any(|q| matches(t, q)),
        FtQuery::Not(_) => unreachable!(),
        FtQuery::Wildcard(_) | FtQuery::Fuzzy(..) => !spans(t, q).is_empty(),
        FtQuery::Near {
            parts,
            distance,
            ordered,
        } => {
            let lists: Vec<Vec<(usize, usize)>> = parts.iter().map(|p| spans(t, p)).collect();
            near(&lists, *distance as usize, *ordered)
        }
    }
}

/// A wildcard pattern's match, naively.
fn wild(p: &[char], t: &[char]) -> bool {
    match p.split_first() {
        None => t.is_empty(),
        Some(('*', rest)) => (0..=t.len()).any(|i| wild(rest, &t[i..])),
        Some(('?', rest)) => !t.is_empty() && wild(rest, &t[1..]),
        Some((c, rest)) => t.first() == Some(c) && wild(rest, &t[1..]),
    }
}

fn edits(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            cur[j] = (prev[j - 1] + usize::from(a[i - 1] != b[j - 1]))
                .min(prev[j] + 1)
                .min(cur[j - 1] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The first and last positions of each match of a word-like query in
/// unit `t`, by brute force.
fn spans(t: &[String], q: &FtQuery) -> Vec<(usize, usize)> {
    let forms = [fold, latin];
    let mut out = BTreeSet::new();
    match q {
        FtQuery::Words(text) | FtQuery::Lemma(text) => {
            let words: Vec<&str> = text.split_whitespace().collect();
            for f in forms {
                let seq: Vec<String> = words.iter().map(|w| f(w)).collect();
                for (i, w) in t.windows(seq.len()).enumerate() {
                    if w == seq.as_slice() {
                        out.insert((i, i + seq.len() - 1));
                    }
                }
            }
        }
        FtQuery::Prefix(p) => {
            for f in forms {
                for (i, x) in t.iter().enumerate() {
                    if x.starts_with(f(p).as_str()) {
                        out.insert((i, i));
                    }
                }
            }
        }
        FtQuery::Wildcard(p) => {
            for f in forms {
                let mut pat = String::new();
                for piece in p.split_inclusive(['?', '*']) {
                    let (body, w) = match piece.strip_suffix(['?', '*']) {
                        Some(b) => (b, &piece[b.len()..]),
                        None => (piece, ""),
                    };
                    pat.push_str(&f(body));
                    pat.push_str(w);
                }
                let pat: Vec<char> = pat.chars().collect();
                for (i, x) in t.iter().enumerate() {
                    if wild(&pat, &x.chars().collect::<Vec<_>>()) {
                        out.insert((i, i));
                    }
                }
            }
        }
        FtQuery::Fuzzy(w, e) => {
            for f in forms {
                let w = f(w);
                let e = e.map_or_else(
                    || match w.chars().count() {
                        0..=2 => 0,
                        3..=5 => 1,
                        _ => 2,
                    },
                    usize::from,
                );
                for (i, x) in t.iter().enumerate() {
                    if edits(x, &w) <= e {
                        out.insert((i, i));
                    }
                }
            }
        }
        FtQuery::Or(qs) => {
            for q in qs {
                out.extend(spans(t, q));
            }
        }
        _ => unreachable!(),
    }
    out.into_iter().collect()
}

/// Whether one match of each part can be picked so that, in the order
/// given (or any order), each starts after the one before ends with at
/// most `distance` words between.
fn near(lists: &[Vec<(usize, usize)>], distance: usize, ordered: bool) -> bool {
    fn go(lists: &[&Vec<(usize, usize)>], end: Option<usize>, distance: usize) -> bool {
        let Some((first, rest)) = lists.split_first() else {
            return true;
        };
        first.iter().any(|&(s, e)| {
            end.is_none_or(|end| s > end && s - end - 1 <= distance) && go(rest, Some(e), distance)
        })
    }
    let mut order: Vec<&Vec<(usize, usize)>> = lists.iter().collect();
    if ordered {
        return go(&order, None, distance);
    }
    // Every order, by trying each part first.
    fn perms<'a>(
        rest: &mut Vec<&'a Vec<(usize, usize)>>,
        done: &mut Vec<&'a Vec<(usize, usize)>>,
        distance: usize,
    ) -> bool {
        if rest.is_empty() {
            return go(done, None, distance);
        }
        for i in 0..rest.len() {
            let x = rest.remove(i);
            done.push(x);
            let ok = perms(rest, done, distance);
            done.pop();
            rest.insert(i, x);
            if ok {
                return true;
            }
        }
        false
    }
    perms(&mut order, &mut Vec::new(), distance)
}

fn queries() -> Vec<FtQuery> {
    let w = |s: &str| FtQuery::Words(s.into());
    let p = |s: &str| FtQuery::Prefix(s.into());
    vec![
        w("pes"),
        w("PES"),
        w("kočka"),
        w("caelum"),
        w("celum"),
        w("pesus"),
        w("věc"),
        w("dom us"),
        w("pes kocka"),
        w("caelum caelum"),
        p("pe"),
        p("k"),
        p("ca"),
        p("ce"),
        p("Dom"),
        FtQuery::And(vec![w("pes"), FtQuery::Not(Box::new(w("us")))]),
        FtQuery::And(vec![w("pes"), w("kocka")]),
        FtQuery::Or(vec![w("dom"), p("ve")]),
        FtQuery::And(vec![
            FtQuery::Or(vec![w("us"), w("vec")]),
            FtQuery::Not(Box::new(p("c"))),
        ]),
        FtQuery::Lemma("pes kocka".into()),
        // FT-04: wildcards, fuzzy words and proximity.
        FtQuery::Wildcard("p?s".into()),
        FtQuery::Wildcard("*us".into()),
        FtQuery::Wildcard("K*a".into()),
        FtQuery::Wildcard("c?elum".into()),
        FtQuery::Wildcard("*".into()),
        FtQuery::Fuzzy("pas".into(), Some(1)),
        FtQuery::Fuzzy("kocky".into(), None),
        FtQuery::Fuzzy("domus".into(), Some(2)),
        FtQuery::Fuzzy("celum".into(), Some(0)),
        FtQuery::Near {
            parts: vec![w("pes"), w("kocka")],
            distance: 1,
            ordered: true,
        },
        FtQuery::Near {
            parts: vec![w("pes"), w("kocka")],
            distance: 2,
            ordered: false,
        },
        FtQuery::Near {
            parts: vec![
                w("dom us"),
                p("k"),
                FtQuery::Or(vec![w("vec"), FtQuery::Fuzzy("celum".into(), None)]),
            ],
            distance: 3,
            ordered: false,
        },
        FtQuery::Near {
            parts: vec![w("pes"), w("pes")],
            distance: 0,
            ordered: true,
        },
    ]
}

#[derive(Debug, Clone)]
enum Op {
    Store(u8, Vec<Unit>, bool),
    Delete(u8, bool),
    /// Declare the index now (once), on whatever is stored.
    Declare,
    /// Pack the postings into shared records, as before compacting.
    Pack,
}

fn op() -> impl Strategy<Value = Op> {
    let unit = proptest::collection::vec(piece(), 0..5);
    prop_oneof![
        4 => (0u8..4, proptest::collection::vec(unit, 0..5), proptest::bool::weighted(0.2))
            .prop_map(|(d, us, a)| Op::Store(d, us, a)),
        1 => (0u8..4, proptest::bool::weighted(0.2)).prop_map(|(d, a)| Op::Delete(d, a)),
        2 => Just(Op::Declare),
        2 => Just(Op::Pack),
    ]
}

type Model = BTreeMap<u8, Vec<Unit>>;

/// Every unit of the model as `(doc, label)`, with its terms and its text
/// as `index` reads it.
async fn units(
    cat: &Catalog<SimFs>,
    s: &Snapshot,
    model: &Model,
    index: &FullTextHandle,
) -> Vec<((u64, OrdPath), Vec<String>, UnitText)> {
    let mut out = Vec::new();
    for (d, us) in model {
        let doc = cat
            .read_xml(s, "c", &format!("d{d}"))
            .await
            .unwrap()
            .unwrap();
        let root = doc.first_child(doc.root()).unwrap();
        let mut c = doc.first_child(root);
        let mut i = 0;
        while let Some(k) = c {
            if doc.kind(k) == NodeKind::Element {
                out.push((
                    (doc.doc_id(), doc.label(k).unwrap().clone()),
                    terms(&us[i]),
                    index.read(&doc, k),
                ));
                i += 1;
            }
            c = doc.next_sibling(k);
        }
        assert_eq!(i, us.len());
    }
    out
}

async fn check(cat: &Catalog<SimFs>, s: &Snapshot, model: &Model) -> Result<(), String> {
    let Some(info) = cat.fulltext_index(s, "c", "ft").await.unwrap() else {
        return Ok(());
    };
    let h = cat.fulltext_handle(&info).unwrap();
    let mut all = units(cat, s, model, &h).await;
    // In the index's order, so ties come out alike.
    all.sort_by(|a, b| a.0.cmp(&b.0));
    let texts: Vec<UnitText> = all.iter().map(|u| u.2.clone()).collect();
    let (n, words) = cat.fulltext().totals(s, &h).await.unwrap();
    if n != all.len() as u64 || words != all.iter().map(|u| u.1.len() as u64).sum::<u64>() {
        return Err(format!("totals {n} units, {words} words for {all:?}"));
    }
    for q in queries() {
        let want: BTreeSet<(u64, OrdPath)> = all
            .iter()
            .filter(|(_, t, _)| matches(t, &q))
            .map(|(u, _, _)| u.clone())
            .collect();
        let hits = cat.fulltext().search(s, &h, &q, usize::MAX).await.unwrap();
        let got: BTreeSet<(u64, OrdPath)> = hits.iter().map(|h| (h.doc, h.label.clone())).collect();
        if got.len() != hits.len() {
            return Err(format!("{q:?}: a unit came back twice"));
        }
        if got != want {
            return Err(format!("{q:?}: {got:?} != {want:?}"));
        }
        if hits.windows(2).any(|w| w[0].score < w[1].score) {
            return Err(format!("{q:?}: hits are not best first"));
        }
        // Searching the units directly gives the same hits and scores.
        let direct: Vec<((u64, OrdPath), f64)> = h
            .search_units(&texts, &q)
            .unwrap()
            .into_iter()
            .map(|(i, score)| (all[i].0.clone(), score))
            .collect();
        let indexed: Vec<((u64, OrdPath), f64)> = hits
            .iter()
            .map(|h| ((h.doc, h.label.clone()), h.score))
            .collect();
        if direct != indexed {
            return Err(format!("{q:?}: direct {direct:?} != indexed {indexed:?}"));
        }
        let top = cat.fulltext().search(s, &h, &q, 2).await.unwrap();
        if top[..] != hits[..hits.len().min(2)] {
            return Err(format!("{q:?}: the limit does not keep the best"));
        }
    }
    Ok(())
}

fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity: 128,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 1024 * 1024,
        },
    }
}

fn run(ops: Vec<Op>) -> Result<(), String> {
    let sim = Sim::new(1);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new("/db"), *b"fulltext-test-db", config())
                .await
                .unwrap();
            let cat = Catalog::open(&db, Rc::new(SystemClock)).await.unwrap();
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            t.commit().await.unwrap();
            let mut model = Model::new();
            let mut snapshots = Vec::new();
            let mut declared = false;
            for op in ops.into_iter().chain([Op::Declare]) {
                if let Op::Pack = op {
                    cat.pack_fulltext().await.unwrap();
                    let s = db.snapshot();
                    check(&cat, &s, &model).await?;
                    snapshots.push((s, model.clone()));
                    continue;
                }
                let t = db.begin().await.unwrap();
                let mut next = model.clone();
                let abort = match op {
                    Op::Store(d, us, abort) => {
                        cat.store_xml(&t, "c", &format!("d{d}"), xml(&us).as_bytes())
                            .await
                            .unwrap();
                        next.insert(d, us);
                        abort
                    }
                    Op::Delete(d, abort) => {
                        if next.remove(&d).is_some() {
                            cat.delete_document(&t, "c", &format!("d{d}"))
                                .await
                                .unwrap();
                        }
                        abort
                    }
                    Op::Declare if !declared => {
                        declared = true;
                        cat.create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
                            .await
                            .unwrap();
                        false
                    }
                    Op::Declare | Op::Pack => false,
                };
                if abort {
                    t.abort().await.unwrap();
                } else {
                    t.commit().await.unwrap();
                    model = next;
                }
                let s = db.snapshot();
                check(&cat, &s, &model).await?;
                snapshots.push((s, model.clone()));
            }
            for (s, m) in &snapshots {
                check(&cat, s, m).await?;
            }
            Ok(())
        })
        .unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]
    #[test]
    fn full_text_search_equals_a_brute_force_scan(ops in proptest::collection::vec(op(), 1..14)) {
        run(ops).map_err(TestCaseError::fail)?;
    }
}

async fn open(fs: &SimFs, create: bool) -> (Database<SimFs>, Catalog<SimFs>) {
    let db = if create {
        Database::create(fs, Path::new("/db"), *b"fulltext-test-db", config())
            .await
            .unwrap()
    } else {
        Database::open(fs, Path::new("/db"), config())
            .await
            .unwrap()
    };
    let cat = Catalog::open(&db, Rc::new(SystemClock)).await.unwrap();
    (db, cat)
}

async fn found(cat: &Catalog<SimFs>, s: &Snapshot, word: &str) -> usize {
    let info = cat.fulltext_index(s, "c", "ft").await.unwrap().unwrap();
    let h = cat.fulltext_handle(&info).unwrap();
    cat.fulltext()
        .search(s, &h, &FtQuery::Words(word.into()), usize::MAX)
        .await
        .unwrap()
        .len()
}

#[test]
fn the_index_survives_a_crash_and_is_rebuilt_when_versions_change() {
    let sim = Sim::new(5);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        cat.create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
            .await
            .unwrap();
        cat.store_xml(&t, "c", "a", b"<r><e>pes</e><e>pes kocka</e></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        // Cut off by the crash: never visible.
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", "b", b"<r><e>pes</e></r>")
            .await
            .unwrap();
        cat.delete_document(&t, "c", "a").await.unwrap();
        db.trees().flush_log().await.unwrap();
        std::mem::forget(t);
    })
    .unwrap();
    sim.crash();
    h.block_on(async {
        let (db, cat) = open(&fs, false).await;
        let s = db.snapshot();
        assert_eq!(found(&cat, &s, "pes").await, 2);
        assert_eq!(found(&cat, &s, "kocka").await, 1);
        // An index of other versions: no entries, no recorded versions.
        let t = db.begin().await.unwrap();
        let info = cat.fulltext_index(&s, "c", "ft").await.unwrap().unwrap();
        cat.fulltext().clear(&t, info.id).await.unwrap();
        VTree::named(&db, "ft.meta")
            .await
            .unwrap()
            .delete(&t, b"version")
            .await
            .unwrap();
        t.commit().await.unwrap();
        assert_eq!(found(&cat, &db.snapshot(), "pes").await, 0);
        db.checkpoint().await.unwrap();
    })
    .unwrap();
    sim.crash();
    h.block_on(async {
        let (db, cat) = open(&fs, false).await;
        let s = db.snapshot();
        assert!(cat.fulltext().is_current(&s).await.unwrap());
        assert_eq!(found(&cat, &s, "pes").await, 2);
        // Dropping the collection takes the index with it.
        let t = db.begin().await.unwrap();
        cat.drop_fulltext_index(&t, "c", "ft").await.unwrap();
        assert!(
            cat.fulltext_index(t.snapshot(), "c", "ft")
                .await
                .unwrap()
                .is_none()
        );
        t.commit().await.unwrap();
    })
    .unwrap();
}

#[test]
fn search_ranks_with_bm25_and_makes_snippets() {
    let sim = Sim::new(6);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (db, cat) = open(&fs, true).await;
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            let mut def = FullTextDef::elements("e");
            def.language = urdr_fulltext::Language::Czech;
            let info = cat.create_fulltext_index(&t, "c", "ft", def).await.unwrap();
            let long = "slovo ".repeat(40);
            let xml =
                format!("<r><e>nebe a země</e><e>nebe nebe</e><e>{long} nebe</e><e>a a a</e></r>");
            cat.store_xml(&t, "c", "d", xml.as_bytes()).await.unwrap();
            t.commit().await.unwrap();
            let s = db.snapshot();
            let h = cat.fulltext_handle(&info).unwrap();
            let search = |q: FtQuery| {
                let h = h.clone();
                let cat = &cat;
                let s = &s;
                async move { cat.fulltext().search(s, &h, &q, usize::MAX).await }
            };
            let hits = search(FtQuery::Words("nebe".into())).await.unwrap();
            assert_eq!(hits.len(), 3);
            // More occurrences rank higher, and a long unit lower.
            let labels: Vec<_> = hits.iter().map(|h| h.label.clone()).collect();
            let doc = cat.read_xml(&s, "c", "d").await.unwrap().unwrap();
            let root = doc.first_child(doc.root()).unwrap();
            let e: Vec<_> = {
                let mut v = Vec::new();
                let mut c = doc.first_child(root);
                while let Some(k) = c {
                    v.push(k);
                    c = doc.next_sibling(k);
                }
                v
            };
            let label = |i: usize| doc.label(e[i]).unwrap().clone();
            assert_eq!(labels, [label(1), label(0), label(2)]);
            // A stop word is found but does not score.
            let hits = search(FtQuery::Words("a".into())).await.unwrap();
            assert_eq!(hits.len(), 2);
            assert!(hits.iter().all(|h| h.score == 0.0));
            // A phrase with a stop word in it is exact.
            let hits = search(FtQuery::Words("nebe a zeme".into())).await.unwrap();
            assert_eq!(hits.len(), 1);
            assert!(hits[0].score > 0.0);
            // NOT alone has nothing to subtract from.
            let err = search(FtQuery::Not(Box::new(FtQuery::Words("a".into()))))
                .await
                .unwrap_err();
            assert!(matches!(err, IndexError::Definition(_)));
            // A snippet around the hit in the long unit.
            let q = FtQuery::Words("nebe".into());
            let unit = h.read(&doc, e[2]);
            let snip = snippet(&unit, &h.highlight_terms(&q), 40);
            assert!(snip.cut_before && !snip.cut_after, "{snip:?}");
            assert_eq!(snip.highlights.len(), 1);
            assert_eq!(&snip.text[snip.highlights[0].clone()], "nebe");
            // Names are checked like range indexes'.
            let t = db.begin().await.unwrap();
            let err = cat
                .create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
                .await
                .unwrap_err();
            assert!(matches!(err, CatalogError::Exists(_)));
            let err = cat
                .create_fulltext_index(&t, "c", "x", FullTextDef::new(Vec::new()))
                .await
                .unwrap_err();
            assert!(matches!(
                err,
                CatalogError::Index(IndexError::Definition(_))
            ));
            t.abort().await.unwrap();
        })
        .unwrap();
}

#[test]
fn long_postings_span_many_records() {
    let sim = Sim::new(7);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (db, cat) = open(&fs, true).await;
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            cat.create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
                .await
                .unwrap();
            // 300 small units, and one with 500 occurrences: the postings
            // of `pes` take many records, and the long unit several pieces.
            let mut xml = String::from("<r>");
            for _ in 0..300 {
                xml.push_str("<e>pes kocka</e>");
            }
            xml.push_str("<e>");
            xml.push_str(&"pes ".repeat(500));
            xml.push_str("kocka</e></r>");
            cat.store_xml(&t, "c", "d", xml.as_bytes()).await.unwrap();
            t.commit().await.unwrap();
            let s = db.snapshot();
            let info = cat.fulltext_index(&s, "c", "ft").await.unwrap().unwrap();
            let h = cat.fulltext_handle(&info).unwrap();
            let count = |s: Snapshot, q: FtQuery| {
                let h = h.clone();
                let cat = &cat;
                async move {
                    cat.fulltext()
                        .search(&s, &h, &q, usize::MAX)
                        .await
                        .unwrap()
                        .len()
                }
            };
            let w = |x: &str| FtQuery::Words(x.into());
            assert_eq!(count(s.clone(), w("pes")).await, 301);
            assert_eq!(count(s.clone(), w("pes kocka")).await, 301);
            assert_eq!(count(s.clone(), w("pes pes")).await, 1);
            assert_eq!(count(s.clone(), w("kocka pes")).await, 0);
            assert_eq!(count(s.clone(), FtQuery::Prefix("p".into())).await, 301);
            // The long unit ranks first: most occurrences.
            let hits = cat.fulltext().search(&s, &h, &w("pes"), 1).await.unwrap();
            let doc = cat.read_xml(&s, "c", "d").await.unwrap().unwrap();
            let root = doc.first_child(doc.root()).unwrap();
            let mut last = doc.first_child(root).unwrap();
            while let Some(n) = doc.next_sibling(last) {
                last = n;
            }
            assert_eq!(&hits[0].label, doc.label(last).unwrap());
            // The best n, with every unit that ties with the last of them:
            // the 300 short units score the same.
            let best = |n: usize| {
                let (s, h, cat) = (s.clone(), h.clone(), &cat);
                async move {
                    cat.fulltext()
                        .search_best(&s, &h, &w("pes"), n)
                        .await
                        .unwrap()
                }
            };
            assert!(best(0).await.is_empty());
            assert_eq!(best(1).await, hits);
            assert_eq!(best(2).await.len(), 301);
            assert_eq!(best(400).await.len(), 301);
            assert_eq!(
                best(2).await,
                cat.fulltext()
                    .search(&s, &h, &w("pes"), usize::MAX)
                    .await
                    .unwrap()
            );
            // Picked in the caller's order of documents, exactly n, ties
            // in document order; none from a document it does not place.
            let best_by = |n: usize, known: bool| {
                let (s, h, cat) = (s.clone(), h.clone(), &cat);
                async move {
                    cat.fulltext()
                        .search_best_by(&s, &h, &w("pes"), n, |_| known.then_some(()))
                        .await
                        .unwrap()
                }
            };
            assert!(best_by(0, true).await.is_empty());
            assert!(best_by(5, false).await.is_empty());
            assert_eq!(best_by(1, true).await, hits);
            let mut first = best(2).await;
            first.truncate(40);
            assert_eq!(best_by(40, true).await, first);
            assert_eq!(best_by(400, true).await.len(), 301);
            // A hit in the last unit only: its label is read past the
            // records of the 300 units before it.
            let hits = cat
                .fulltext()
                .search(&s, &h, &w("pes pes"), usize::MAX)
                .await
                .unwrap();
            assert_eq!(&hits[0].label, doc.label(last).unwrap());
            let t = db.begin().await.unwrap();
            cat.delete_document(&t, "c", "d").await.unwrap();
            t.commit().await.unwrap();
            assert_eq!(count(db.snapshot(), w("pes")).await, 0);
            assert_eq!(
                cat.fulltext().totals(&db.snapshot(), &h).await.unwrap(),
                (0, 0)
            );
            // The older snapshot still sees every unit.
            assert_eq!(count(s.clone(), w("pes")).await, 301);
        })
        .unwrap();
}

#[test]
fn packed_postings_are_found_and_removed() {
    let sim = Sim::new(8);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let (db, cat) = open(&fs, true).await;
            let t = db.begin().await.unwrap();
            cat.create_collection(&t, "c", CollectionSettings::default())
                .await
                .unwrap();
            cat.create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
                .await
                .unwrap();
            t.commit().await.unwrap();
            // Many documents with a common word, so its shared records
            // hold many documents each, and one long unit that spans
            // several records.
            for d in 0..40 {
                let t = db.begin().await.unwrap();
                let mut xml = String::from("<r>");
                for u in 0..20 {
                    xml.push_str(&format!("<e>pes w{d} u{u}</e>"));
                }
                if d == 20 {
                    xml.push_str(&format!("<e>{}</e>", "pes ".repeat(600)));
                }
                xml.push_str("</r>");
                cat.store_xml(&t, "c", &format!("d{d}"), xml.as_bytes())
                    .await
                    .unwrap();
                t.commit().await.unwrap();
            }
            let info = cat
                .fulltext_index(&db.snapshot(), "c", "ft")
                .await
                .unwrap()
                .unwrap();
            let h = cat.fulltext_handle(&info).unwrap();
            let count = |s: Snapshot, q: &str| {
                let h = h.clone();
                let cat = &cat;
                let q = FtQuery::Words(q.into());
                async move {
                    cat.fulltext()
                        .search(&s, &h, &q, usize::MAX)
                        .await
                        .unwrap()
                        .len()
                }
            };
            let before = db.snapshot();
            let ranked = cat
                .fulltext()
                .search(&before, &h, &FtQuery::Words("pes".into()), usize::MAX)
                .await
                .unwrap();
            // Pack a term at a time, in its own transaction each.
            let mut from = Vec::new();
            let mut batches = 0;
            loop {
                let t = db.begin().await.unwrap();
                let next = cat.fulltext().pack(&t, &h, &from, 1).await.unwrap();
                t.commit().await.unwrap();
                batches += 1;
                match next {
                    Some(k) => from = k,
                    None => break,
                }
            }
            assert!(batches > 40);
            let s = db.snapshot();
            // The same hits and scores, packed or not.
            let packed = cat
                .fulltext()
                .search(&s, &h, &FtQuery::Words("pes".into()), usize::MAX)
                .await
                .unwrap();
            assert_eq!(packed, ranked);
            assert_eq!(count(s.clone(), "pes pes").await, 1);
            assert_eq!(count(s.clone(), "w7").await, 20);
            // Removing packed documents rewrites the shared records.
            let t = db.begin().await.unwrap();
            cat.delete_document(&t, "c", "d20").await.unwrap();
            cat.delete_document(&t, "c", "d0").await.unwrap();
            t.commit().await.unwrap();
            let after = db.snapshot();
            assert_eq!(count(after.clone(), "pes").await, 38 * 20);
            assert_eq!(count(after.clone(), "pes pes").await, 0);
            assert_eq!(count(after.clone(), "w0").await, 0);
            assert_eq!(count(after.clone(), "w39").await, 20);
            // New documents after packing, packed again with the rest.
            let t = db.begin().await.unwrap();
            cat.store_xml(&t, "c", "d0", b"<r><e>pes w0</e></r>")
                .await
                .unwrap();
            t.commit().await.unwrap();
            cat.pack_fulltext().await.unwrap();
            assert_eq!(count(db.snapshot(), "pes").await, 38 * 20 + 1);
            assert_eq!(count(db.snapshot(), "w0").await, 1);
            // Older snapshots still see what they saw.
            assert_eq!(count(before.clone(), "pes").await, 40 * 20 + 1);
            assert_eq!(count(s, "w0").await, 20);
            // Dropping the index clears the shared records too.
            let t = db.begin().await.unwrap();
            cat.drop_fulltext_index(&t, "c", "ft").await.unwrap();
            t.commit().await.unwrap();
            let left = VTree::named(&db, "ft.shared")
                .await
                .unwrap()
                .range(&db, &db.snapshot(), &[], None)
                .await
                .unwrap();
            assert!(left.is_empty());
        })
        .unwrap();
}

/// The values of range index `r` of collection `c`, all of them.
async fn range_keys(cat: &Catalog<SimFs>, s: &Snapshot) -> usize {
    let info = cat.index(s, "c", "r").await.unwrap().unwrap();
    let h = cat.range_handle(&info).unwrap();
    cat.ranges()
        .range(
            s,
            &h,
            std::ops::Bound::Unbounded,
            std::ops::Bound::Unbounded,
            None,
        )
        .await
        .unwrap()
        .len()
}

/// A bulk import defers a collection's full-text and range indexes with
/// its value index (decision `bulk-import`): documents stored, replaced
/// and deleted meanwhile write no entries, the collection reports it, and
/// the build at the end gives the indexes a transaction would have. A
/// value index turned on or off defers the value index alone.
#[test]
fn a_bulk_import_defers_full_text_and_range_indexes_until_the_build() {
    use urdr_index::{KeyField, KeyType, NameTest, NodeTest, RangeIndexDef, Step, StepAxis};
    let sim = Sim::new(21);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        cat.create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
            .await
            .unwrap();
        let def = RangeIndexDef {
            target: vec![Step {
                axis: StepAxis::Descendant,
                kind: NodeTest::Element,
                name: NameTest::local("e"),
            }],
            fields: vec![KeyField {
                expr: ".".into(),
                ty: KeyType::String { collation: None },
            }],
        };
        cat.create_index(&t, "c", "r", def).await.unwrap();
        cat.store_xml(&t, "c", "a", b"<r><e>pes</e></r>")
            .await
            .unwrap();
        cat.store_xml(&t, "c", "b", b"<r><e>pes</e></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();

        assert!(cat.defer_value_index("c").await.unwrap());
        let s = db.snapshot();
        let c = cat.collection(&s, "c").await.unwrap().unwrap();
        assert!(c.values_deferred && c.indexes_deferred);
        drop(s);

        // Stored, replaced and deleted while deferred.
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", "d", b"<r><e>kocka</e><e>dom</e></r>")
            .await
            .unwrap();
        cat.store_xml(&t, "c", "a", b"<r><e>dom</e></r>")
            .await
            .unwrap();
        cat.delete_document(&t, "c", "b").await.unwrap();
        t.commit().await.unwrap();
        let s = db.snapshot();
        assert_eq!(found(&cat, &s, "kocka").await, 0);
        drop(s);

        // Turning the value index off and on keeps the bulk import's mark.
        let t = db.begin().await.unwrap();
        assert!(cat.set_value_index(&t, "c", false).await.unwrap());
        assert!(cat.set_value_index(&t, "c", true).await.unwrap());
        t.commit().await.unwrap();
        let s = db.snapshot();
        assert!(
            cat.collection(&s, "c")
                .await
                .unwrap()
                .unwrap()
                .indexes_deferred
        );
        drop(s);

        cat.build_value_indexes().await.unwrap();
        let s = db.snapshot();
        let c = cat.collection(&s, "c").await.unwrap().unwrap();
        assert!(!c.values_deferred && !c.indexes_deferred && c.has_value_index());
        assert_eq!(found(&cat, &s, "pes").await, 0);
        assert_eq!(found(&cat, &s, "kocka").await, 1);
        assert_eq!(found(&cat, &s, "dom").await, 2);
        assert_eq!(range_keys(&cat, &s).await, 3);
        drop(s);

        // A value index turned on defers it alone: new documents are
        // indexed at once.
        let t = db.begin().await.unwrap();
        assert!(cat.set_value_index(&t, "c", false).await.unwrap());
        t.commit().await.unwrap();
        let t = db.begin().await.unwrap();
        assert!(cat.set_value_index(&t, "c", true).await.unwrap());
        cat.store_xml(&t, "c", "e", b"<r><e>kocka</e></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        let s = db.snapshot();
        let c = cat.collection(&s, "c").await.unwrap().unwrap();
        assert!(c.values_deferred && !c.indexes_deferred);
        assert_eq!(found(&cat, &s, "kocka").await, 2);
        assert_eq!(range_keys(&cat, &s).await, 4);
    })
    .unwrap();
}

/// A bulk import cut short by a crash leaves its indexes deferred; the
/// next open builds them.
#[test]
fn deferred_full_text_indexes_are_built_when_the_database_opens() {
    let sim = Sim::new(22);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        cat.create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
            .await
            .unwrap();
        t.commit().await.unwrap();
        assert!(cat.defer_value_index("c").await.unwrap());
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", "a", b"<r><e>pes</e></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        db.trees().flush_log().await.unwrap();
    })
    .unwrap();
    sim.crash();
    h.block_on(async {
        let (db, cat) = open(&fs, false).await;
        let s = db.snapshot();
        assert!(
            !cat.collection(&s, "c")
                .await
                .unwrap()
                .unwrap()
                .indexes_deferred
        );
        assert_eq!(found(&cat, &s, "pes").await, 1);
    })
    .unwrap();
}

/// Every record of the range index trees, as stored.
async fn range_records(db: &Database<SimFs>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let s = db.snapshot();
    let mut out = Vec::new();
    for name in ["idx.range", "idx.range.docs"] {
        let tree = VTree::named(db, name).await.unwrap();
        out.extend(tree.range_limit(db, &s, &[], None, 1 << 20).await.unwrap());
    }
    out
}

/// A deferred range index is built the same, byte for byte, on one thread
/// and on several (decision `parallel-builds`), and keeps the entries of
/// another collection's range index.
#[test]
fn deferred_range_indexes_are_the_same_on_any_number_of_threads() {
    use urdr_index::{KeyField, KeyType, NameTest, NodeTest, RangeIndexDef, Step, StepAxis};
    let mut built = Vec::new();
    for threads in [1, 4] {
        let sim = Sim::new(23);
        let fs = sim.fs();
        let h = sim.handle();
        let records = h
            .block_on(async {
                let db = Database::create(&fs, Path::new("/db"), *b"fulltext-test-db", config())
                    .await
                    .unwrap();
                let cat = Catalog::open_with_threads(&db, Rc::new(SystemClock), threads)
                    .await
                    .unwrap();
                let def = RangeIndexDef {
                    target: vec![Step {
                        axis: StepAxis::Descendant,
                        kind: NodeTest::Element,
                        name: NameTest::local("e"),
                    }],
                    fields: vec![KeyField {
                        expr: ".".into(),
                        ty: KeyType::String { collation: None },
                    }],
                };
                let t = db.begin().await.unwrap();
                for c in ["a", "c"] {
                    cat.create_collection(&t, c, CollectionSettings::default())
                        .await
                        .unwrap();
                    cat.create_index(&t, c, "r", def.clone()).await.unwrap();
                }
                cat.store_xml(&t, "a", "x", b"<r><e>kept</e></r>")
                    .await
                    .unwrap();
                t.commit().await.unwrap();
                assert!(cat.defer_value_index("c").await.unwrap());
                for n in 0..40 {
                    let t = db.begin().await.unwrap();
                    let xml = format!("<r><e>w{}</e><e>v{n}</e></r>", n % 7);
                    cat.store_xml(&t, "c", &format!("d{n}"), xml.as_bytes())
                        .await
                        .unwrap();
                    t.commit().await.unwrap();
                }
                cat.build_value_indexes().await.unwrap();
                let s = db.snapshot();
                for c in ["a", "c"] {
                    let info = cat.index(&s, c, "r").await.unwrap().unwrap();
                    let h = cat.range_handle(&info).unwrap();
                    let hits = cat
                        .ranges()
                        .range(
                            &s,
                            &h,
                            std::ops::Bound::Unbounded,
                            std::ops::Bound::Unbounded,
                            None,
                        )
                        .await
                        .unwrap();
                    assert_eq!(hits.len(), if c == "a" { 1 } else { 80 });
                }
                drop(s);
                range_records(&db).await
            })
            .unwrap();
        built.push(records);
    }
    assert!(!built[0].is_empty());
    assert_eq!(built[0], built[1]);
}

/// A document stored in batches (over the streaming size) gets its path
/// and value entries at once and its full-text and range entries from
/// `index_pending`; meanwhile its collection reports the indexes
/// deferred. Replacing or deleting it before then leaves nothing behind,
/// and the result is the index a store of the whole document gives.
#[test]
fn a_document_stored_in_batches_waits_for_its_full_text_and_range_entries() {
    use urdr_index::{KeyField, KeyType, NameTest, NodeTest, RangeIndexDef, Step, StepAxis};
    let sim = Sim::new(23);
    let fs = sim.fs();
    let h = sim.handle();
    h.block_on(async {
        let (db, cat) = open(&fs, true).await;
        let t = db.begin().await.unwrap();
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .unwrap();
        cat.create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
            .await
            .unwrap();
        let def = RangeIndexDef {
            target: vec![Step {
                axis: StepAxis::Descendant,
                kind: NodeTest::Element,
                name: NameTest::local("e"),
            }],
            fields: vec![KeyField {
                expr: ".".into(),
                ty: KeyType::String { collation: None },
            }],
        };
        cat.create_index(&t, "c", "r", def).await.unwrap();
        t.commit().await.unwrap();
        cat.set_stream_min_bytes(30);
        let big = |w: &str| format!("<r><e>{w}</e><e>dom</e><x>padding padding</x></r>");

        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", "a", big("pes").as_bytes())
            .await
            .unwrap();
        cat.store_xml(&t, "c", "b", big("kocka").as_bytes())
            .await
            .unwrap();
        cat.store_xml(&t, "c", "small", b"<r><e>pes</e></r>")
            .await
            .unwrap();
        t.commit().await.unwrap();
        let s = db.snapshot();
        let c = cat.collection(&s, "c").await.unwrap().unwrap();
        assert!(c.indexes_deferred && !c.values_deferred);
        // Only the small document has full-text and range entries yet.
        assert_eq!(found(&cat, &s, "pes").await, 1);
        assert_eq!(range_keys(&cat, &s).await, 1);
        drop(s);

        // Replaced and deleted while waiting: their marks go with them.
        let t = db.begin().await.unwrap();
        cat.store_xml(&t, "c", "a", big("caelum").as_bytes())
            .await
            .unwrap();
        cat.delete_document(&t, "c", "b").await.unwrap();
        t.commit().await.unwrap();

        assert_eq!(cat.index_pending().await.unwrap(), 1);
        assert_eq!(cat.index_pending().await.unwrap(), 0);
        let s = db.snapshot();
        let c = cat.collection(&s, "c").await.unwrap().unwrap();
        assert!(!c.indexes_deferred);
        assert_eq!(found(&cat, &s, "pes").await, 1);
        assert_eq!(found(&cat, &s, "kocka").await, 0);
        assert_eq!(found(&cat, &s, "caelum").await, 1);
        assert_eq!(found(&cat, &s, "dom").await, 1);
        assert_eq!(range_keys(&cat, &s).await, 3);
        drop(s);

        // Deleting it once indexed removes its entries as usual.
        let t = db.begin().await.unwrap();
        cat.delete_document(&t, "c", "a").await.unwrap();
        t.commit().await.unwrap();
        let s = db.snapshot();
        assert_eq!(found(&cat, &s, "caelum").await, 0);
        assert_eq!(range_keys(&cat, &s).await, 1);
    })
    .unwrap();
}

/// Every record of the full-text, path and value index trees, as stored.
async fn index_records(db: &Database<SimFs>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let s = db.snapshot();
    let mut out = Vec::new();
    for name in [
        "ft.post",
        "ft.shared",
        "ft.units",
        "ft.stats",
        "idx.path",
        "idx.value",
        "idx.range",
        "idx.range.docs",
    ] {
        let tree = VTree::named(db, name).await.unwrap();
        out.extend(tree.range_limit(db, &s, &[], None, 1 << 24).await.unwrap());
    }
    out
}

/// A document with more units than one part holds: units in groups, some
/// Latin by an ancestor's `xml:lang`, some nested, one with more
/// positions of a word than one piece holds.
fn many_units(seed: usize) -> String {
    let mut out = String::from("<r>");
    for g in 0..50 {
        if g % 7 == 3 {
            out.push_str("<g xml:lang='la'>");
        } else {
            out.push_str("<g>");
        }
        for u in 0..100 {
            let n = seed + g * 100 + u;
            out.push_str("<e>");
            for w in 0..(n % 5 + 1) {
                out.push_str(WORDS[(n + w * 3) % WORDS.len()]);
                out.push(' ');
            }
            if n % 97 == 0 {
                out.push_str("<e>dom us</e>");
            }
            if n == seed + 1234 {
                out.push_str(&"pes ".repeat(150));
            }
            out.push_str("</e>");
        }
        out.push_str("</g>");
    }
    out.push_str("</r>");
    out
}

/// The simple evaluator, claiming its keys may read the whole document,
/// so a big document's range entries are made from it read whole.
struct ReadsWhole;

impl urdr_index::KeyEvaluator for ReadsWhole {
    fn check(&self, expr: &str) -> Result<(), String> {
        urdr_index::SimpleKeyEvaluator.check(expr)
    }

    fn evaluate(
        &self,
        expr: &str,
        doc: &std::sync::Arc<urdr_nodestore::StoredDocument>,
        node: urdr_xdm::NodeKey,
    ) -> Result<Vec<urdr_xdm::AtomicValue>, String> {
        urdr_index::SimpleKeyEvaluator.evaluate(expr, doc, node)
    }
}

/// A big document's full-text and range entries, added in parts by
/// `index_pending`, and all its entries removed in parts when it is
/// replaced or deleted, are byte for byte those of the document stored,
/// replaced and deleted whole; range keys that may read the whole
/// document have it read whole and give the same entries too.
#[test]
fn a_big_document_is_indexed_and_removed_in_parts_like_a_whole_one() {
    use urdr_index::{KeyField, KeyType, NameTest, NodeTest, RangeIndexDef, Step, StepAxis};
    let mut runs = Vec::new();
    for (parts, whole_keys) in [(false, false), (true, false), (true, true)] {
        let sim = Sim::new(29);
        let fs = sim.fs();
        let h = sim.handle();
        let run = h
            .block_on(async {
                let (db, cat) = open(&fs, true).await;
                let t = db.begin().await.unwrap();
                cat.create_collection(&t, "c", CollectionSettings::default())
                    .await
                    .unwrap();
                cat.create_fulltext_index(&t, "c", "ft", FullTextDef::elements("e"))
                    .await
                    .unwrap();
                let def = RangeIndexDef {
                    target: vec![Step {
                        axis: StepAxis::Descendant,
                        kind: NodeTest::Element,
                        name: NameTest::local("e"),
                    }],
                    fields: vec![KeyField {
                        expr: ".".into(),
                        ty: KeyType::String { collation: None },
                    }],
                };
                cat.create_index(&t, "c", "r", def).await.unwrap();
                t.commit().await.unwrap();
                if parts {
                    cat.set_stream_min_bytes(1000);
                }
                if whole_keys {
                    cat.set_key_evaluator(Rc::new(ReadsWhole));
                }
                let mut seen = Vec::new();
                for (seed, doc) in [(0, many_units(0)), (1, many_units(7))] {
                    let t = db.begin().await.unwrap();
                    cat.store_xml(&t, "c", "a", doc.as_bytes()).await.unwrap();
                    t.commit().await.unwrap();
                    assert_eq!(cat.index_pending().await.unwrap(), usize::from(parts));
                    let s = db.snapshot();
                    assert!(found(&cat, &s, "dom").await > 0, "store {seed}");
                    drop(s);
                    seen.push(index_records(&db).await);
                }
                let t = db.begin().await.unwrap();
                cat.delete_document(&t, "c", "a").await.unwrap();
                t.commit().await.unwrap();
                let s = db.snapshot();
                assert_eq!(found(&cat, &s, "dom").await, 0);
                drop(s);
                seen.push(index_records(&db).await);
                seen
            })
            .unwrap();
        runs.push(run);
    }
    assert!(runs[0][0].len() > 100, "the document makes many records");
    assert_eq!(runs[0], runs[1]);
    assert_eq!(runs[0], runs[2]);
}
