//! Sort keys order like their collation, under property tests.

#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use proptest::prelude::*;
use urdr_collation::Collation;

const URIS: &[&str] = &[
    "http://www.w3.org/2005/xpath-functions/collation/codepoint",
    "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive",
    "http://www.w3.org/2013/collation/UCA",
    "http://www.w3.org/2013/collation/UCA?lang=cs",
    "http://www.w3.org/2013/collation/UCA?lang=cs;strength=primary",
    "http://www.w3.org/2013/collation/UCA?lang=cs;strength=secondary",
    "http://www.w3.org/2013/collation/UCA?lang=cs;strength=quaternary;alternate=shifted",
    "http://www.w3.org/2013/collation/UCA?lang=cs;strength=identical",
    "http://www.w3.org/2013/collation/UCA?lang=de;numeric=yes",
    "http://www.w3.org/2013/collation/UCA?lang=en;caseFirst=upper;caseLevel=yes",
    "http://www.w3.org/2013/collation/UCA?strength=primary;alternate=shifted;maxVariable=symbol",
];

/// Strings drawn mostly from letters where collations disagree: Czech
/// letters, `ch`, case, accents, digits, spaces and punctuation, plus any
/// character now and then.
fn text() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        8 => prop::sample::select(vec![
            "a", "á", "A", "Á", "c", "č", "Č", "ch", "Ch", "CH", "h", "H", "i", "e", "é", "ě",
            "r", "ř", "s", "š", "z", "ž", "u", "ů", "ú", "ß", "ss", "æ", " ", "-", ".", "'",
            "1", "2", "10", "02", "\u{301}", "\u{30c}", "ﬁ", "Σ", "ς", "한",
        ])
        .prop_map(str::to_owned),
        1 => any::<char>().prop_map(|c| c.to_string()),
    ];
    prop::collection::vec(piece, 0..8).prop_map(|v| v.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn sort_keys_order_like_compare(a in text(), b in text(), which in 0..URIS.len()) {
        let c = Collation::from_uri(URIS[which]).unwrap();
        prop_assert_eq!(c.sort_key(&a).cmp(&c.sort_key(&b)), c.compare(&a, &b),
            "{} on {:?} and {:?}", URIS[which], a, b);
    }

    #[test]
    fn compare_is_antisymmetric_and_reflexive(a in text(), b in text(), which in 0..URIS.len()) {
        let c = Collation::from_uri(URIS[which]).unwrap();
        prop_assert_eq!(c.compare(&a, &b), c.compare(&b, &a).reverse());
        prop_assert!(c.equals(&a, &a));
    }
}
