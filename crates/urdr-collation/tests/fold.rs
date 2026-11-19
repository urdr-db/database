//! Properties of folded keys.

#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use proptest::prelude::*;
use urdr_collation::fold;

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
    fn folded_keys_have_no_uppercase_latin_or_combining_marks(s in latin_greek_cyrillic()) {
        let f = fold(&s);
        prop_assert!(!f.chars().any(|c| c.is_uppercase()), "{:?}", f);
        prop_assert!(!f.chars().any(|c| ('\u{300}'..='\u{36f}').contains(&c)), "{:?}", f);
    }
}
