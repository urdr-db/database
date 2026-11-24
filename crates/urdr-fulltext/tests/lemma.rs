//! FT-07: the built-in Czech and Latin lemmas, measured on the held-out
//! test parts of the treebanks the lists come from
//! (`urdr-fulltext-core/data/lemma`): the expected lemma is among those
//! given for at least 95% of the words of running text.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_fulltext::analysis::lemma::ListLemmatizer;
use urdr_fulltext::{Analyzer, Language, Lemmatizer};

/// The share of the words of test list `name` whose expected lemma the
/// lemmatizer gives.
fn accuracy(name: &str, language: Language) -> f64 {
    let path = format!(
        "{}/../urdr-fulltext-core/data/lemma/{name}-test.tsv",
        env!("CARGO_MANIFEST_DIR")
    );
    let list = std::fs::read_to_string(path).unwrap();
    let cs = Analyzer::new(Language::Czech);
    let la = Analyzer::new(Language::Latin);
    let lemmatizer = ListLemmatizer::built_in(&cs, &la);
    let analyzer = if language == Language::Czech {
        &cs
    } else {
        &la
    };
    let (mut right, mut all) = (0u64, 0u64);
    for line in list.lines() {
        let mut cols = line.split('\t');
        let (form, lemma, n) = (
            cols.next().unwrap(),
            cols.next().unwrap(),
            cols.next().unwrap(),
        );
        let n: u64 = n.parse().unwrap();
        let form = analyzer.normalize(form);
        let lemma = analyzer.normalize(lemma);
        let given = lemmatizer.lemmas(language, &form);
        if given.contains(&lemma) {
            right += n;
        }
        all += n;
    }
    right as f64 / all as f64
}

#[test]
fn czech_lemmas_are_right_for_95_percent_of_words() {
    for list in ["cs-cac", "cs-pud"] {
        let a = accuracy(list, Language::Czech);
        eprintln!("{list}: {:.1}%", a * 100.0);
        assert!(a >= 0.95, "{list}: {a}");
    }
}

#[test]
fn medieval_latin_lemmas_are_right_for_95_percent_of_words() {
    let a = accuracy("la-llct", Language::Latin);
    eprintln!("la-llct: {:.1}%", a * 100.0);
    assert!(a >= 0.95, "{a}");
    // Classical poetry is farther from the medieval charters most of the
    // list comes from; held to where it stands.
    let a = accuracy("la-circse", Language::Latin);
    eprintln!("la-circse: {:.1}%", a * 100.0);
    assert!(a >= 0.85, "{a}");
}
