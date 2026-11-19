//! Differential testing against reference processors.
//!
//! Layer: test. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! Runs the same queries on the same documents in Urdr and in one or more
//! reference XQuery processors (BaseX, eXist-db) and reports every answer
//! that differs. The reference processors run outside the build: BaseX as
//! a Java jar, eXist-db as a server reached over its REST API. See
//! `docs/testing/difftest.md`. Work package P1-32.
//!
//! - [`queries`] reads the query lists in `queries/`.
//! - [`canonical`] puts serialized nodes in a form where two processors'
//!   output compares equal when the nodes are the same.
//! - [`urdr`], [`basex`] and [`exist`] run jobs on each processor.
//! - [`report`] compares the outcomes.
#![forbid(unsafe_code)]

pub mod basex;
pub mod canonical;
pub mod exist;
mod http;
pub mod queries;
pub mod report;
pub mod urdr;

pub use canonical::canonical;
pub use queries::Query;

/// One result item, as compared between processors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// A node, serialized with the `xml` method and then put in canonical
    /// form ([`canonical`]).
    Node(String),
    /// An atomic value, as its string value.
    Atomic(String),
}

/// What a query gave on one processor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The result items, in order.
    Items(Vec<Item>),
    /// A dynamic or static error, with its code as the processor reports
    /// it. Codes are shown but not compared: reference processors do not
    /// always report the W3C code.
    Error(String),
}

impl Outcome {
    /// Whether two outcomes count as the same answer: the same items in
    /// the same order, or an error on both sides.
    #[must_use]
    pub fn agrees(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Items(a), Self::Items(b)) => a == b,
            (Self::Error(_), Self::Error(_)) => true,
            _ => false,
        }
    }
}

/// A document every processor loads before the queries run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    /// File name, unique across all documents, such as `dict-000001.xml`.
    pub name: String,
    /// The document.
    pub data: Vec<u8>,
}

/// One query to run with one document as the context item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job<'a> {
    /// The document: an index into the document list.
    pub doc: usize,
    /// The query.
    pub query: &'a Query,
}

/// An error from a processor as a whole (not from one query): it could
/// not be started, reached or understood.
#[derive(Debug)]
pub struct ProcessorError(pub String);

impl std::fmt::Display for ProcessorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProcessorError {}

impl From<std::io::Error> for ProcessorError {
    fn from(e: std::io::Error) -> Self {
        Self(e.to_string())
    }
}

/// A processor that can run a batch of jobs.
pub trait Processor {
    /// Short name for reports, such as `BaseX`.
    fn name(&self) -> String;

    /// Loads `docs` and runs every job, returning one outcome per job in
    /// the same order.
    ///
    /// # Errors
    /// If the processor cannot be run at all.
    fn run(&mut self, docs: &[Doc], jobs: &[Job<'_>]) -> Result<Vec<Outcome>, ProcessorError>;
}

/// Writes the jobs as the XML file the reference drivers read:
/// `<jobs><job doc="…"><q>…</q></job>…</jobs>`, where `doc` is what the
/// driver passes to `fn:doc` (from `doc_uri`).
pub(crate) fn jobs_xml(docs: &[Doc], jobs: &[Job<'_>], doc_uri: impl Fn(&Doc) -> String) -> String {
    let mut out = String::from("<jobs>\n");
    for job in jobs {
        out.push_str("<job doc=\"");
        escape(&doc_uri(&docs[job.doc]), true, &mut out);
        out.push_str("\"><q>");
        escape(&job.query.text, false, &mut out);
        out.push_str("</q></job>\n");
    }
    out.push_str("</jobs>\n");
    out
}

/// Escapes `s` for XML text or an attribute value.
pub(crate) fn escape(s: &str, attribute: bool, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\n' if attribute => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}

/// Reads the JSON the reference drivers write: an array with one entry per
/// job, `{"items": [{"node": "<a/>"} | {"atomic": "1"}, …]}` or
/// `{"error": "XPTY0004"}`.
///
/// # Errors
/// If the text is not in that shape.
pub(crate) fn parse_driver_json(text: &str, jobs: usize) -> Result<Vec<Outcome>, ProcessorError> {
    let bad = |what: &str| ProcessorError(format!("unexpected driver output ({what})"));
    let v: serde_json::Value = serde_json::from_str(text.trim())
        .map_err(|e| ProcessorError(format!("driver output is not JSON: {e}")))?;
    let entries = v.as_array().ok_or_else(|| bad("not an array"))?;
    if entries.len() != jobs {
        return Err(bad(&format!("{} results for {jobs} jobs", entries.len())));
    }
    entries
        .iter()
        .map(|e| {
            if let Some(code) = e.get("error") {
                return Ok(Outcome::Error(code.as_str().unwrap_or("?").to_owned()));
            }
            let items = e
                .get("items")
                .and_then(|i| i.as_array())
                .ok_or_else(|| bad("no items"))?;
            items
                .iter()
                .map(|i| {
                    if let Some(n) = i.get("node").and_then(|n| n.as_str()) {
                        Ok(Item::Node(canonical(n)))
                    } else if let Some(a) = i.get("atomic").and_then(|a| a.as_str()) {
                        Ok(Item::Atomic(a.to_owned()))
                    } else {
                        Err(bad("item is neither node nor atomic"))
                    }
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Outcome::Items)
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    #[test]
    fn driver_json() {
        let out = parse_driver_json(
            r#"[{"items":[{"node":"<b x='1'  y=\"2\"/>"},{"atomic":"2"}]},{"error":"XPST0003"}]"#,
            2,
        )
        .unwrap();
        assert_eq!(
            out,
            vec![
                Outcome::Items(vec![
                    Item::Node("<b x=\"1\" y=\"2\"></b>".into()),
                    Item::Atomic("2".into())
                ]),
                Outcome::Error("XPST0003".into())
            ]
        );
        assert!(parse_driver_json("[]", 1).is_err());
    }

    #[test]
    fn jobs_file_escapes() {
        let q = Query {
            name: "q".into(),
            text: "//a[. < 3] & \"x\"".into(),
        };
        let docs = [Doc {
            name: "a&b.xml".into(),
            data: Vec::new(),
        }];
        let x = jobs_xml(&docs, &[Job { doc: 0, query: &q }], |d| d.name.clone());
        assert_eq!(
            x,
            "<jobs>\n<job doc=\"a&amp;b.xml\"><q>//a[. &lt; 3] &amp; \"x\"</q></job>\n</jobs>\n"
        );
    }
}
