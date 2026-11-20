//! Properties of folded keys.

#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use proptest::prelude::*;
use urdr_collation::{fold, fold_prefix};

fn latin_greek_cyrillic() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9 áčďéěíňóřšťúůýžÁČĎÉĚÍŇÓŘŠŤÚŮÝŽäöüßÄÖÜłŁøØæÆœŒđĐαβγΣσςάέΑΆжЖёЁйЙ.,'-]{0,24}"
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn folding_is_idempotent(s in any::<String>()) {
        let once = fold(&s);
        prop_assert_eq!(fold(&once), once.clone());
    }

    #[test]
    fn folding_a_prefix_gives_a_prefix(s in latin_greek_cyrillic(), cut in 0usize..25) {
        let boundary = s.char_indices().map(|(i, _)| i).chain([s.len()])
            .take_while(|i| *i <= s.len()).nth(cut).unwrap_or(s.len());
        let whole = fold(&s);
        let prefix = fold(&s[..boundary]);
        prop_assert!(whole.starts_with(&prefix), "{:?} -> {:?}, prefix {:?}", s, whole, prefix);
    }

    #[test]
    fn folded_prefix_keys_are_prefixes_in_any_script(s in any::<String>(), cut in 0usize..40) {
        let boundary = s.char_indices().map(|(i, _)| i).chain([s.len()])
            .nth(cut).unwrap_or(s.len());
        let whole = fold(&s);
        let prefix = fold_prefix(&s[..boundary]);
        prop_assert!(whole.starts_with(&prefix), "{:?} -> {:?}, prefix {:?}", s, whole, prefix);
    }

    #[test]
    fn folded_prefix_keys_are_prefixes_for_hangul_and_marks(
        s in "[\u{1100}-\u{1112}\u{1161}-\u{1175}\u{11A8}-\u{11C2}\u{AC00}-\u{AC20}a-zé\u{300}-\u{36F}\u{B47}\u{B3E}\u{B57}]{0,16}",
        cut in 0usize..17,
    ) {
        let boundary = s.char_indices().map(|(i, _)| i).chain([s.len()])
            .nth(cut).unwrap_or(s.len());
        let whole = fold(&s);
        let prefix = fold_prefix(&s[..boundary]);
        prop_assert!(whole.starts_with(&prefix), "{:?} -> {:?}, prefix {:?}", s, whole, prefix);
    }

    #[test]
    fn folded_keys_have_no_uppercase_latin_or_combining_marks(s in latin_greek_cyrillic()) {
        let f = fold(&s);
        prop_assert!(!f.chars().any(|c| c.is_uppercase()), "{:?}", f);
        prop_assert!(!f.chars().any(|c| ('\u{300}'..='\u{36f}').contains(&c)), "{:?}", f);
    }
}

#[test]
fn composition_can_change_the_end_of_a_folded_prefix() {
    // `ᄀ` alone stays as it is, but followed by `ᅡ` it composes to `가`.
    let whole = fold("\u{1100}\u{1161}");
    assert_eq!(whole, "\u{AC00}");
    assert!(!whole.starts_with(&fold("\u{1100}")));
    assert!(whole.starts_with(&fold_prefix("\u{1100}")));
    assert_eq!(fold_prefix("abc"), "ab");
    assert_eq!(fold_prefix(""), "");
}

#[test]
fn the_fold_collation_equals_the_fold() {
    use urdr_collation::{Collation, FOLD_URI};
    let c = Collation::from_uri(FOLD_URI).unwrap();
    assert_eq!(c, Collation::fold());
    assert!(c.equals("VŠEMÍR", "vsemir"));
    assert!(c.equals("Straße", "STRASSE"));
    assert!(!c.equals("vesmír", "všemír"));
    assert!(c.compare("Ábel", "abeceda").is_gt());
    assert_eq!(c.sort_key("Čas"), c.sort_key("cas"));
    assert!(c.has_substrings());
    assert_eq!(c.match_form("Všemír").as_deref(), Some("vsemir"));
    let uca = Collation::from_uri("http://www.w3.org/2013/collation/UCA?lang=cs").unwrap();
    assert!(!uca.has_substrings());
    assert!(uca.match_form("x").is_none());
}
