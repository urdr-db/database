//! Where strings fall in a collation's order, from their folded keys.
//!
//! The value index files strings by their folded keys ([`fold`]), in byte
//! order. That order is not a UCA collation's, but for the characters of
//! [`FoldedBound::orders`] (space, `-`, `.`, the digits and the letters
//! `a`–`z`) it is close: every character that folds to them sorts, at
//! primary strength, where they do or after them (`é` where `e` does, `č`
//! after `c` in Czech, the contraction `ch` after `h`, `æ` after `a`), and
//! almost every character that folds to nothing is ignored or sorts after
//! every letter. So the characters of a folded key, each taken alone, are a
//! lower bound for every string whose folded key starts with them. A top-N
//! lookup that reads the index in key order can stop once that bound is past
//! the last of the first N it has kept ([`FoldedBound::sorts_after`]).
//!
//! Two kinds of strings break the bound, and the value index files them
//! apart ([`FoldedBound::breaks`]): those with a combining letter such as
//! `ͦ` (U+0366, in `uͦ`), which folding drops but the collation sorts as the
//! letter `o`, and, for Czech and Slovak, those with a `ch` in their folded
//! key that is not a plain `ch` (`čh`), which do not sort as the letter
//! `ch`.
//!
//! That holds for the root order and for the languages in
//! [`FoldedBound::LANGS`], with the default handling of spaces,
//! punctuation and digits. A test checks it for every character, so a new
//! Unicode or CLDR version that breaks it fails the build.
//!
//! [`fold`]: crate::fold

use std::cmp::Ordering;
use std::sync::Arc;

use icu_collator::CollatorBorrowed;
use icu_collator::options::{CaseLevel, Strength};

use crate::UcaOptions;

/// U+034F COMBINING GRAPHEME JOINER: ignored by the UCA, but it keeps the
/// characters on either side of it from forming a contraction.
const JOINER: char = '\u{34F}';

/// The characters that break the bound wherever they are in a string:
/// the combining Latin letters, written above or below another letter in
/// older texts (`uͦ`, `aͤ`), which folding drops but the collations sort as
/// letters, and Arabic vowel marks in their isolated forms, which fold to a
/// space but sort before it.
const BREAKERS: [(char, char); 14] = [
    ('\u{363}', '\u{36F}'),
    ('\u{1ABF}', '\u{1AC0}'),
    ('\u{1ACC}', '\u{1ACE}'),
    ('\u{1DCA}', '\u{1DCA}'),
    ('\u{1DD3}', '\u{1DF4}'),
    ('\u{FC5E}', '\u{FC63}'),
    ('\u{FE70}', '\u{FE70}'),
    ('\u{FE72}', '\u{FE72}'),
    ('\u{FE74}', '\u{FE74}'),
    ('\u{FE76}', '\u{FE76}'),
    ('\u{FE78}', '\u{FE78}'),
    ('\u{FE7A}', '\u{FE7A}'),
    ('\u{FE7C}', '\u{FE7C}'),
    ('\u{FE7E}', '\u{FE7E}'),
];

/// A lower bound on where strings sort in a UCA collation, from their
/// folded keys (see the module documentation). Made by
/// [`Collation::folded_bound`](crate::Collation::folded_bound).
#[derive(Clone)]
pub struct FoldedBound {
    /// The collation at primary strength, without a case level.
    primary: Arc<CollatorBorrowed<'static>>,
}

impl std::fmt::Debug for FoldedBound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FoldedBound")
    }
}

impl FoldedBound {
    /// The languages, as given in `lang`, whose tailorings keep the bound:
    /// they only add letters after the ones they follow (Czech `č` after
    /// `c`, `ch` after `h`), so no letter moves before another.
    pub const LANGS: [&str; 3] = ["cs", "sk", "en"];

    /// Whether a UCA collation with `options` keeps the bound: the root
    /// order or a language of [`LANGS`](Self::LANGS), with spaces,
    /// punctuation and digits handled by default.
    pub(crate) fn holds_for(options: &UcaOptions) -> bool {
        options
            .lang
            .as_deref()
            .is_none_or(|l| Self::LANGS.contains(&l))
            && options.alternate.is_none()
            && options.max_variable.is_none()
            && options.numeric.is_none()
            && !options.blanked
    }

