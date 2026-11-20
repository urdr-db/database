//! The lookups of the comparison, picked from the corpus.
//!
//! They follow the dictionary workload of `docs/benchmarks.md`, as
//! `urdr-dictbench` times it inside Urdr. Lookups are picked with a fixed
//! seed, so every run and every database gets the same ones.

use std::path::{Path, PathBuf};

/// What a lookup asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// Lemmas equal to a word, ignoring accents and case.
    Exact,
    /// Lemmas starting with three letters, ignoring accents and case, the
    /// first 50 in Czech alphabetical order.
    Prefix,
    /// `subEntry` elements with a `search` attribute equal to a value.
    Path,
    /// Lemmas and examples containing a two-word phrase, the best 20 by
    /// relevance, with the words marked.
    Phrase,
    /// One whole entry, by its `search` attribute, from a named document.
    Fetch,
}

impl Kind {
    /// Every kind, in report order.
    pub const ALL: [Self; 5] = [
        Self::Exact,
        Self::Prefix,
        Self::Path,
        Self::Phrase,
        Self::Fetch,
    ];

    /// Short identifier, for JSON and chart identifiers.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Prefix => "prefix",
            Self::Path => "path",
            Self::Phrase => "phrase",
            Self::Fetch => "fetch",
        }
    }

    /// Description for reports and chart titles.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::Exact => "exact lemma, accent- and case-insensitive",
            Self::Prefix => "lemma prefix, first 50 in Czech order",
            Self::Path => "//subEntry[@search = value]",
            Self::Phrase => "phrase in lemmas and examples, top 20 marked",
            Self::Fetch => "one entry from a named document",
        }
    }
}

/// One lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lookup {
    /// What it asks.
    pub kind: Kind,
    /// The word, prefix, value or phrase: letters and spaces only.
    pub value: String,
    /// For [`Kind::Fetch`], the document's file name.
    pub document: Option<String>,
}

/// A tiny deterministic generator, as in `urdr-dictbench`.
#[derive(Debug)]
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// The corpus's `.xml` files, sorted by name.
///
/// # Errors
/// If `dir` cannot be read.
pub fn corpus_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "xml"))
        .collect();
    files.sort();
    Ok(files)
}

/// The values of every `name="…"` attribute on `<element ` start tags.
fn attribute_values(text: &str, element: &str, name: &str) -> Vec<String> {
    let tag = format!("<{element} ");
    let attr = format!(" {name}=\"");
    let mut out = Vec::new();
    for part in text.split(tag.as_str()).skip(1) {
        let head = part.split('>').next().unwrap_or("");
        if let Some(v) = head.split(attr.as_str()).nth(1) {
            if let Some(end) = v.find('"') {
                out.push(v[..end].to_owned());
            }
        }
    }
    out
}

/// The text of every `<example>` element, with inner tags removed.
fn examples(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in text.split("<example>").skip(1) {
        let body = part.split("</example>").next().unwrap_or("");
        let mut plain = String::new();
        let mut in_tag = false;
        for c in body.chars() {
            match c {
                '<' => in_tag = true,
                '>' => in_tag = false,
                _ if !in_tag => plain.push(c),
                _ => {}
            }
        }
        out.push(plain);
    }
    out
}

/// Two adjacent words of `text` made of letters only, if there are any.
fn phrase(text: &str, rng: &mut Rng) -> Option<String> {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '.' | ':'))
        .filter(|w| !w.is_empty())
        .collect();
    let pairs: Vec<(&str, &str)> = words
        .windows(2)
        .filter(|w| w.iter().all(|w| w.chars().all(char::is_alphabetic)))
        .map(|w| (w[0], w[1]))
        .collect();
    if pairs.is_empty() {
        return None;
    }
    let (a, b) = pairs[rng.below(pairs.len())];
    Some(format!("{a} {b}"))
}

