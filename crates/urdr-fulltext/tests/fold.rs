//! Search forms match `urdr-collation` folded keys (FT-01): without
//! spelling rules, each word's term is the folded key of that word, so the
//! full-text index and the value index agree on what a word is.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use proptest::prelude::*;
use urdr_collation::fold;
use urdr_fulltext::{Analyzer, Language};

fn text() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9 áčďéěíňóřšťúůýžÁČĎÉĚÍŇÓŘŠŤÚŮÝŽäöüßÄÖÜłŁøØæÆœŒđĐαβγΣσςάέΑΆжЖёЁйЙ.,;:!?'()\n-]{0,60}"
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn terms_are_folded_keys_of_their_words(s in text()) {
        for lang in [Language::Czech, Language::English, Language::Other] {
            let a = Analyzer::new(lang);
            let tokens = a.analyze(&s);
            for (i, t) in tokens.iter().enumerate() {
                prop_assert_eq!(&t.term, &fold(&s[t.start..t.end]));
                prop_assert_eq!(t.position as usize, i);
                prop_assert!(!t.term.is_empty());
            }
        }
    }

    #[test]
    fn folding_first_changes_nothing(s in text()) {
        // Searching folded input finds the same terms as the original.
        let a = Analyzer::new(Language::Czech);
        let direct: Vec<String> = a.analyze(&s).into_iter().map(|t| t.term).collect();
        let folded: Vec<String> = a.analyze(&fold(&s)).into_iter().map(|t| t.term).collect();
        prop_assert_eq!(direct, folded);
    }

    #[test]
    fn latin_search_forms_are_stable(s in text()) {
        let a = Analyzer::new(Language::Latin);
        for t in a.analyze(&s) {
            prop_assert_eq!(a.normalize(&t.term), t.term.clone());
        }
    }
}
