//! Speed and size comparison of Urdr with eXist-db and BaseX, with MySQL
//! as a relational reference.
//!
//! Layer: test. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! Loads the same generated dictionary into each database through its own
//! bulk-load path, measures the size on disk, then times the same lookups
//! over each server's network interface: Urdr's wire protocol, BaseX's
//! client protocol and eXist-db's REST API. Each database gets the indexes
//! an expert would give it for these lookups. Work package P1-33, decision
//! `database-comparison`; see `docs/testing/comparison.md`.
//!
//! - [`workload`] picks the lookups from the corpus and writes each one as
//!   a query for each database.
//! - [`basex`], [`exist`] and [`urdr`] drive the servers.
//! - [`mysql`] drives MySQL, a relational reference with its own table
//!   shape (decision `mysql-baseline`).
//! - [`stats`] turns timings into percentiles.
//! - [`qt3`] runs the W3C QT3 suite on BaseX and eXist-db through Urdr's
//!   QT3 runner, for reference lines next to Urdr's pass rates.
//! - [`xslt`] runs one stylesheet on files with Urdr's XSLT engine and
//!   times its phases, for the comparison with Saxon-HE
//!   (`docs/testing/xslt-comparison.md`, binary `urdr-xslt-run`).
#![forbid(unsafe_code)]

pub mod basex;
pub mod exist;
pub mod mysql;
pub mod qt3;
pub mod stats;
pub mod urdr;
pub mod workload;
pub mod xslt;

use std::path::Path;
use std::time::Duration;

pub use workload::{Kind, Lookup};

/// Why a database could not be driven.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self(e.to_string())
    }
}

/// One answered query, as the client saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    /// Bytes of the serialized result.
    pub bytes: usize,
    /// The server's own time for the query, where it reports one.
    pub server_time: Option<Duration>,
}

/// A database server driven by the comparison.
pub trait Database {
    /// The name in reports and charts, such as `BaseX`.
    fn name(&self) -> &'static str;

    /// Whether this is a relational reference rather than an XML database:
    /// a different kind of database, reported and charted as such.
    fn relational(&self) -> bool {
        false
    }

    /// Drops the comparison's database, if there is one, and loads every
    /// `.xml` file of `corpus` into a fresh one with the comparison's
    /// indexes, through the database's own bulk-load path. Returns when
    /// the data is stored and indexed.
    ///
    /// # Errors
    /// If the server refuses or cannot be reached.
    fn load(&mut self, corpus: &Path) -> Result<(), Error>;

    /// The query that answers `lookup` in this database's language, or
    /// `None` when the database cannot answer it yet. With `count`, the
    /// query returns only the number of results, for the agreement check.
    fn query_text(&self, lookup: &Lookup, count: bool) -> Option<String>;

    /// Runs a query from [`query_text`](Self::query_text) for `lookup`.
    ///
    /// # Errors
    /// If the query fails or the server cannot be reached.
    fn run(&mut self, lookup: &Lookup, query: &str) -> Result<(String, Answer), Error>;

    /// How the last [`load`](Self::load) split its time, for databases
    /// whose load has separate steps (MySQL: parsing the XML into rows,
    /// then loading them). Empty by default.
    fn load_parts(&self) -> Vec<(&'static str, Duration)> {
        Vec::new()
    }

    /// The database's size as the server reports it, for servers whose
    /// data folder is not measured. `None` by default.
    fn size_bytes(&mut self) -> Option<Result<u64, Error>> {
        None
    }
}

/// Bytes in the files under `dir`, recursively. A missing directory is 0.
#[must_use]
pub fn dir_size(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.filter_map(Result::ok)
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// An XQuery function folding a value the way Urdr's `fold` collation
/// does for this corpus: lower case and accents removed, spaces and
/// punctuation kept. BaseX and eXist-db check their full-text candidates
/// for `exact` and `prefix` against it, so all three compare a lemma's
/// whole string value the same way.
pub const VALUE_FOLD: &str = "declare function local:fold-value($s as xs:string?) as xs:string { \
replace(normalize-unicode(lower-case($s), 'NFD'), '\\p{Mn}', '') };";

/// `s` as an XQuery string literal, in double quotes.
#[must_use]
pub fn string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\"\""),
            '&' => out.push_str("&amp;"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    #[test]
    fn literals_escape_quotes_and_ampersands() {
        assert_eq!(string_literal("a\"b&c"), "\"a\"\"b&amp;c\"");
        assert_eq!(string_literal("žluť"), "\"žluť\"");
    }

    #[test]
    fn dir_size_counts_nested_files() {
        let d = std::env::temp_dir().join(format!("urdr-compare-size-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("a"), [0u8; 10]).unwrap();
        std::fs::write(d.join("sub/b"), [0u8; 5]).unwrap();
        assert_eq!(dir_size(&d), 15);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(dir_size(&d), 0);
    }
}
