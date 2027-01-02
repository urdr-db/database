//! Comparing a query word with a word of the text under the match
//! options: case, diacritics, stemming and wildcards.

use rust_stemmers::{Algorithm, Stemmer};

use super::{Case, Meter, Options, R};

/// Whether `c` is a combining mark (a diacritic split off by
/// decomposition).
fn is_mark(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A
        | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E
        | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// `s` with its diacritics removed, case kept.
fn strip_diacritics(s: &str) -> String {
    let decomposed = urdr_collation::normalize(s, urdr_collation::NormalizationForm::Nfd);
    let stripped: String = decomposed.chars().filter(|c| !is_mark(*c)).collect();
    urdr_collation::normalize(&stripped, urdr_collation::NormalizationForm::Nfc)
}

/// The form of a word compared under `case` and `diacritics`
/// (`true`: sensitive), before stemming.
#[must_use]
pub fn surface_key(word: &str, case: Case, diacritics: bool) -> String {
    let insensitive = matches!(case, Case::Insensitive);
    match (insensitive, diacritics) {
        (true, false) => urdr_collation::fold(word),
        (true, true) => {
            urdr_collation::normalize(&word.to_lowercase(), urdr_collation::NormalizationForm::Nfc)
        }
        (false, false) => strip_diacritics(word),
        (false, true) => urdr_collation::normalize(word, urdr_collation::NormalizationForm::Nfc),
    }
}

/// The form of a query word under `lowercase` and `uppercase`: the text
/// must then be in that case, so the query word is converted and compared
/// case-sensitively.
#[must_use]
pub fn query_surface(word: &str, case: Case) -> String {
    match case {
        Case::Lowercase => word.to_lowercase(),
        Case::Uppercase => word.to_uppercase(),
        _ => word.to_owned(),
    }
}

/// The Snowball algorithm for a language tag, by its primary subtag.
/// English is the default for text of no known language.
fn algorithm(language: Option<&str>) -> Option<Algorithm> {
    let primary = language
        .unwrap_or("en")
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    Some(match primary.as_str() {
        "en" | "eng" | "none" | "" => Algorithm::English,
        "ar" | "ara" => Algorithm::Arabic,
        "da" | "dan" => Algorithm::Danish,
        "nl" | "nld" | "dut" => Algorithm::Dutch,
        "fi" | "fin" => Algorithm::Finnish,
        "fr" | "fra" | "fre" => Algorithm::French,
        "de" | "deu" | "ger" => Algorithm::German,
        "el" | "ell" | "gre" => Algorithm::Greek,
        "hu" | "hun" => Algorithm::Hungarian,
        "it" | "ita" => Algorithm::Italian,
        "no" | "nor" | "nb" | "nn" => Algorithm::Norwegian,
        "pt" | "por" => Algorithm::Portuguese,
        "ro" | "ron" | "rum" => Algorithm::Romanian,
        "ru" | "rus" => Algorithm::Russian,
        "es" | "spa" => Algorithm::Spanish,
        "sv" | "swe" => Algorithm::Swedish,
        "ta" | "tam" => Algorithm::Tamil,
        "tr" | "tur" => Algorithm::Turkish,
        _ => return None,
    })
}

/// The longest word, in bytes, that is stemmed. No word of a language is
/// near it, and some stemmers take time that grows with the square of the
/// length: a "word" of a million letters took them minutes.
const LONGEST_STEMMED: usize = 1_000;

/// The stem of a word that is already in its compared form. Languages
/// without a stemmer keep the word, and so does a word of more than
/// 1,000 bytes.
#[must_use]
pub fn stem(key: &str, language: Option<&str>) -> String {
    if key.len() > LONGEST_STEMMED {
        return key.to_owned();
    }
    match algorithm(language) {
        Some(a) => Stemmer::create(a).stem(&key.to_lowercase()).into_owned(),
        None => key.to_owned(),
    }
}

/// The key a text word is compared by under `options`.
#[must_use]
pub fn text_key(word: &str, options: &Options) -> String {
    let case = match options.case {
        Case::Insensitive => Case::Insensitive,
        _ => Case::Sensitive,
    };
    let key = surface_key(word, case, options.diacritics_sensitive);
    if options.stemming {
        stem(&key, options.language.as_deref())
    } else {
        key
    }
}

/// The key a query word is compared by under `options` (no wildcards).
#[must_use]
pub fn query_key(word: &str, options: &Options) -> String {
    text_key(&query_surface(word, options.case), options)
}

/// A wildcard pattern: literal characters and `.` with a repetition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wildcard {
    items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Char(char),
    Any { min: usize, max: usize },
}

/// The most memory a letter of a pattern takes while it is parsed: itself
/// and the item it makes.
pub(super) const WILDCARD_BYTES: usize = size_of::<char>() + size_of::<Item>();

