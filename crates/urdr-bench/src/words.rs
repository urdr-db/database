//! Made-up words that look like Czech, Latin or English.
//!
//! Generated text never contains a word from the fixtures: every word is
//! built from syllables. Each language has a fixed vocabulary of about
//! 40,000 words, so the same word recurs across documents the way real
//! words do, and frequent words are picked more often than rare ones.

use crate::rng::Rng;

/// The language a piece of text is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lang {
    Czech,
    Latin,
    English,
}

impl Lang {
    /// The language for an `xml:lang` value; unknown values read as Czech,
    /// the language of most of the data Urdr is built for.
    pub(crate) fn from_tag(tag: &str) -> Self {
        match tag {
            "lat" | "la" => Self::Latin,
            "eng" | "en" => Self::English,
            _ => Self::Czech,
        }
    }
}

struct Syllables {
    onsets: &'static [&'static str],
    vowels: &'static [&'static str],
    codas: &'static [&'static str],
    single: &'static [&'static str],
}

// Entries repeat to weight common sounds higher.
const CZECH: Syllables = Syllables {
    onsets: &[
        "", "", "b", "č", "d", "h", "ch", "j", "k", "k", "l", "l", "m", "n", "n", "p", "p", "r",
        "ř", "s", "s", "š", "t", "t", "v", "v", "z", "ž", "br", "dr", "hl", "kl", "kr", "ml", "pr",
        "př", "sl", "sm", "sp", "st", "str", "tr", "vl", "zl", "zn", "čt", "šk", "dv",
    ],
    vowels: &[
        "a", "a", "a", "e", "e", "e", "i", "i", "o", "o", "o", "u", "y", "á", "é", "ě", "í", "ý",
        "ů", "ú",
    ],
    codas: &[
        "", "", "", "", "", "n", "k", "l", "t", "st", "m", "s", "ch", "j", "ž", "c",
    ],
    single: &["a", "i", "k", "o", "s", "u", "v", "z"],
};

const LATIN: Syllables = Syllables {
    onsets: &[
        "", "", "b", "c", "c", "d", "f", "g", "h", "l", "m", "m", "n", "p", "qu", "r", "s", "s",
        "t", "t", "v", "pr", "tr", "st", "cr", "gr", "sp",
    ],
    vowels: &["a", "a", "e", "e", "i", "i", "o", "u", "u", "ae"],
    codas: &[
        "", "", "", "s", "m", "t", "n", "r", "nt", "st", "x", "s", "m",
    ],
    single: &["a", "e"],
};

const ENGLISH: Syllables = Syllables {
    onsets: &[
        "", "b", "c", "d", "f", "g", "h", "l", "m", "n", "p", "r", "s", "t", "w", "th", "sh", "st",
        "pr", "tr", "bl", "gr", "wh",
    ],
    vowels: &["a", "e", "e", "i", "o", "u", "ea", "ou", "y", "ai"],
    codas: &[
        "", "", "n", "r", "s", "t", "d", "ng", "nd", "ck", "ll", "st",
    ],
    single: &["a"],
};

/// Longest word kept, in bytes.
const MAX_LEN: usize = 24;
const VOCABULARY: usize = 40_000;

/// A fixed vocabulary for one language, grouped by length in bytes.
pub(crate) struct Words {
    by_len: Vec<Vec<String>>,
}

impl std::fmt::Debug for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n: usize = self.by_len.iter().map(Vec::len).sum();
        write!(f, "Words({n})")
    }
}

impl Words {
    pub(crate) fn new(lang: Lang) -> Self {
        let (syl, seed) = match lang {
            Lang::Czech => (&CZECH, 0x4353),
            Lang::Latin => (&LATIN, 0x4C41),
            Lang::English => (&ENGLISH, 0x454E),
        };
        let mut rng = Rng(seed);
        let mut by_len: Vec<Vec<String>> = vec![Vec::new(); MAX_LEN + 1];
        by_len[1] = syl.single.iter().map(|s| (*s).to_owned()).collect();
        for _ in 0..VOCABULARY {
            // One to five syllables, mostly two or three.
            let n = [1, 2, 2, 2, 3, 3, 3, 4, 4, 5][rng.below(10) as usize];
            let mut w = String::new();
            for _ in 0..n {
                w.push_str(rng.pick(syl.onsets));
                w.push_str(rng.pick(syl.vowels));
            }
            w.push_str(rng.pick(syl.codas));
            if w.len() > 1 && w.len() <= MAX_LEN {
                by_len[w.len()].push(w);
            }
        }
        for bucket in &mut by_len[2..] {
            bucket.sort_unstable();
            bucket.dedup();
            // Spread frequent ranks over the alphabet.
            rng.shuffle(bucket);
        }
        Self { by_len }
    }

    /// A word of about `len` bytes: the bucket of that length, or the
    /// nearest one that has words. Early words in a bucket are picked more
    /// often, so word frequencies are skewed like natural text.
    pub(crate) fn pick(&self, len: usize, rng: &mut Rng) -> &str {
        let len = len.clamp(1, MAX_LEN);
        for d in 0..=MAX_LEN {
            for l in [len.saturating_sub(d), len + d] {
                if let Some(bucket) = self.by_len.get(l).filter(|b| !b.is_empty()) {
                    let n = bucket.len() as u64;
                    let top = rng.below(n) + 1;
                    let i = rng.below(top) as usize;
                    return &bucket[i];
                }
            }
        }
        "a"
    }
}

