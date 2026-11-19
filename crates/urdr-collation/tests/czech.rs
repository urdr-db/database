//! Czech ordering and folding on the headwords of the Haller thesaurus fixture
//! (`testdata/fixtures/haller1_0001-0017.xml`).

#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cmp::Ordering;

use urdr_collation::{Collation, fold};

const HALLER: &str = include_str!("../../../testdata/fixtures/haller1_0001-0017.xml");

/// The text of every `<lemma>` element that starts with text.
fn lemmas() -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = HALLER;
    while let Some(start) = rest.find("<lemma") {
        rest = &rest[start..];
        let Some(close) = rest.find('>') else { break };
        rest = &rest[close + 1..];
        let end = rest.find('<').unwrap_or(rest.len());
        let text = rest[..end].trim();
        if !text.is_empty() {
            out.push(text.to_owned());
        }
    }
    out
}

fn czech() -> Collation {
    Collation::from_uri("http://www.w3.org/2013/collation/UCA?lang=cs").unwrap()
}

/// The Czech alphabet's letters, with `ch` as one letter after `h`. Each
/// lemma is classified by its first letter, lowercased.
const ALPHABET: &[&str] = &[
    "a", "á", "b", "c", "č", "d", "ď", "e", "é", "ě", "f", "g", "h", "ch", "i", "í", "j", "k", "l",
    "m", "n", "ň", "o", "ó", "p", "q", "r", "ř", "s", "š", "t", "ť", "u", "ú", "ů", "v", "w", "x",
    "y", "ý", "z", "ž",
];

/// The rank of a lemma's first letter among the letters that are primary
/// (distinct at the first level) in Czech: `c` < `č` < ... < `h` < `ch` < `i`.
/// Accented vowels and `ď`, `ň`, `ť` share their base letter's rank.
fn initial_rank(word: &str) -> Option<usize> {
    let lower = word.to_lowercase();
    fn primary(l: &str) -> &str {
        match l {
            "á" => "a",
            "ď" => "d",
            "é" | "ě" => "e",
            "í" => "i",
            "ň" => "n",
            "ó" => "o",
            "ť" => "t",
            "ú" | "ů" => "u",
            "ý" => "y",
            other => other,
        }
    }
    let letter = if lower.starts_with("ch") {
        "ch"
    } else {
        let c = lower.chars().next()?;
        let s = &lower[..c.len_utf8()];
        ALPHABET.iter().copied().find(|l| *l == s)?
    };
    let mut seen: Vec<&str> = Vec::new();
    for l in ALPHABET {
        let p = primary(l);
        if !seen.contains(&p) {
            seen.push(p);
        }
    }
    seen.iter().position(|l| *l == primary(letter))
}

#[test]
fn fixture_has_the_letters_this_test_is_about() {
    let words = lemmas();
    assert!(words.len() > 500, "found {} lemmas", words.len());
    for prefix in ["ch", "h", "č", "c", "ř", "r", "š", "s", "ž", "z"] {
        assert!(
            words.iter().any(|w| w.to_lowercase().starts_with(prefix)),
            "no lemma starts with {prefix}"
        );
    }
}

#[test]
fn czech_sorts_fixture_lemmas_by_czech_alphabet() {
    let cs = czech();
    let mut words: Vec<String> = lemmas()
        .into_iter()
        .filter(|w| initial_rank(w).is_some())
        .collect();
    words.sort_by(|a, b| cs.compare(a, b));
    for pair in words.windows(2) {
        let (a, b) = (initial_rank(&pair[0]), initial_rank(&pair[1]));
        assert!(a <= b, "{:?} sorted before {:?}", pair[0], pair[1]);
    }
}

#[test]
fn ch_comes_after_h_and_hooks_after_their_base_letter() {
    let cs = czech();
    for (a, b) in [
        ("hvězdný oceán", "chvíle"),
        ("hrad", "chata"),
        ("chýlit se", "ihned"),
        ("cizí", "čas"),
        ("rybník", "říše hvězd"),
        ("svět", "šero"),
        ("zlatý oceán vesmíru", "žár"),
    ] {
        assert_eq!(cs.compare(a, b), Ordering::Less, "{a} < {b}");
    }
    // The root collation does not know `ch`: it sorts by `c`.
    let root = Collation::from_uri("http://www.w3.org/2013/collation/UCA").unwrap();
    assert_eq!(root.compare("hrad", "chata"), Ordering::Greater);
}

#[test]
fn czech_sort_keys_agree_with_comparison_on_fixture_lemmas() {
    for uri in [
        "http://www.w3.org/2013/collation/UCA?lang=cs",
        "http://www.w3.org/2013/collation/UCA?lang=cs;strength=primary",
        "http://www.w3.org/2013/collation/UCA?lang=cs;strength=secondary;alternate=shifted",
    ] {
        let c = Collation::from_uri(uri).unwrap();
        let words = lemmas();
        let keys: Vec<Vec<u8>> = words.iter().map(|w| c.sort_key(w)).collect();
        for i in (0..words.len()).step_by(7) {
            for j in (0..words.len()).step_by(11) {
                assert_eq!(
                    keys[i].cmp(&keys[j]),
                    c.compare(&words[i], &words[j]),
                    "{uri}: {:?} vs {:?}",
                    words[i],
                    words[j]
                );
            }
        }
    }
}

#[test]
fn folded_keys_match_across_accents_and_case() {
    assert_eq!(fold("vesmir"), fold("VESMÍR"));
    assert_eq!(fold("všemír"), fold("vsemir"));
    let words = lemmas();
    assert!(words.iter().any(|w| fold(w) == fold("vesmir")));
    assert!(words.iter().any(|w| fold(w) == fold("vsemir")));
}

#[test]
fn primary_strength_czech_keeps_hooks_apart_but_folds_acute() {
    // This is why folded keys do not come from the Czech collation.
    let cs1 = Collation::from_uri("http://www.w3.org/2013/collation/UCA?lang=cs;strength=primary")
        .unwrap();
    assert!(!cs1.equals("všemír", "vsemir"));
    assert!(cs1.equals("vesmír", "VESMIR"));
}
