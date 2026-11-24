//! Comparing a query word with a word of the text under the match
//! options: case, diacritics, stemming and wildcards.

use rust_stemmers::{Algorithm, Stemmer};

use super::{Case, Options};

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

/// The stem of a word that is already in its compared form. Languages
/// without a stemmer keep the word.
#[must_use]
pub fn stem(key: &str, language: Option<&str>) -> String {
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
        let chars: Vec<char> = text.chars().collect();
        // reach[j]: the first j characters can be matched so far.
        let mut reach = vec![false; chars.len() + 1];
        reach[0] = true;
        for item in &self.items {
            let mut next = vec![false; chars.len() + 1];
            for j in 0..=chars.len() {
                if !reach[j] {
                    continue;
                }
                match item {
                    Item::Char(c) => {
                        if chars.get(j) == Some(c) {
                            next[j + 1] = true;
                        }
                    }
                    Item::Any { min, max } => {
                        let hi = (*max).min(chars.len() - j);
                        for k in *min..=hi {
                            next[j + k] = true;
                        }
                    }
                }
            }
            reach = next;
        }
        reach[chars.len()]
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
    fn wildcards() {
        let w = |p: &str| Wildcard::parse(p).expect("a valid wildcard");
        assert!(w("improv.*").matches("improving"));
        assert!(w("improv.*").matches("improv"));
        assert!(!w("improv.+").matches("improv"));
        assert!(w(".{2,3}t").matches("cat"));
        assert!(!w(".{2,3}t").matches("at"));
        assert!(w("x\\.y").matches("x.y"));
        assert!(!w("x\\.y").matches("xzy"));
        assert!(Wildcard::parse("a.{3,1}").is_none());
        assert!(Wildcard::parse("a\\").is_none());
    }
}
