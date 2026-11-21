//! Unicode normalization for `fn:normalize-unicode` (Functions and
//! Operators 3.1, section 5.4.6).
//!
//! Normalization makes strings that look the same have the same code
//! points: `Å` can be one code point (U+00C5) or `A` followed by a ring
//! (U+0041 U+030A). NFC composes such pairs, NFD splits them, and the
//! "K" forms also replace compatibility characters (`ﬁ` becomes `fi`).

use std::collections::HashSet;
use std::sync::OnceLock;

use icu_normalizer::properties::{
    CanonicalCombiningClassMapBorrowed, CanonicalCompositionBorrowed,
    CanonicalDecompositionBorrowed, Decomposed,
};
use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};

/// A Unicode normalization form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalizationForm {
    /// Canonical composition.
    Nfc,
    /// Canonical decomposition.
    Nfd,
    /// Compatibility composition.
    Nfkc,
    /// Compatibility decomposition.
    Nfkd,
    /// NFC, with a space put in front of a string that starts with a
    /// composing character, so that it stays normalized when appended to
    /// any other normalized string.
    FullyNormalized,
}

impl NormalizationForm {
    /// The form named `name` (`NFC`, `NFD`, `NFKC`, `NFKD` or
    /// `FULLY-NORMALIZED`), ignoring case and surrounding spaces.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.trim().to_ascii_uppercase().as_str() {
            "NFC" => Self::Nfc,
            "NFD" => Self::Nfd,
            "NFKC" => Self::Nfkc,
            "NFKD" => Self::Nfkd,
            "FULLY-NORMALIZED" => Self::FullyNormalized,
            _ => return None,
        })
    }
}

/// Normalizes `s` to `form`.
#[must_use]
pub fn normalize(s: &str, form: NormalizationForm) -> String {
    match form {
        NormalizationForm::Nfc => ComposingNormalizerBorrowed::new_nfc()
            .normalize(s)
            .into_owned(),
        NormalizationForm::Nfd => DecomposingNormalizerBorrowed::new_nfd()
            .normalize(s)
            .into_owned(),
        NormalizationForm::Nfkc => ComposingNormalizerBorrowed::new_nfkc()
            .normalize(s)
            .into_owned(),
        NormalizationForm::Nfkd => DecomposingNormalizerBorrowed::new_nfkd()
            .normalize(s)
            .into_owned(),
        NormalizationForm::FullyNormalized => {
            let nfc = ComposingNormalizerBorrowed::new_nfc().normalize(s);
            match nfc.chars().next() {
                Some(c) if is_composing(c) => format!(" {nfc}"),
                _ => nfc.into_owned(),
            }
        }
    }
}

/// Whether `c` is a composing character: one with a non-zero canonical
/// combining class, or the second character of a primary composite.
fn is_composing(c: char) -> bool {
    CanonicalCombiningClassMapBorrowed::new().get_u8(c) != 0 || second_of_composites().contains(&c)
}

/// The characters that NFC composes with a preceding character, found
/// once by decomposing every code point.
fn second_of_composites() -> &'static HashSet<char> {
    static SET: OnceLock<HashSet<char>> = OnceLock::new();
    SET.get_or_init(|| {
        let decompose = CanonicalDecompositionBorrowed::new();
        let compose = CanonicalCompositionBorrowed::new();
        (0..=0x10_FFFF_u32)
            .filter_map(char::from_u32)
            .filter_map(|c| match decompose.decompose(c) {
                Decomposed::Expansion(a, b) if compose.compose(a, b) == Some(c) => Some(b),
                _ => None,
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms() {
        assert_eq!(normalize("A\u{30A}", NormalizationForm::Nfc), "\u{C5}");
        assert_eq!(normalize("\u{C5}", NormalizationForm::Nfd), "A\u{30A}");
        assert_eq!(normalize("\u{FB01}", NormalizationForm::Nfkc), "fi");
        assert_eq!(normalize("\u{FB01}", NormalizationForm::Nfc), "\u{FB01}");
        assert_eq!(
            NormalizationForm::from_name(" nfkd "),
            Some(NormalizationForm::Nfkd)
        );
        assert_eq!(NormalizationForm::from_name("ZZZ"), None);
    }

    #[test]
    fn fully_normalized_guards_a_leading_composing_character() {
        let f = NormalizationForm::FullyNormalized;
        assert_eq!(normalize("\u{9BE}", f), " \u{9BE}");
        assert_eq!(normalize("\u{301}a", f), " \u{301}a");
        assert_eq!(normalize("blah", f), "blah");
    }
}