impl Wildcard {
    /// Parses a query word with wildcards, already in its compared form
    /// (case and diacritics). `None` if the syntax is wrong (`FTDY0020`).
    #[must_use]
    pub fn parse(word: &str) -> Option<Wildcard> {
        let chars: Vec<char> = word.chars().collect();
        let mut items = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '\\' => {
                    items.push(Item::Char(*chars.get(i + 1)?));
                    i += 2;
                }
                '.' => {
                    i += 1;
                    let (min, max) = match chars.get(i) {
                        Some('?') => {
                            i += 1;
                            (0, 1)
                        }
                        Some('*') => {
                            i += 1;
                            (0, usize::MAX)
                        }
                        Some('+') => {
                            i += 1;
                            (1, usize::MAX)
                        }
                        Some('{') => {
                            let close = chars[i..].iter().position(|c| *c == '}')? + i;
                            let inner: String = chars[i + 1..close].iter().collect();
                            let (a, b) = inner.split_once(',')?;
                            let min: usize = a.trim().parse().ok()?;
                            let max: usize = b.trim().parse().ok()?;
                            if min > max {
                                return None;
                            }
                            i = close + 1;
                            (min, max)
                        }
                        _ => (1, 1),
                    };
                    items.push(Item::Any { min, max });
                }
                c => {
                    items.push(Item::Char(c));
                    i += 1;
                }
            }
        }
        Some(Wildcard { items })
    }

    /// Whether the pattern matches all of `text`.
    #[must_use]
    pub fn matches(&self, text: &str) -> bool {
        // Without limits nothing stops it.
        self.matches_within(text, &Meter::unlimited())
            .unwrap_or(false)
    }

    /// [`Self::matches`], its work counted in `meter`: as many steps as
    /// the pattern has items times the letters of `text`.
    pub(super) fn matches_within(&self, text: &str, meter: &Meter<'_>) -> R<bool> {
        let chars: Vec<char> = text.chars().collect();
        // reach[j]: the first j characters can be matched so far.
        let mut reach = vec![false; chars.len() + 1];
        reach[0] = true;
        let mut next = reach.clone();
        for item in &self.items {
            meter.work(1 + chars.len() / 8)?;
            let mut any = false;
            match item {
                Item::Char(c) => {
                    next[0] = false;
                    for (j, here) in chars.iter().enumerate() {
                        next[j + 1] = reach[j] && here == c;
                        any |= next[j + 1];
                    }
                }
                Item::Any { min, max } => {
                    // The last place reached at least `min` characters
                    // back; an earlier one is only farther away.
                    let mut from: Option<usize> = None;
                    for (j, next) in next.iter_mut().enumerate() {
                        if let Some(back) = j.checked_sub(*min) {
                            if reach[back] {
                                from = Some(back);
                            }
                        }
                        *next = from.is_some_and(|from| j - from <= *max);
                        any |= *next;
                    }
                }
            }
            if !any {
                return Ok(false);
            }
            std::mem::swap(&mut reach, &mut next);
        }
        Ok(reach[chars.len()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(surface_key("Résumé", Case::Insensitive, false), "resume");
        assert_eq!(surface_key("Résumé", Case::Insensitive, true), "résumé");
        assert_eq!(surface_key("Résumé", Case::Sensitive, false), "Resume");
        assert_eq!(stem("improving", None), "improv");
        assert_eq!(stem("dogs", Some("en-US")), "dog");
        assert_eq!(stem("nebesa", Some("cs")), "nebesa");
    }

    #[test]
    fn a_word_too_long_for_a_language_is_not_stemmed() {
        let long = format!("{}dogs", "a".repeat(996));
        assert_eq!(stem(&long, None), long[..999]);
        let longer = format!("a{long}");
        assert_eq!(stem(&longer, None), longer);
        // These two took hours before.
        let word = "ä".repeat(5_000_000);
        assert_eq!(stem(&word, Some("de")), word);
        let word = "\u{b95}".repeat(5_000_000);
        assert_eq!(stem(&word, Some("ta")), word);
    }

    #[test]
    fn wildcards() {
        let w = |p: &str| Wildcard::parse(p).expect("a valid wildcard");
        assert!(w("improv.*").matches("improving"));
        assert!(w("improv.*").matches("improv"));
        assert!(!w("improv.+").matches("improv"));
        assert!(w(".{2,3}t").matches("cat"));
        assert!(!w(".{2,3}t").matches("at"));
        assert!(w("x\\.y").matches("x.y"));
        assert!(!w("x\\.y").matches("xzy"));
        assert!(w(".?.?b").matches("b"));
        assert!(w(".?.?b").matches("aab"));
        assert!(!w(".?.?b").matches("aaab"));
        assert!(w("a.*b.*c").matches("abbbxc"));
        assert!(!w("a.*b.*c").matches("acb"));
        assert!(w(".{1,2}.{2,2}").matches("abc"));
        assert!(!w(".{1,2}.{2,2}").matches("abcde"));
        assert!(w(".*").matches(""));
        assert!(!w(".").matches(""));
        assert!(Wildcard::parse("a.{3,1}").is_none());
        assert!(Wildcard::parse("a\\").is_none());
    }
}