/// `n` lookups of each kind from the corpus files, the same on every run.
///
/// Words are the accent-free headwords in the `search` attributes of
/// `subEntry` elements; phrases are two adjacent words of an `example`;
/// fetches name a document and the `search` attribute of one of its
/// entries.
///
/// # Errors
/// If a file cannot be read.
pub fn pick(files: &[PathBuf], n: usize) -> std::io::Result<Vec<Lookup>> {
    let mut words = Vec::new();
    let mut entries = Vec::new();
    let mut texts = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(f)?;
        let name = f
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        words.extend(
            attribute_values(&text, "subEntry", "search")
                .into_iter()
                .filter(|w| !w.is_empty() && w.chars().all(char::is_alphabetic)),
        );
        entries.extend(
            attribute_values(&text, "entry", "search")
                .into_iter()
                .filter(|w| !w.is_empty() && w.chars().all(char::is_alphabetic))
                .map(|w| (name.clone(), w)),
        );
        texts.extend(examples(&text));
    }
    let mut rng = Rng(0x5EED);
    let mut out = Vec::new();
    if words.is_empty() {
        return Ok(out);
    }
    for _ in 0..n {
        let w = &words[rng.below(words.len())];
        out.push(Lookup {
            kind: Kind::Exact,
            value: w.clone(),
            document: None,
        });
        out.push(Lookup {
            kind: Kind::Prefix,
            value: w.chars().take(3).collect(),
            document: None,
        });
        out.push(Lookup {
            kind: Kind::Path,
            value: w.clone(),
            document: None,
        });
    }
    let mut phrases = 0;
    let mut tries = 0;
    while phrases < n && !texts.is_empty() && tries < n * 20 {
        tries += 1;
        if let Some(p) = phrase(&texts[rng.below(texts.len())], &mut rng) {
            out.push(Lookup {
                kind: Kind::Phrase,
                value: p,
                document: None,
            });
            phrases += 1;
        }
    }
    for _ in 0..n.min(entries.len() * 4) {
        let (doc, w) = &entries[rng.below(entries.len())];
        out.push(Lookup {
            kind: Kind::Fetch,
            value: w.clone(),
            document: Some(doc.clone()),
        });
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    const DOC: &str = r#"<TEI><entry num="1" search="vesmir"><subEntry num="1" search="vesmir">
<lemma>VESMÍR</lemma><example>(člověk je částí <hi>všehomíra</hi>, všemíru)</example>
</subEntry><subEntry num="2" search="obloha"/></entry></TEI>"#;

    #[test]
    fn reads_attributes_and_examples() {
        assert_eq!(
            attribute_values(DOC, "subEntry", "search"),
            ["vesmir", "obloha"]
        );
        assert_eq!(attribute_values(DOC, "entry", "search"), ["vesmir"]);
        assert_eq!(examples(DOC), ["(člověk je částí všehomíra, všemíru)"]);
    }

    #[test]
    fn phrases_are_adjacent_words_of_letters() {
        let mut rng = Rng(1);
        for _ in 0..20 {
            let p = phrase("(člověk je částí všehomíra, všemíru)", &mut rng).unwrap();
            let words: Vec<&str> = p.split(' ').collect();
            assert_eq!(words.len(), 2);
            assert!(
                "člověk je částí všehomíra všemíru".contains(&p),
                "{p} is not adjacent"
            );
        }
        assert_eq!(phrase("(1850)", &mut rng), None);
    }

    #[test]
    fn picks_are_repeatable_and_cover_every_kind() {
        let dir = std::env::temp_dir().join(format!("urdr-compare-pick-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("d1.xml"), DOC).unwrap();
        let files = corpus_files(&dir).unwrap();
        let a = pick(&files, 3).unwrap();
        assert_eq!(a, pick(&files, 3).unwrap());
        for k in Kind::ALL {
            assert_eq!(a.iter().filter(|l| l.kind == k).count(), 3, "{k:?}");
        }
        let prefix = a.iter().find(|l| l.kind == Kind::Prefix).unwrap();
        assert!(prefix.value.chars().count() == 3);
        let fetch = a.iter().find(|l| l.kind == Kind::Fetch).unwrap();
        assert_eq!(fetch.document.as_deref(), Some("d1.xml"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
