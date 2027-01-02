//! Thesauri: terms with related terms, for `using thesaurus`.
//!
//! A thesaurus is a list of entries, each a term with related terms and
//! the relationships that tie them (`UF`, `NT`, `broader term`, …), as in
//! ISO 2788 and the W3C test suite's `thesaurus.xsd` format. The host
//! reads the document; this module looks terms up.

use std::collections::{HashMap, HashSet};

use super::meter::word_bytes;
use super::{Meter, R};

/// A related term of an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synonym {
    /// The related term.
    pub term: String,
    /// Its relationships to the entry's term.
    pub relationships: Vec<String>,
}

/// A thesaurus.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Thesaurus {
    /// Related terms by the entry's term, lower-cased.
    entries: HashMap<String, Vec<Synonym>>,
}

/// The short ISO 2788 name of a relationship written out in full, or the
/// name itself.
fn short_name(rel: &str) -> String {
    let lower = rel.trim().to_lowercase();
    let short = match lower.as_str() {
        "use" | "preferred term" => "use",
        "uf" | "used for" | "non-preferred term" | "nonpreferred used for term" => "uf",
        "bt" | "broader term" => "bt",
        "nt" | "narrower term" => "nt",
        "btg" | "broader term generic" => "btg",
        "ntg" | "narrower term generic" => "ntg",
        "btp" | "broader term partitive" => "btp",
        "ntp" | "narrower term partitive" => "ntp",
        "tt" | "top term" | "top terms" => "tt",
        "rt" | "related term" => "rt",
        _ => return lower,
    };
    short.to_owned()
}

impl Thesaurus {
    /// An empty thesaurus.
    #[must_use]
    pub fn new() -> Thesaurus {
        Thesaurus::default()
    }

    /// Adds an entry: `term` and its related terms.
    pub fn add(&mut self, term: &str, synonyms: Vec<Synonym>) {
        self.entries
            .entry(term.trim().to_lowercase())
            .or_default()
            .extend(synonyms);
    }

    /// The terms related to `term` through `relationship` (any, if
    /// `None`) at a depth from `min_levels` to `max_levels`: depth 1 are
    /// the entry's own related terms, depth 2 theirs, and so on. Depth 0
    /// is the term itself. Terms come once each, nearest first.
    ///
    /// # Errors
    /// [`XqftError::Stopped`](super::XqftError::Stopped) if the host
    /// stops the evaluation.
    pub fn lookup(
        &self,
        term: &str,
        relationship: Option<&str>,
        min_levels: u64,
        max_levels: u64,
        meter: &Meter<'_>,
    ) -> R<Vec<String>> {
        let wanted = relationship.map(short_name);
        let start = term.trim().to_lowercase();
        let mut seen: HashSet<String> = HashSet::from([start.clone()]);
        let mut frontier = vec![start];
        let mut out = Vec::new();
        let mut depth = 0u64;
        // A thesaurus can have cycles; each term is visited once, and
        // the depth is bounded by the number of terms anyway.
        while !frontier.is_empty() && depth < max_levels {
            depth += 1;
            let mut next = Vec::new();
            for t in &frontier {
                for s in self.entries.get(t).into_iter().flatten() {
                    meter.work(1 + s.relationships.len())?;
                    let related = match &wanted {
                        None => true,
                        Some(w) => s.relationships.iter().any(|r| short_name(r) == *w),
                    };
                    if !related {
                        continue;
                    }
                    let key = s.term.trim().to_lowercase();
                    if seen.insert(key.clone()) {
                        meter.grow(3 * word_bytes(key.len()))?;
                        if depth >= min_levels {
                            out.push(s.term.trim().to_owned());
                        }
                        next.push(key);
                    }
                }
            }
            frontier = next;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syn(term: &str, rel: &str) -> Synonym {
        Synonym {
            term: term.into(),
            relationships: vec![rel.into()],
        }
    }

    #[test]
    fn lookup_by_relationship_and_depth() {
        let mut t = Thesaurus::new();
        t.add("people", vec![syn("users", "NT"), syn("humans", "UF")]);
        t.add("users", vec![syn("testers", "NT"), syn("people", "BT")]);
        let lookup = |term: &str, relationship: Option<&str>, min, max| {
            t.lookup(term, relationship, min, max, &Meter::unlimited())
                .expect("no limits")
        };
        assert_eq!(
            lookup("People", None, 1, u64::MAX),
            ["users", "humans", "testers"]
        );
        assert_eq!(lookup("people", Some("narrower term"), 1, 1), ["users"]);
        assert_eq!(lookup("people", Some("NT"), 2, 2), ["testers"]);
        assert!(lookup("nobody", None, 1, u64::MAX).is_empty());
    }
}
