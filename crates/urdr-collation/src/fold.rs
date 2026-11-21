//! Accent- and case-folded keys for search indexes.
//!
//! A folded key is a simplified copy of a string used only for matching:
//! `fold("Všemír")` and `fold("vsemir")` are both `"vsemir"`. The value index
//! stores the folded key next to the exact value, and a search folds the
//! user's input the same way before it looks the key up.
//!
//! The fold is plain text, the same for every language, and readable:
//!
//! 1. compatibility decomposition, NFKD (`é` becomes `e` plus a combining
//!    acute accent, the ligature `ﬁ` becomes `fi`, full-width `Ａ` becomes `A`);
//! 2. full Unicode case folding (`ß` becomes `ss`, `Σ` and `ς` become `σ`),
//!    then NFKD again for marks that case folding adds;
//! 3. removal of every non-spacing mark (General Category `Mn`), which drops
//!    the accents split off in step 2;
//! 4. a short table for Latin letters whose stroke or ligature is not a
//!    separate accent (`ł`, `ø`, `đ`, `ð`, `ħ`, `ŧ`, `ı`, `æ`, `œ`);
//! 5. canonical composition, NFC, so scripts such as Hangul read normally.
//!
//! Punctuation, spaces and digits are kept as they are, and the fold ignores
//! language rules: under Czech collation `č` is its own letter, but its folded
//! key is still `c`. That is what search wants, and it is why folded keys are
//! not built from a collation.
//!
//! Folding a string that is already folded returns it unchanged. For Latin,
//! Greek and Cyrillic text, folding a prefix of a string gives a prefix of the
//! string's folded key, so prefix search on folded keys works.

use icu_casemap::CaseMapperBorrowed;
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use icu_properties::CodePointMapData;
use icu_properties::props::{CanonicalCombiningClass, GeneralCategory};

/// Version of the folding rules. Stored folded keys are valid only for the
/// version that made them: an index records this number and rebuilds its
/// folded keys when it changes. Bump it whenever the rules above, the table of
/// extra letters or the Unicode data from ICU4X change what `fold` returns
/// (the golden test in this crate fails when that happens).
pub const FOLD_VERSION: u32 = 1;

/// Returns the accent- and case-folded key of `s`. See the module
/// documentation for the rules.
///
/// ```
/// use urdr_collation::fold;
/// assert_eq!(fold("VESMÍR"), "vesmir");
/// assert_eq!(fold("všemír"), fold("vsemir"));
/// ```
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    fold_into(s, &mut out);
    out
}

/// Returns a prefix of `fold(s)` for every string `s` that starts with
/// `prefix`, in any script.
///
/// Folding a prefix does not always give a prefix of the folded whole:
/// the last step, canonical composition, can merge the end of `prefix`
/// with what follows it (Hangul `ᄀ` followed by `ᅡ` composes to `가`).
/// Only the end can change, from the last character that starts a
/// composition (a character of canonical combining class 0) onwards, so
/// this function folds `prefix` and drops that character and everything
/// after it. An exact prefix search reads the folded keys starting with
/// this string and then compares the exact values.
///
/// ```
/// use urdr_collation::{fold, fold_prefix};
/// assert_eq!(fold_prefix("Vše"), "vs");
/// assert!(fold("Všemír").starts_with(&fold_prefix("Vše")));
/// ```
pub fn fold_prefix(prefix: &str) -> String {
    let mut out = fold(prefix);
    let ccc = CodePointMapData::<CanonicalCombiningClass>::new();
    let cut = out
        .char_indices()
        .rev()
        .find(|&(_, c)| ccc.get(c) == CanonicalCombiningClass::NotReordered)
        .map_or(0, |(i, _)| i);
    out.truncate(cut);
    out
}

