//! Query lists.
//!
//! A query list is a text file of queries, each introduced by a line
//! `(:: name ::)`. The query runs from the next line up to the next such
//! line. Lines before the first marker are ignored, so a file can start
//! with a comment that explains it. Because the marker is an XQuery
//! comment, every query is also valid on its own.

/// A named query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// The name from the `(:: name ::)` line.
    pub name: String,
    /// The query text, trimmed.
    pub text: String,
}

/// Queries for the dictionary documents (Haller fixture and generated).
pub const DICTIONARY: &str = include_str!("../queries/dict.xq");

/// Queries for the TEI documents (Sermo fixture and generated).
pub const TEI: &str = include_str!("../queries/tei.xq");

/// Parses a query list.
#[must_use]
pub fn parse(src: &str) -> Vec<Query> {
    let mut out: Vec<Query> = Vec::new();
    for line in src.lines() {
        let t = line.trim();
        if let Some(name) = t.strip_prefix("(::").and_then(|r| r.strip_suffix("::)")) {
            out.push(Query {
                name: name.trim().to_owned(),
                text: String::new(),
            });
        } else if let Some(q) = out.last_mut() {
            q.text.push_str(line);
            q.text.push('\n');
        }
    }
    for q in &mut out {
        q.text = q.text.trim().to_owned();
    }
    out.retain(|q| !q.text.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn parses_markers() {
        let q =
            parse("(: header :)\n(:: one ::)\ncount(//a)\n\n(:: two ::)\nlet $x := 1\nreturn $x\n");
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].name, "one");
        assert_eq!(q[1].text, "let $x := 1\nreturn $x");
    }

    #[test]
    fn shipped_lists_have_unique_names() {
        for src in [DICTIONARY, TEI] {
            let q = parse(src);
            assert!(q.len() >= 20);
            let names: HashSet<_> = q.iter().map(|q| &q.name).collect();
            assert_eq!(names.len(), q.len());
        }
    }
}