    /// The bound for a UCA collation with `options`, if they keep it
    /// ([`holds_for`](Self::holds_for)).
    pub(crate) fn new(options: &UcaOptions) -> Option<Self> {
        if !Self::holds_for(options) {
            return None;
        }
        let primary = UcaOptions {
            strength: Some(Strength::Primary),
            case_level: Some(CaseLevel::Off),
            ..options.clone()
        };
        let collator = crate::uca_collator("", &primary).ok()?;
        Some(FoldedBound {
            primary: Arc::new(collator),
        })
    }

    /// Whether byte `b` of a folded key is one of the characters whose
    /// byte order is their order in every collation with a bound: space,
    /// `-`, `.`, the digits and the letters `a`–`z`, in that order.
    pub const fn orders(b: u8) -> bool {
        matches!(b, b' ' | b'-' | b'.' | b'0'..=b'9' | b'a'..=b'z')
    }

    /// Whether every string that does not [`break`](Self::breaks) the
    /// bound and whose folded key either starts with `key`, or shares its
    /// first `fixed` bytes and first differs from it in a character of
    /// [`orders`](Self::orders) that comes after `key`'s, sorts after
    /// `value` at primary strength, and so after it in the collation,
    /// whatever its other levels. Always `false` unless every byte of
    /// `key` is one of [`orders`](Self::orders).
    ///
    /// `fixed` is the length of the folded prefix that every key read
    /// shares: a `ch` inside it is the Czech letter `ch`, as it is in every
    /// string that does not break the bound. After it, each character is
    /// taken alone, because a later key may differ from `key` between a
    /// `c` and an `h`.
    pub fn sorts_after(&self, key: &str, fixed: usize, value: &str) -> bool {
        if !key.bytes().all(Self::orders) {
            return false;
        }
        let fixed = fixed.min(key.len());
        let mut bound = String::with_capacity(key.len() * 3);
        bound.push_str(&key[..fixed]);
        for c in key[fixed..].chars() {
            bound.push(JOINER);
            bound.push(c);
        }
        bound.push(JOINER);
        self.primary.compare(&bound, value) == Ordering::Greater
    }

    /// Whether every string that starts with `start`, of which only the
    /// start is known (a value the index holds in part), sorts after
    /// `value`. The part of `start` before its last white space is
    /// compared at primary strength: no contraction or combining mark
    /// joins characters across white space, so the whole string's primary
    /// weights start with that part's, and a primary difference decides
    /// the order whatever the other levels say. `false` when `start` has
    /// no white space after its first character.
    pub fn start_sorts_after(&self, start: &str, value: &str) -> bool {
        let Some(end) = start.rfind(char::is_whitespace) else {
            return false;
        };
        let head = &start[..end];
        !head.is_empty() && self.primary.compare(head, value) == Ordering::Greater
    }

    /// Whether the string `value`, whose folded key is `folded`, may sort
    /// before the bound its folded key gives: it holds a combining letter
    /// (U+0363 to U+036F and a few more), which folding drops, or an
    /// isolated Arabic vowel mark, which folds to a space, or a `ch`
    /// in its folded key that does not come from a plain `c` and `h` side
    /// by side (`čh`, `ćh`), which Czech and Slovak do not sort as the
    /// letter `ch`.
    pub fn breaks(value: &str, folded: &str) -> bool {
        if value.is_ascii() {
            return false;
        }
        let breaker = value.chars().any(breaks_alone);
        breaker || (folded.contains("ch") && plain_ch(value) != folded.matches("ch").count())
    }
}

/// Whether `c` breaks the bound wherever it is ([`BREAKERS`]).
fn breaks_alone(c: char) -> bool {
    BREAKERS.iter().any(|&(a, b)| (a..=b).contains(&c))
}