/// Appends the folded key of `s` to `out`, so callers can reuse a buffer.
pub fn fold_into(s: &str, out: &mut String) {
    if s.is_ascii() {
        // Fast path: ASCII has no marks, and case folding is lowercasing.
        out.extend(s.chars().map(|c| c.to_ascii_lowercase()));
        return;
    }
    // Second path: text in Latin script, whose characters fold one by one
    // (see `Quick`). Anything else takes the full rules.
    let start = out.len();
    let quick = Quick::get();
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c.to_ascii_lowercase());
        } else if let Some(key) = quick.key(c) {
            out.push_str(key);
        } else {
            out.truncate(start);
            fold_slowly(s, out);
            return;
        }
    }
}

/// The folding rules, step by step, for any text.
fn fold_slowly(s: &str, out: &mut String) {
    // Decompose before case folding, because compatibility characters such
    // as `𝕊` decompose to uppercase letters, and again after it, because
    // case folding can add marks (`İ` folds to `i` plus a combining dot).
    let nfkd = DecomposingNormalizerBorrowed::new_nfkd();
    let decomposed = nfkd.normalize(s);
    let folded = CaseMapperBorrowed::new().fold_string(&decomposed);
    let decomposed = nfkd.normalize(&folded);
    let gc = CodePointMapData::<GeneralCategory>::new();
    let mut stripped = String::with_capacity(decomposed.len());
    for c in decomposed.chars() {
        if gc.get(c) == GeneralCategory::NonspacingMark {
            continue;
        }
        match extra_letter(c) {
            Some(replacement) => stripped.push_str(replacement),
            None => stripped.push(c),
        }
    }
    out.push_str(&ComposingNormalizerBorrowed::new_nfc().normalize(&stripped));
}

/// Folded keys of single characters from the blocks that text in Latin
/// script uses besides ASCII, made once by [`fold_slowly`].
///
/// A character has a key here only when its folded key is ASCII, or is
/// the character itself and it is punctuation or a symbol. Then the full
/// rules give a string of such characters the keys of its characters one
/// after another: decomposition and case folding work character by
/// character, the marks that canonical ordering could move are all
/// removed, and no canonical composition starts or ends with ASCII,
/// punctuation or a symbol from these blocks. A unit test checks every
/// key and pairs of keys against [`fold_slowly`].
struct Quick {
    keys: Vec<Option<Box<str>>>,
}

/// The blocks `Quick` covers: Latin-1 Supplement to Combining Diacritical
/// Marks, Latin Extended Additional, and General Punctuation.
const QUICK_BLOCKS: [(u32, u32); 3] = [(0x80, 0x370), (0x1E00, 0x1F00), (0x2000, 0x2070)];

impl Quick {
    fn get() -> &'static Quick {
        static QUICK: std::sync::OnceLock<Quick> = std::sync::OnceLock::new();
        QUICK.get_or_init(Quick::new)
    }

    fn new() -> Quick {
        let gc = CodePointMapData::<GeneralCategory>::new();
        let mut keys = Vec::new();
        for (from, to) in QUICK_BLOCKS {
            for c in (from..to).filter_map(char::from_u32) {
                let mut key = String::new();
                fold_slowly(c.encode_utf8(&mut [0; 4]), &mut key);
                let inert = key.chars().eq([c])
                    && matches!(
                        gc.get(c),
                        GeneralCategory::ConnectorPunctuation
                            | GeneralCategory::DashPunctuation
                            | GeneralCategory::OpenPunctuation
                            | GeneralCategory::ClosePunctuation
                            | GeneralCategory::InitialPunctuation
                            | GeneralCategory::FinalPunctuation
                            | GeneralCategory::OtherPunctuation
                            | GeneralCategory::MathSymbol
                            | GeneralCategory::CurrencySymbol
                            | GeneralCategory::ModifierSymbol
                            | GeneralCategory::OtherSymbol
                    );
                keys.push((key.is_ascii() || inert).then(|| key.into_boxed_str()));
            }
        }
        Quick { keys }
    }

    fn key(&self, c: char) -> Option<&str> {
        let mut base = 0;
        let c = u32::from(c);
        for (from, to) in QUICK_BLOCKS {
            if (from..to).contains(&c) {
                return self.keys.get(base + (c - from) as usize)?.as_deref();
            }
            base += (to - from) as usize;
        }
        None
    }
}