/// Writes `word` with the letter case of `original`: all capitals,
/// capitalized, or lower case.
pub(crate) fn push_cased(original: &str, word: &str, out: &mut String) {
    let mut letters = original.chars().filter(|c| c.is_alphabetic());
    let first_upper = letters.next().is_some_and(char::is_uppercase);
    let rest_upper = original.chars().filter(|c| c.is_alphabetic()).count() > 1
        && original
            .chars()
            .filter(|c| c.is_alphabetic())
            .all(char::is_uppercase);
    if rest_upper {
        out.extend(word.chars().flat_map(char::to_uppercase));
    } else if first_upper {
        let mut cs = word.chars();
        if let Some(c) = cs.next() {
            out.extend(c.to_uppercase());
            out.push_str(cs.as_str());
        }
    } else {
        out.push_str(word);
    }
}

/// Replaces every word of `text` with a made-up word of about the same
/// length and the same letter case. Spaces, digits and punctuation stay.
pub(crate) fn reword(text: &str, words: &Words, rng: &mut Rng, out: &mut String) {
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_alphabetic() {
            start.get_or_insert(i);
        } else {
            if let Some(s) = start.take() {
                let w = &text[s..i];
                push_cased(w, words.pick(w.len(), rng), out);
            }
            out.push(c);
        }
    }
    if let Some(s) = start {
        let w = &text[s..];
        push_cased(w, words.pick(w.len(), rng), out);
    }
}

/// Plain ASCII onsets for headwords. Each headword syllable is one of
/// these plus one vowel, so the accent-free spelling of a headword spells
/// out its number and no two headwords fold to the same key.
const HEAD_ONSETS: &[&str] = &[
    "", "b", "c", "ch", "d", "h", "j", "k", "l", "m", "n", "p", "r", "s", "t", "v", "z", "br",
    "dr", "hl", "kl", "kr", "ml", "pr", "sl", "sm", "sp", "st", "str", "tr", "vl", "zl",
];
const HEAD_VOWELS: &[char] = &['a', 'e', 'i', 'o', 'u', 'y'];

/// The `n`-th headword: unique even after accents and case are removed,
/// so an accent-insensitive lookup finds exactly one headword.
pub(crate) fn headword(n: u64, rng: &mut Rng) -> String {
    let base = (HEAD_ONSETS.len() * HEAD_VOWELS.len()) as u64;
    // At least three syllables, like most real headwords: shift into the
    // three-digit range. The shift is the same for every `n`, so distinct
    // numbers still spell distinct words.
    let mut k = n + base * base;
    let mut w = String::new();
    while k > 0 {
        let d = (k % base) as usize;
        k /= base;
        let onset = HEAD_ONSETS[d / HEAD_VOWELS.len()];
        match onset {
            "c" | "r" | "s" | "z" if rng.chance(25) => w.push(match onset {
                "c" => 'č',
                "r" => 'ř',
                "s" => 'š',
                _ => 'ž',
            }),
            _ => w.push_str(onset),
        }
        let v = HEAD_VOWELS[d % HEAD_VOWELS.len()];
        let accented = match v {
            'a' => 'á',
            'e' => 'ě',
            'i' => 'í',
            'u' => 'ů',
            'y' => 'ý',
            _ => 'ó',
        };
        w.push(if rng.chance(20) { accented } else { v });
    }
    w
}

/// The accent- and case-free search key of `text`, as in the `search`
/// attribute of the dictionary: `Mléčná dráha` becomes `mlecna_draha`.
pub(crate) fn fold(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars().flat_map(char::to_lowercase) {
        let f = match c {
            'á' => 'a',
            'č' => 'c',
            'ď' => 'd',
            'é' | 'ě' => 'e',
            'í' => 'i',
            'ň' => 'n',
            'ó' => 'o',
            'ř' => 'r',
            'š' => 's',
            'ť' => 't',
            'ú' | 'ů' => 'u',
            'ý' => 'y',
            'ž' => 'z',
            c if c.is_whitespace() => '_',
            c => c,
        };
        if f.is_alphanumeric() || f == '_' {
            out.push(f);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn headwords_fold_to_unique_keys() {
        let mut rng = Rng(1);
        let mut seen = HashSet::new();
        for n in 0..50_000 {
            assert!(
                seen.insert(fold(&headword(n, &mut rng))),
                "duplicate at {n}"
            );
        }
    }

    #[test]
    fn reword_keeps_case_punctuation_and_length() {
        let words = Words::new(Lang::Czech);
        let mut rng = Rng(3);
        let mut out = String::new();
        reword("VESMÍR, (svět kolem nás) 12.", &words, &mut rng, &mut out);
        let shape: String = out
            .chars()
            .map(|c| if c.is_alphabetic() { 'x' } else { c })
            .collect();
        assert!(shape.starts_with('x') && shape.ends_with(" 12."), "{out}");
        let first: String = out.chars().take_while(|c| c.is_alphabetic()).collect();
        assert_eq!(first, first.to_uppercase());
        assert!(out.contains(", (") && out.contains(") 12."), "{out}");
        assert!((out.len() as i64 - 31).abs() <= 6, "{out}");
    }

    #[test]
    fn fold_strips_accents() {
        assert_eq!(fold(" Mléčná dráha "), "mlecna_draha");
        assert_eq!(fold("VESMÍR"), "vesmir");
    }
}
