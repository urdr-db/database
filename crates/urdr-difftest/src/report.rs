//! Compares outcomes and writes the report.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::{Item, Outcome};

/// How Urdr's answer compares with the reference processors'.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Verdict {
    /// Urdr gave the same answer as every reference.
    Agree,
    /// The references agree with each other, but not with Urdr: Urdr
    /// returned different items, or items where the references failed.
    /// Most likely an Urdr bug.
    Differs,
    /// The references agree; Urdr reports the feature as not implemented
    /// yet (`urdr:NIMP0001`).
    Unsupported,
    /// The references agree on a result; Urdr fails with another error.
    Fails,
    /// The references disagree with each other, so there is no single
    /// expected answer.
    RefsDisagree,
}

impl Verdict {
    /// All verdicts, in report order.
    pub const ALL: [Verdict; 5] = [
        Self::Agree,
        Self::Differs,
        Self::Unsupported,
        Self::Fails,
        Self::RefsDisagree,
    ];

    /// A short label for reports.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Agree => "agree",
            Self::Differs => "Urdr differs",
            Self::Unsupported => "not in Urdr yet",
            Self::Fails => "Urdr fails",
            Self::RefsDisagree => "references disagree",
        }
    }

    /// Whether this verdict points at a probable Urdr bug.
    #[must_use]
    pub fn is_bug(self) -> bool {
        matches!(self, Self::Differs | Self::Fails)
    }
}

/// Classifies Urdr's outcome against the references' outcomes.
#[must_use]
pub fn classify(urdr: &Outcome, refs: &[Outcome]) -> Verdict {
    let Some(first) = refs.first() else {
        return Verdict::Agree;
    };
    if !refs.iter().all(|r| r.agrees(first)) {
        return Verdict::RefsDisagree;
    }
    match (urdr, first) {
        _ if urdr.agrees(first) => Verdict::Agree,
        (Outcome::Error(code), Outcome::Items(_)) if code.ends_with("NIMP0001") => {
            Verdict::Unsupported
        }
        (Outcome::Error(_), Outcome::Items(_)) => Verdict::Fails,
        _ => Verdict::Differs,
    }
}

/// One query on one document, on every processor.
#[derive(Debug, Clone)]
pub struct Row {
    /// Corpus name, such as `dict`.
    pub corpus: String,
    /// Query name.
    pub query: String,
    /// Document name.
    pub doc: String,
    /// Urdr's outcome.
    pub urdr: Outcome,
    /// Each reference's name and outcome.
    pub refs: Vec<(String, Outcome)>,
    /// The verdict.
    pub verdict: Verdict,
}

fn short(s: &str) -> String {
    const MAX: usize = 160;
    let s = s.replace('\n', "\\n");
    if s.chars().count() > MAX {
        format!("{}…", s.chars().take(MAX).collect::<String>())
    } else {
        s
    }
}

fn describe(o: &Outcome) -> String {
    match o {
        Outcome::Error(code) => format!("error {code}"),
        Outcome::Items(items) => {
            let shown: Vec<String> = items
                .iter()
                .take(3)
                .map(|i| match i {
                    Item::Atomic(a) => format!("{a:?}"),
                    Item::Node(n) => short(n),
                })
                .collect();
            let more = if items.len() > 3 {
                format!(", … ({} items)", items.len())
            } else {
                String::new()
            };
            format!("[{}{more}]", shown.join(", "))
        }
    }
}

/// The first point where two outcomes differ, for the report.
fn first_difference(a: &Outcome, b: &Outcome) -> String {
    match (a, b) {
        (Outcome::Items(x), Outcome::Items(y)) => {
            if x.len() != y.len() {
                return format!("{} items vs {}", x.len(), y.len());
            }
            match x.iter().zip(y).position(|(p, q)| p != q) {
                Some(i) => {
                    let one = |o: &Item| describe(&Outcome::Items(vec![o.clone()]));
                    format!("item {}: {} vs {}", i + 1, one(&x[i]), one(&y[i]))
                }
                None => "same".to_owned(),
            }
        }
        _ => format!("{} vs {}", describe(a), describe(b)),
    }
}