/// Latin letters whose diacritic is part of the letter's shape, so Unicode
/// does not split it off as a mark. Input is already case-folded, so only
/// lowercase forms appear here.
fn extra_letter(c: char) -> Option<&'static str> {
    Some(match c {
        'ł' => "l",
        'ø' => "o",
        'đ' => "d",
        'ð' => "d",
        'ħ' => "h",
        'ŧ' => "t",
        'ı' => "i",
        'ƀ' => "b",
        'ɨ' => "i",
        'ƶ' => "z",
        'æ' => "ae",
        'œ' => "oe",
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use super::*;

    #[test]
    fn folds_czech_accents_and_case() {
        assert_eq!(fold("VESMÍR"), "vesmir");
        assert_eq!(fold("vesmir"), fold("VESMÍR"));
        assert_eq!(fold("všemír"), "vsemir");
        assert_eq!(fold("Říše hvězd"), "rise hvezd");
        assert_eq!(fold("ŽLUŤOUČKÝ KŮŇ"), "zlutoucky kun");
    }

    #[test]
    fn folds_letters_without_separate_accents() {
        assert_eq!(fold("Łódź"), "lodz");
        assert_eq!(fold("Øresund"), "oresund");
        assert_eq!(fold("Đakovo"), "dakovo");
        assert_eq!(fold("Straße"), "strasse");
        assert_eq!(fold("Æsir"), "aesir");
        assert_eq!(fold("ﬁn"), "fin");
        assert_eq!(fold("ＡＢＣ"), "abc");
    }

    #[test]
    fn keeps_punctuation_spaces_and_other_scripts() {
        assert_eq!(fold("nebe a země!"), "nebe a zeme!");
        assert_eq!(fold("e-mail"), "e-mail");
        assert_eq!(fold("한국어"), "한국어");
        assert_eq!(fold("ΣΟΦΊΑ"), "σοφια");
    }

    /// Marks and letters that combine with what is next to them.
    const COMBINING: &str = "aZ0 -.\u{300}\u{301}\u{308}\u{327}\u{345}\u{338}\u{1161}\u{B3E}ÅİΣ가";

    fn quick_chars() -> Vec<char> {
        QUICK_BLOCKS
            .iter()
            .flat_map(|&(from, to)| (from..to).filter_map(char::from_u32))
            .filter(|&c| Quick::get().key(c).is_some())
            .collect()
    }

    fn slowly(s: &str) -> String {
        let mut out = String::new();
        fold_slowly(s, &mut out);
        out
    }

    #[test]
    fn quick_keys_agree_with_the_full_rules() {
        let quick = quick_chars();
        // Most of Latin-1 and Latin Extended-A, all of Czech.
        assert!(quick.len() > 700, "{}", quick.len());
        for c in "áčďéěíňóřšťúůýžÁČĎÉĚÍŇÓŘŠŤÚŮÝŽßłæ„“–…\u{a0}".chars()
        {
            assert!(quick.contains(&c), "{c:?}");
        }
        // Each quick character before every other one, and between the
        // marks and letters that combine.
        for &c in &quick {
            for &n in &quick {
                let s = format!("{c}{n}");
                assert_eq!(fold(&s), slowly(&s), "{s:?}");
            }
            for n in COMBINING.chars() {
                for s in [format!("{c}{n}"), format!("{n}{c}"), format!("{n}{c}{n}")] {
                    assert_eq!(fold(&s), slowly(&s), "{s:?}");
                }
            }
        }
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig::with_cases(2000))]

        #[test]
        fn quick_and_full_rules_agree_on_latin_text(
            s in "[a-zA-Z .\u{80}-\u{36f}\u{1e00}-\u{1eff}\u{2000}-\u{206f}\u{370}-\u{3ff}]{0,16}"
        ) {
            proptest::prop_assert_eq!(fold(&s), slowly(&s), "{:?}", s);
        }
    }

    #[test]
    fn fold_into_appends() {
        let mut out = String::from("x:");
        fold_into("Á", &mut out);
        fold_into("B", &mut out);
        assert_eq!(out, "x:ab");
    }
}
