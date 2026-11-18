//! Element and text statistics of XML documents, to check that generated
//! data keeps the shape of the fixtures.
//!
//! The ratios compared are the ones that drive storage and query cost:
//! elements per KB, the share of bytes that is text, attributes per
//! element, and the share of each common element name among all elements.

use std::collections::BTreeMap;
use std::fmt;

use quick_xml::Reader;
use quick_xml::events::Event;

/// Counts over one or more documents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// Documents counted.
    pub documents: u64,
    /// Total size in bytes.
    pub bytes: u64,
    /// Elements.
    pub elements: u64,
    /// Attributes, not counting namespace declarations.
    pub attributes: u64,
    /// Bytes in text nodes that are not whitespace only.
    pub text_bytes: u64,
    /// Elements per local name.
    pub names: BTreeMap<String, u64>,
}

/// A document that is not well-formed XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not well-formed: {}", self.0)
    }
}

impl std::error::Error for ParseError {}

/// One ratio that differs from the reference by more than the tolerance.
#[derive(Debug, Clone, PartialEq)]
pub struct Deviation {
    /// Which ratio, for example `share of lemma`.
    pub ratio: String,
    /// Its value in the reference.
    pub reference: f64,
    /// Its value in the checked data.
    pub actual: f64,
}

impl fmt::Display for Deviation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {:.4} vs {:.4} in the reference ({:+.1}%)",
            self.ratio,
            self.actual,
            self.reference,
            (self.actual / self.reference - 1.0) * 100.0
        )
    }
}

impl Stats {
    /// The statistics of one document.
    ///
    /// # Errors
    /// If `doc` is not well-formed.
    pub fn of(doc: &[u8]) -> Result<Self, ParseError> {
        let mut s = Self::default();
        s.add(doc)?;
        Ok(s)
    }

    /// Adds one document.
    ///
    /// # Errors
    /// If `doc` is not well-formed; nothing is added then.
    pub fn add(&mut self, doc: &[u8]) -> Result<(), ParseError> {
        let mut d = Self {
            documents: 1,
            bytes: doc.len() as u64,
            ..Self::default()
        };
        let mut reader = Reader::from_reader(doc);
        let mut depth = 0u64;
        let mut roots = 0u64;
        let err = |e: &dyn fmt::Display, r: &Reader<&[u8]>| {
            ParseError(format!("{e} at byte {}", r.buffer_position()))
        };
        loop {
            let ev = reader.read_event().map_err(|e| err(&e, &reader))?;
            match ev {
                Event::Start(ref e) | Event::Empty(ref e) => {
                    if depth == 0 {
                        roots += 1;
                    }
                    if matches!(ev, Event::Start(_)) {
                        depth += 1;
                    }
                    d.elements += 1;
                    let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                    *d.names.entry(name).or_default() += 1;
                    for a in e.attributes() {
                        let a = a.map_err(|e| err(&e, &reader))?;
                        let key = a.key.as_ref();
                        if !(key == b"xmlns" || key.starts_with(b"xmlns:")) {
                            d.attributes += 1;
                        }
                    }
                }
                Event::End(_) => depth = depth.saturating_sub(1),
                Event::Text(ref t) => {
                    if depth == 0 && !t.iter().all(u8::is_ascii_whitespace) {
                        return Err(err(&"text outside the root element", &reader));
                    }
                    if !t.iter().all(u8::is_ascii_whitespace) {
                        d.text_bytes += t.len() as u64;
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        if depth != 0 || roots != 1 {
            return Err(err(&"unclosed or missing root element", &reader));
        }
        self.merge(&d);
        Ok(())
    }

    /// Adds the counts of `other`.
    pub fn merge(&mut self, other: &Self) {
        self.documents += other.documents;
        self.bytes += other.bytes;
        self.elements += other.elements;
        self.attributes += other.attributes;
        self.text_bytes += other.text_bytes;
        for (k, v) in &other.names {
            *self.names.entry(k.clone()).or_default() += v;
        }
    }

    /// Elements per 1,000 bytes.
    #[must_use]
    pub fn elements_per_kb(&self) -> f64 {
        self.elements as f64 * 1000.0 / self.bytes.max(1) as f64
    }

    /// Share of bytes in text nodes.
    #[must_use]
    pub fn text_share(&self) -> f64 {
        self.text_bytes as f64 / self.bytes.max(1) as f64
    }

    /// Attributes per element.
    #[must_use]
    pub fn attributes_per_element(&self) -> f64 {
        self.attributes as f64 / self.elements.max(1) as f64
    }

    /// Share of elements named `name`.
    #[must_use]
    pub fn share(&self, name: &str) -> f64 {
        self.names.get(name).copied().unwrap_or(0) as f64 / self.elements.max(1) as f64
    }

    /// The ratios compared by [`Stats::deviations`]: the overall ratios,
    /// then the share of every element name that makes up at least
    /// `min_share` of the reference's elements.
    #[must_use]
    pub fn ratios(&self, reference: &Self, min_share: f64) -> Vec<(String, f64, f64)> {
        let mut v = vec![
            (
                "elements per KB".to_owned(),
                reference.elements_per_kb(),
                self.elements_per_kb(),
            ),
            (
                "text share".to_owned(),
                reference.text_share(),
                self.text_share(),
            ),
            (
                "attributes per element".to_owned(),
                reference.attributes_per_element(),
                self.attributes_per_element(),
            ),
        ];
        for name in reference.names.keys() {
            let r = reference.share(name);
            if r >= min_share {
                v.push((format!("share of {name}"), r, self.share(name)));
            }
        }
        v
    }

    /// Every ratio (see [`Stats::ratios`]) whose relative difference from
    /// `reference` is more than `tolerance` (0.05 for 5%).
    #[must_use]
    pub fn deviations(&self, reference: &Self, tolerance: f64, min_share: f64) -> Vec<Deviation> {
        self.ratios(reference, min_share)
            .into_iter()
            .filter(|(_, r, a)| (a / r - 1.0).abs() > tolerance)
            .map(|(ratio, reference, actual)| Deviation {
                ratio,
                reference,
                actual,
            })
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    #[test]
    fn counts_a_small_document() {
        let s = Stats::of(b"<?pi x?><a xmlns:x='u' x:b='1'> <x:c>hi</x:c><d/></a>").unwrap();
        assert_eq!((s.elements, s.attributes, s.text_bytes), (3, 1, 2));
        assert_eq!(s.names.get("c"), Some(&1));
    }

    #[test]
    fn rejects_broken_documents() {
        assert!(Stats::of(b"<a><b></a>").is_err());
        assert!(Stats::of(b"<a>").is_err());
        assert!(Stats::of(b"<a/><b/>").is_err());
    }
}