/// The number of `c` and `h` side by side in `value`, in any case.
fn plain_ch(value: &str) -> usize {
    value
        .as_bytes()
        .windows(2)
        .filter(|w| w[0].eq_ignore_ascii_case(&b'c') && w[1].eq_ignore_ascii_case(&b'h'))
        .count()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use super::*;
    use crate::{Collation, fold};

    fn bound(lang: Option<&str>) -> FoldedBound {
        FoldedBound::new(&UcaOptions {
            lang: lang.map(str::to_owned),
            ..UcaOptions::default()
        })
        .unwrap()
    }

    fn cmp(b: &FoldedBound, x: &str, y: &str) -> Ordering {
        b.primary.compare(x, y)
    }

    /// `key`'s characters each taken alone.
    fn alone(key: &str) -> String {
        key.chars().flat_map(|c| [c, JOINER]).collect()
    }

    fn languages() -> impl Iterator<Item = Option<&'static str>> {
        [None].into_iter().chain(FoldedBound::LANGS.map(Some))
    }

    /// The bound's claim, for every character: one that folds to
    /// characters of `orders` sorts as they do taken alone, or after them
    /// followed by anything; one that folds to nothing is ignored or sorts
    /// after every letter. The characters that do not are exactly
    /// [`BREAKERS`].
    #[test]
    fn every_character_sorts_at_or_after_its_folded_key() {
        let mut to_ordered = Vec::new();
        let mut to_nothing = Vec::new();
        for c in (0..=0x10_FFFFu32).filter_map(char::from_u32) {
            let f = fold(&c.to_string());
            if f.is_empty() {
                to_nothing.push(c);
            } else if f.bytes().all(FoldedBound::orders) {
                to_ordered.push((c, alone(&f)));
            }
        }
        // ASCII, accented Latin, ligatures, full-width and mathematical
        // letters and digits, and the marks the fold drops.
        assert!(to_ordered.len() > 1000, "{}", to_ordered.len());
        assert!(to_nothing.len() > 1000, "{}", to_nothing.len());
        let after = alone("zzzzzzzz");
        let listed: Vec<char> = BREAKERS.iter().flat_map(|&(a, b)| a..=b).collect();
        let hex = |cs: &[char]| -> Vec<String> {
            cs.iter()
                .map(|&c| format!("U+{:04X}", u32::from(c)))
                .collect()
        };
        for lang in languages() {
            let b = bound(lang);
            let mut breaking = Vec::new();
            for (c, f) in &to_ordered {
                let s = c.to_string();
                if !(cmp(&b, &s, f).is_eq() || cmp(&b, &s, &format!("{f}{after}")).is_gt()) {
                    breaking.push(*c);
                }
            }
            for &c in &to_nothing {
                let ignored = cmp(&b, &c.to_string(), "").is_eq();
                if !(ignored || cmp(&b, &format!("a{c}"), "az").is_gt()) {
                    breaking.push(c);
                }
            }
            breaking.sort_unstable();
            assert_eq!(hex(&breaking), hex(&listed), "{lang:?}");
        }
    }

    /// The characters of `orders` sort in byte order, each after nothing.
    #[test]
    fn ordered_bytes_sort_in_byte_order() {
        let ordered: Vec<String> = (0..=127u8)
            .filter(|&b| FoldedBound::orders(b))
            .map(|b| char::from(b).to_string())
            .collect();
        assert_eq!(ordered.len(), 3 + 10 + 26);
        for lang in languages() {
            let b = bound(lang);
            assert!(cmp(&b, &ordered[0], "").is_gt(), "{lang:?}");
            for w in ordered.windows(2) {
                assert!(cmp(&b, &w[0], &w[1]).is_lt(), "{lang:?}: {w:?}");
            }
        }
    }

    #[test]
    fn czech_letters_and_contractions_sort_after_their_folded_keys() {
        let cs = bound(Some("cs"));
        // `ch` sorts after `h`, but its letters taken alone before `ci`.
        assert!(cmp(&cs, "chata", "cibule").is_gt());
        assert!(cmp(&cs, &alone("chata"), "cibule").is_lt());
        // So after the fixed prefix, the key `ch` bounds `chata` from
        // below, not from above; inside it, `ch` is the letter.
        assert!(!cs.sorts_after("ch", 0, "cibule"));
        assert!(!cs.sorts_after("ci", 0, "chata"));
        assert!(cs.sorts_after("cj", 0, "cibule"));
        assert!(cs.sorts_after("ch", 2, "cibule"));
        assert!(cs.sorts_after("chb", 2, "chata"));
        assert!(!cs.sorts_after("chb", 1, "chata"));
        // `čáp` folds to `cap`; Czech sorts it after every `c…`.
        assert!(!cs.sorts_after("cb", 0, "čáp"));
        assert!(cs.sorts_after("d", 0, "čáp"));
        assert!(cs.sorts_after("cesta", 0, "Cedr"));
        // Case and accents are not primary differences, and a key does
        // not sort after itself.
        assert!(!cs.sorts_after("cedr", 0, "CEDR"));
        assert!(!cs.sorts_after("cedr", 0, "cédr"));
        assert!(!cs.sorts_after("cedr", 4, "cedr"));
        // Spaces, `-` and `.` come before digits and letters.
        assert!(cs.sorts_after("astr.", 4, "astr ab"));
        assert!(cs.sorts_after("astr a", 4, "astr.") == cmp(&cs, "astr a", "astr.").is_gt());
        assert!(cs.sorts_after("astra", 4, "astr. zz"));
    }

    #[test]
    fn only_keys_of_ordered_bytes_bound() {
        let root = bound(None);
        assert!(root.sorts_after("b", 0, "a"));
        assert!(root.sorts_after("b-1 .", 0, "a"));
        assert!(!root.sorts_after("b,", 0, "a"));
        assert!(!root.sorts_after("bé", 0, "a"));
        assert!(!root.sorts_after("", 0, "a"));
    }

    #[test]
    fn strings_that_break_the_bound() {
        let breaks = |v: &str| FoldedBound::breaks(v, &fold(v));
        for v in ["chata", "CHATA", "Chléb", "cHyba", "ĉapo", "uͦ"] {
            assert_eq!(breaks(v), v.contains('ͦ'), "{v}");
        }
        // A `ch` of the folded key that Czech does not read as `ch`.
        for v in [
            "čhata",
            "ćh",
            "c\u{301}h",
            "ｃｈ",
            "chata čhata",
            "guͦt",
            "aͤ",
        ] {
            assert!(breaks(v), "{v}");
        }
        // And each sorts before its folded key's bound in Czech.
        let cs = bound(Some("cs"));
        assert!(cmp(&cs, "čhata", &format!("ch{}", alone("ata"))).is_lt());
        assert!(cmp(&cs, "guͦt", &alone("gut")).is_lt());
    }

    #[test]
    fn a_start_decides_up_to_its_last_white_space() {
        let cs = bound(Some("cs"));
        // `ř` sorts after every `r` in Czech, whatever follows.
        assert!(cs.start_sorts_after("řidč.\n\t\t(hlípra", "RIDEBI"));
        // Only the part before the white space counts: `rid` sorts first.
        assert!(!cs.start_sorts_after("rid zzz", "ridaba"));
        // Without white space nothing is known.
        assert!(!cs.start_sorts_after("řidčeji", "ridaba"));
        assert!(!cs.start_sorts_after(" řidč", "ridaba"));
        // `c` before the cut is a `c`, not the start of `ch`.
        assert!(!cs.start_sorts_after("c hata", "cizí"));
        assert!(cs.start_sorts_after("ch ata", "cizí"));
    }

    proptest::proptest! {
        /// Whatever follows a start, the whole string sorts after `value`
        /// when the start says so.
        #[test]
        fn whole_strings_sort_as_their_starts_say(
            start in "[cChHrřRŘiíd\u{30C}\u{363} \t.]{1,8}",
            rest in "[cChHrřRŘiíd\u{30C}\u{363} \t.]{0,8}",
            value in "[cChHrřRŘiíd\u{30C}\u{363} .]{0,8}",
        ) {
            let uca = |q: &str| Collation::from_uri(&format!("{}?{q}", crate::UCA_URI)).unwrap();
            for (lang, b) in languages().map(|l| (l, bound(l))) {
                if b.start_sorts_after(&start, &value) {
                    let c = uca(&lang.map_or(String::new(), |l| format!("lang={l}")));
                    let whole = format!("{start}{rest}");
                    proptest::prop_assert!(c.compare(&whole, &value).is_gt(), "{lang:?} {whole:?} {value:?}");
                }
            }
        }
    }

    #[test]
    fn other_languages_and_options_have_no_bound() {
        let uca = |q: &str| Collation::from_uri(&format!("{}?{q}", crate::UCA_URI)).unwrap();
        for q in [
            "lang=cs",
            "lang=sk",
            "lang=en",
            "",
            "lang=cs;strength=secondary",
        ] {
            assert!(uca(q).folded_bound().is_some(), "{q}");
        }
        for q in [
            "lang=lt",
            "lang=da",
            "lang=de",
            "lang=cs;numeric=yes",
            "lang=cs;alternate=shifted",
        ] {
            assert!(uca(q).folded_bound().is_none(), "{q}");
        }
        assert!(Collation::fold().folded_bound().is_none());
        assert!(Collation::codepoint().folded_bound().is_none());
    }
}