/// The text report: totals, a line per query, and details for every
/// query where Urdr's answer looks wrong.
#[must_use]
pub fn text(rows: &[Row]) -> String {
    let mut out = String::new();
    let mut totals: BTreeMap<Verdict, usize> = BTreeMap::new();
    for r in rows {
        *totals.entry(r.verdict).or_default() += 1;
    }
    let _ = writeln!(out, "{} query runs", rows.len());
    for v in Verdict::ALL {
        let _ = writeln!(
            out,
            "  {:<20} {}",
            v.label(),
            totals.get(&v).copied().unwrap_or(0)
        );
    }
    // Per query: the verdict for each document.
    let mut by_query: BTreeMap<(&str, &str), Vec<&Row>> = BTreeMap::new();
    for r in rows {
        by_query.entry((&r.corpus, &r.query)).or_default().push(r);
    }
    let _ = writeln!(out, "\nPer query (documents per verdict):");
    for ((corpus, query), rs) in &by_query {
        let mut counts: BTreeMap<Verdict, usize> = BTreeMap::new();
        for r in rs {
            *counts.entry(r.verdict).or_default() += 1;
        }
        let summary: Vec<String> = counts
            .iter()
            .map(|(v, n)| format!("{} {n}", v.label()))
            .collect();
        let _ = writeln!(out, "  {corpus}/{query}: {}", summary.join(", "));
    }
    let interesting: Vec<&Row> = rows
        .iter()
        .filter(|r| r.verdict.is_bug() || r.verdict == Verdict::RefsDisagree)
        .collect();
    if !interesting.is_empty() {
        let _ = writeln!(out, "\nDetails (first document per query):");
        let mut seen = std::collections::HashSet::new();
        for r in interesting {
            if !seen.insert((&r.corpus, &r.query)) {
                continue;
            }
            let _ = writeln!(
                out,
                "\n  {}/{} on {} — {}",
                r.corpus,
                r.query,
                r.doc,
                r.verdict.label()
            );
            let _ = writeln!(out, "    Urdr: {}", describe(&r.urdr));
            for (name, o) in &r.refs {
                let _ = writeln!(out, "    {name}: {}", describe(o));
            }
            if let (Verdict::Differs, Some((name, o))) = (r.verdict, r.refs.first()) {
                let _ = writeln!(
                    out,
                    "    first difference from {name}: {}",
                    first_difference(&r.urdr, o)
                );
            }
        }
    }
    out
}

/// The report as JSON, one object per row.
#[must_use]
pub fn json(rows: &[Row]) -> serde_json::Value {
    let outcome = |o: &Outcome| match o {
        Outcome::Error(code) => serde_json::json!({ "error": code }),
        Outcome::Items(items) => serde_json::json!({
            "items": items.iter().map(|i| match i {
                Item::Atomic(a) => serde_json::json!({ "atomic": a }),
                Item::Node(n) => serde_json::json!({ "node": n }),
            }).collect::<Vec<_>>()
        }),
    };
    serde_json::Value::Array(
        rows.iter()
            .map(|r| {
                let mut refs = serde_json::Map::new();
                for (name, o) in &r.refs {
                    refs.insert(name.clone(), outcome(o));
                }
                serde_json::json!({
                    "corpus": r.corpus,
                    "query": r.query,
                    "doc": r.doc,
                    "verdict": r.verdict.label(),
                    "urdr": outcome(&r.urdr),
                    "references": refs,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(v: &[&str]) -> Outcome {
        Outcome::Items(v.iter().map(|s| Item::Atomic((*s).to_owned())).collect())
    }

    #[test]
    fn verdicts() {
        let e = |c: &str| Outcome::Error(c.to_owned());
        assert_eq!(
            classify(&items(&["1"]), &[items(&["1"]), items(&["1"])]),
            Verdict::Agree
        );
        assert_eq!(
            classify(&items(&["2"]), &[items(&["1"]), items(&["1"])]),
            Verdict::Differs
        );
        assert_eq!(
            classify(&items(&["2"]), &[e("X"), e("Y")]),
            Verdict::Differs
        );
        assert_eq!(classify(&e("XPST0003"), &[e("X")]), Verdict::Agree);
        assert_eq!(
            classify(&e("urdr:NIMP0001"), &[items(&[])]),
            Verdict::Unsupported
        );
        assert_eq!(classify(&e("err:XPTY0004"), &[items(&[])]), Verdict::Fails);
        assert_eq!(
            classify(&items(&["1"]), &[items(&["1"]), items(&["2"])]),
            Verdict::RefsDisagree
        );
    }

    #[test]
    fn report_mentions_differences() {
        let rows = vec![Row {
            corpus: "dict".into(),
            query: "count".into(),
            doc: "a.xml".into(),
            urdr: items(&["2"]),
            refs: vec![("BaseX".into(), items(&["3"]))],
            verdict: Verdict::Differs,
        }];
        let t = text(&rows);
        assert!(t.contains("dict/count on a.xml"), "{t}");
        assert!(t.contains("item 1: [\"2\"] vs [\"3\"]"), "{t}");
        assert_eq!(json(&rows)[0]["verdict"], "Urdr differs");
    }
}
