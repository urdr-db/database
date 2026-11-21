//! Cutting text into words by the Unicode word boundary rules (UAX #29),
//! with a fast path for plain Latin text.
//!
//! The `unicode-segmentation` crate implements the rules for all of
//! Unicode, looking up each character's class in a large table. Most
//! text in the indexes is Latin letters, digits, spaces and common
//! punctuation, for which the rules come down to a few cases: letters and
//! digits join, and some punctuation (`'`, `.`, `:`, `,`, `;`) joins two
//! letters or two digits around it, as in `don't` or `1,000.5`. Text made
//! only of such characters is cut here; anything else goes to the crate.
//! The tests check both give the same words.

use unicode_segmentation::UnicodeSegmentation;

/// The word-boundary class of a character the fast path knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// A letter (`ALetter`).
    Letter,
    /// A digit (`Numeric`).
    Digit,
    /// Joins two letters (`MidLetter`): `:` and `·`.
    MidLetter,
    /// Joins two digits (`MidNum`): `,` and `;`.
    MidNum,
    /// Joins two letters or two digits (`MidNumLet`, `Single_Quote`): `.`,
    /// `'`, `‘` and `’`.
    MidBoth,
    /// Never part of a word: spaces and other punctuation.
    Other,
}

/// The class of `c`, or `None` when the fast path does not know it.
pub(crate) fn class(c: char) -> Option<Class> {
    Some(match c {
        'a'..='z' | 'A'..='Z' => Class::Letter,
        '0'..='9' => Class::Digit,
        ':' | '\u{b7}' => Class::MidLetter,
        ',' | ';' => Class::MidNum,
        '.' | '\'' | '\u{2018}' | '\u{2019}' => Class::MidBoth,
        // `_` joins words (`ExtendNumLet`); other control characters may
        // be `Format`.
        '_' => return None,
        ' ' | '\t' | '\n' | '\r' => Class::Other,
        c if c.is_ascii_punctuation() => Class::Other,
        // Latin-1 and Latin Extended-A letters, without `×` and `÷`.
        '\u{c0}'..='\u{17f}' if c != '\u{d7}' && c != '\u{f7}' => Class::Letter,
        // No-break space, dashes, quotation marks and the ellipsis.
        '\u{a0}' | '\u{2013}' | '\u{2014}' | '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{2026}'
        | '\u{ab}' | '\u{bb}' => Class::Other,
        _ => return None,
    })
}

/// Calls `f` with the byte offset and text of each word of `text`: each
/// piece between word boundaries with a letter or digit in it, in order.
/// `classes` is a buffer.
pub(crate) fn each_word(
    text: &str,
    classes: &mut Vec<(usize, Class)>,
    mut f: impl FnMut(usize, &str),
) {
    classes.clear();
    for (at, c) in text.char_indices() {
        match class(c) {
            Some(k) => classes.push((at, k)),
            None => {
                for (start, word) in text.split_word_bound_indices() {
                    if word.chars().any(char::is_alphanumeric) {
                        f(start, word);
                    }
                }
                return;
            }
        }
    }
    let joins = |i: usize| matches!(classes[i].1, Class::Letter | Class::Digit);
    let end_of = |i: usize| classes.get(i + 1).map_or(text.len(), |c| c.0);
    let mut i = 0;
    while i < classes.len() {
        if !joins(i) {
            i += 1;
            continue;
        }
        let start = classes[i].0;
        // `i` is the word's last character so far.
        loop {
            if i + 1 < classes.len() && joins(i + 1) {
                i += 1;
                continue;
            }
            if i + 2 < classes.len() {
                let (a, mid, b) = (classes[i].1, classes[i + 1].1, classes[i + 2].1);
                let letters = a == Class::Letter
                    && b == Class::Letter
                    && matches!(mid, Class::MidLetter | Class::MidBoth);
                let digits = a == Class::Digit
                    && b == Class::Digit
                    && matches!(mid, Class::MidNum | Class::MidBoth);
                if letters || digits {
                    i += 2;
                    continue;
                }
            }
            break;
        }
        f(start, &text[start..end_of(i)]);
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use proptest::prelude::*;

    use super::*;

    fn fast(text: &str) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        each_word(text, &mut Vec::new(), |at, w| out.push((at, w.to_owned())));
        out
    }

    fn reference(text: &str) -> Vec<(usize, String)> {
        text.split_word_bound_indices()
            .filter(|(_, w)| w.chars().any(char::is_alphanumeric))
            .map(|(at, w)| (at, w.to_owned()))
            .collect()
    }

    /// Every character the fast path knows, in every place a rule looks
    /// at, cuts as the full rules cut.
    #[test]
    fn every_known_character_cuts_as_the_full_rules() {
        let known: Vec<char> = (0..0x2100u32)
            .filter_map(char::from_u32)
            .filter(|&c| class(c).is_some())
            .collect();
        assert!(known.len() > 250, "{}", known.len());
        let others = ['a', 'Ž', '7', '.', ',', ':', '\'', ' ', '-'];
        for &c in &known {
            for &x in &others {
                for &y in &others {
                    for &z in &others {
                        for text in [[x, c, y, z], [z, y, c, x], [c, x, y, z], [z, y, x, c]] {
                            let text: String = text.iter().collect();
                            assert_eq!(fast(&text), reference(&text), "{text:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn words_join_across_the_right_punctuation() {
        let words = |t: &str| fast(t).into_iter().map(|(_, w)| w).collect::<Vec<_>>();
        assert_eq!(
            words("don't stop, 1,000.5 a.b.c a..b"),
            ["don't", "stop", "1,000.5", "a.b.c", "a", "b"]
        );
        assert_eq!(words("a1.b x:y 3:4"), ["a1", "b", "x:y", "3", "4"]);
        assert_eq!(words("„Nebesa“ – země…"), ["Nebesa", "země"]);
        // Text the fast path does not know goes to the full rules.
        assert_eq!(words("snake_case Москва"), ["snake_case", "Москва"]);
    }

    proptest! {
        #[test]
        fn words_match_the_full_rules(
            chars in proptest::collection::vec(prop::sample::select(vec![
                'a', 'b', 'Z', 'á', 'ž', 'Ř', 'ß', '0', '9', ' ', '\n', '\t', '.', ',', ';',
                ':', '\'', '·', '‘', '’', '-', '!', '"', '„', '“', '–', '…', '\u{a0}', '_',
                'ж', '\u{301}', '\u{ad}', '\u{200d}', '😀', 'ǅ',
            ]), 0..24)
        ) {
            let text: String = chars.into_iter().collect();
            prop_assert_eq!(fast(&text), reference(&text));
        }
    }
}
