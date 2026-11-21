//! MySQL as a relational reference, over its client protocol (port 3306).
//!
//! MySQL is a different kind of database: it stores rows in tables and
//! cannot query XML. The comparison gives it the shape a developer would
//! choose for this dictionary (decision `mysql-baseline`):
//!
//! - `entry`: one row per `entry` element, with its file name, its
//!   `search` attribute and the element's XML as text;
//! - `lemma`: one row per `lemma` element, with its XML, its string value
//!   and that value folded the way Urdr's `fold` collation folds it
//!   ([`urdr_collation::fold`]), indexed.
//!
//! Loading starts from the same XML files as the XML databases: they are
//! parsed into rows (timed as `shred`), the rows are bulk-loaded with
//! `LOAD DATA LOCAL INFILE`, MySQL's own bulk-load path, and the indexes
//! are built after the load (both timed as `load`). Only `exact`, `prefix`
//! and `fetch` are answered; `path` and `phrase` are not part of the
//! baseline.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, OptsBuilder, WhiteListFsHandler};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::workload::{Kind, Lookup, corpus_files};
use crate::{Answer, Database, Error};

/// The collation that orders prefix results: Czech, accent-insensitive.
const CZECH: &str = "utf8mb4_cs_0900_ai_ci";

/// The tables, created without secondary indexes so the load is fast.
const TABLES: &[&str] = &[
    "CREATE TABLE entry (
        id INT UNSIGNED NOT NULL PRIMARY KEY,
        file VARCHAR(255) NOT NULL,
        search VARCHAR(255) NOT NULL,
        xml MEDIUMTEXT NOT NULL
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
    "CREATE TABLE lemma (
        id INT UNSIGNED NOT NULL PRIMARY KEY,
        folded VARCHAR(700) NOT NULL,
        text VARCHAR(700) NOT NULL COLLATE utf8mb4_cs_0900_ai_ci,
        xml TEXT NOT NULL
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin",
];

/// The indexes the lookups need, built after the load.
const INDEXES: &[&str] = &[
    "ALTER TABLE entry ADD INDEX entry_file_search (file, search)",
    "ALTER TABLE lemma ADD INDEX lemma_folded (folded)",
];

/// A connection to a MySQL server.
pub struct MySql {
    runtime: tokio::runtime::Runtime,
    conn: Conn,
    database: String,
    /// Where the row files are written during the load.
    scratch: PathBuf,
    shred: Duration,
    bulk: Duration,
}

impl std::fmt::Debug for MySql {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MySql")
            .field("database", &self.database)
            .finish_non_exhaustive()
    }
}

fn err(e: impl std::fmt::Display) -> Error {
    Error(format!("MySQL: {e}"))
}

/// The rows of one corpus, as tab-separated files for `LOAD DATA`.
#[derive(Debug, Default)]
pub struct Rows {
    /// `id \t file \t search \t xml` lines.
    pub entries: String,
    /// `id \t folded \t text \t xml` lines.
    pub lemmas: String,
    entry_id: u32,
    lemma_id: u32,
}

/// Appends `s` as one field of a `LOAD DATA` line, escaping backslash,
/// tab, newline, carriage return and zero bytes.
fn field(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            _ => out.push(c),
        }
    }
}

/// The character a predefined entity or character reference stands for.
fn reference(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix('x') {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => n.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

impl Rows {
    /// Adds the `entry` and `lemma` elements of one file.
    ///
    /// # Errors
    /// If the file is not well-formed.
    pub fn add_file(&mut self, file: &str, xml: &str) -> Result<(), Error> {
        let bad = |e: &dyn std::fmt::Display| Error(format!("{file}: {e}"));
        let mut reader = Reader::from_str(xml);
        // (start offset, search) of the open entry.
        let mut entry: Option<(usize, String)> = None;
        // (start offset, string value, depth) of the open lemma.
        let mut lemma: Option<(usize, String, usize)> = None;
        let mut depth = 0usize;
        loop {
            let start = usize::try_from(reader.buffer_position()).unwrap_or(usize::MAX);
            let ev = reader.read_event().map_err(|e| bad(&e))?;
            let end = usize::try_from(reader.buffer_position()).unwrap_or(usize::MAX);
            match ev {
                Event::Start(ref e) | Event::Empty(ref e) => {
                    let empty = matches!(ev, Event::Empty(_));
                    let name = e.local_name();
                    if name.as_ref() == b"entry" && entry.is_none() {
                        let mut search = String::new();
                        for a in e.attributes() {
                            let a = a.map_err(|e| bad(&e))?;
                            if a.key.as_ref() == b"search" {
                                search = a
                                    .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                    .map_err(|e| bad(&e))?
                                    .into_owned();
                            }
                        }
                        if empty {
                            self.push_entry(file, &search, &xml[start..end]);
                        } else {
                            entry = Some((start, search));
                        }
                    } else if name.as_ref() == b"lemma" && lemma.is_none() {
                        if empty {
                            self.push_lemma("", &xml[start..end]);
                        } else {
                            lemma = Some((start, String::new(), depth));
                        }
                    }
                    if !empty {
                        depth += 1;
                    }
                }
                Event::End(ref e) => {
                    depth = depth.saturating_sub(1);
                    let name = e.local_name();
                    if name.as_ref() == b"lemma" && lemma.as_ref().is_some_and(|l| l.2 == depth) {
                        if let Some((s, text, _)) = lemma.take() {
                            self.push_lemma(&text, &xml[s..end]);
                        }
                    } else if name.as_ref() == b"entry" && lemma.is_none() {
                        if let Some((s, search)) = entry.take() {
                            self.push_entry(file, &search, &xml[s..end]);
                        }
                    }
                }
                Event::Text(t) => {
                    if let Some((_, text, _)) = &mut lemma {
                        text.push_str(&t.decode().map_err(|e| bad(&e))?);
                    }
                }
                Event::CData(t) => {
                    if let Some((_, text, _)) = &mut lemma {
                        text.push_str(&t.decode().map_err(|e| bad(&e))?);
                    }
                }
                Event::GeneralRef(r) => {
                    if let Some((_, text, _)) = &mut lemma {
                        let name = r.decode().map_err(|e| bad(&e))?;
                        let c = reference(&name)
                            .ok_or_else(|| bad(&format!("unknown entity &{name};")))?;
                        text.push(c);
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        Ok(())
    }

    fn push_entry(&mut self, file: &str, search: &str, xml: &str) {
        self.entry_id += 1;
        let _ = write!(self.entries, "{}\t", self.entry_id);
        field(file, &mut self.entries);
        self.entries.push('\t');
        field(search, &mut self.entries);
        self.entries.push('\t');
        field(xml, &mut self.entries);
        self.entries.push('\n');
    }

    fn push_lemma(&mut self, text: &str, xml: &str) {
        self.lemma_id += 1;
        let _ = write!(self.lemmas, "{}\t", self.lemma_id);
        field(&urdr_collation::fold(text), &mut self.lemmas);
        self.lemmas.push('\t');
        field(text, &mut self.lemmas);
        self.lemmas.push('\t');
        field(xml, &mut self.lemmas);
        self.lemmas.push('\n');
    }

    /// Number of entry and lemma rows.
    #[must_use]
    pub fn counts(&self) -> (u32, u32) {
        (self.entry_id, self.lemma_id)
    }
}

/// `s` as a MySQL string literal in single quotes. Backslashes and quotes
/// are escaped, so the literal is safe whatever `NO_BACKSLASH_ESCAPES` says.
#[must_use]
pub fn sql_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            '\0' => out.push_str("\\0"),
            _ => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// `s` with `LIKE` wildcards escaped (escape character `!`).
fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '%' | '_' | '!') {
            out.push('!');
        }
        out.push(c);
    }
    out
}

/// The SQL that answers `lookup`, or only counts its results with `count`.
/// `None` for lookups that are not part of the baseline.
#[must_use]
pub fn sql_for(lookup: &Lookup, count: bool) -> Option<String> {
    let folded = urdr_collation::fold(&lookup.value);
    let sql = match lookup.kind {
        Kind::Exact => {
            let what = if count { "COUNT(*)" } else { "xml" };
            format!(
                "SELECT {what} FROM lemma WHERE folded = {}",
                sql_literal(&folded)
            )
        }
        Kind::Prefix => {
            let rows = format!(
                "SELECT xml FROM lemma WHERE folded LIKE {} ESCAPE '!' \
                 ORDER BY text COLLATE {CZECH} LIMIT 50",
                sql_literal(&format!("{}%", like_escape(&folded)))
            );
            if count {
                format!("SELECT COUNT(*) FROM ({rows}) AS first50")
            } else {
                rows
            }
        }
        Kind::Fetch => {
            let what = if count { "COUNT(*)" } else { "xml" };
            format!(
                "SELECT {what} FROM entry WHERE file = {} AND search = {}",
                sql_literal(lookup.document.as_deref()?),
                sql_literal(&lookup.value)
            )
        }
        // Not part of the relational baseline.
        Kind::Path | Kind::Phrase => return None,
    };
    Some(sql)
}

impl MySql {
    /// Connects to `host:port` as `user` and makes sure `database` exists.
    /// Row files for the load are written to `scratch`.
    ///
    /// # Errors
    /// If the server cannot be reached or refuses the login.
    pub fn connect(
        address: &str,
        user: &str,
        password: &str,
        database: &str,
        scratch: &Path,
    ) -> Result<Self, Error> {
        let (host, port) = address
            .rsplit_once(':')
            .and_then(|(h, p)| Some((h.to_owned(), p.parse::<u16>().ok()?)))
            .ok_or_else(|| Error(format!("MySQL address {address:?} is not host:port")))?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let scratch = scratch.join("mysql-rows");
        let opts = OptsBuilder::default()
            .ip_or_hostname(host)
            .tcp_port(port)
            .user(Some(user))
            .pass(Some(password))
            .prefer_socket(false)
            .local_infile_handler(Some(WhiteListFsHandler::new(
                [scratch.join("entry.tsv"), scratch.join("lemma.tsv")]
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect::<Vec<_>>(),
            )));
        let conn = runtime
            .block_on(Conn::new(opts))
            .map_err(|e| Error(format!("cannot reach MySQL at {address}: {e}")))?;
        Ok(Self {
            runtime,
            conn,
            database: database.to_owned(),
            scratch,
            shred: Duration::ZERO,
            bulk: Duration::ZERO,
        })
    }

    fn exec(&mut self, sql: &str) -> Result<(), Error> {
        self.runtime
            .block_on(self.conn.query_drop(sql))
            .map_err(|e| err(format!("{e} in {}", sql.lines().next().unwrap_or(sql))))
    }

    /// Bytes of the database's tablespace files, indexes included.
    ///
    /// # Errors
    /// If the query fails.
    pub fn tablespace_bytes(&mut self) -> Result<u64, Error> {
        let sql = format!(
            "SELECT CAST(COALESCE(SUM(FILE_SIZE), 0) AS UNSIGNED) \
             FROM information_schema.INNODB_TABLESPACES WHERE NAME LIKE {}",
            sql_literal(&format!("{}/%", like_escape(&self.database)))
        );
        let sql = format!("{sql} ESCAPE '!'");
        let v: Option<u64> = self
            .runtime
            .block_on(self.conn.query_first(sql))
            .map_err(err)?;
        Ok(v.unwrap_or(0))
    }
}

impl Database for MySql {
    fn name(&self) -> &'static str {
        "MySQL"
    }

    fn relational(&self) -> bool {
        true
    }

    fn load(&mut self, corpus: &Path) -> Result<(), Error> {
        let db = format!("`{}`", self.database.replace('`', "``"));
        self.exec(&format!("DROP DATABASE IF EXISTS {db}"))?;
        self.exec(&format!(
            "CREATE DATABASE {db} CHARACTER SET utf8mb4 COLLATE utf8mb4_bin"
        ))?;
        self.exec(&format!("USE {db}"))?;
        for t in TABLES {
            self.exec(t)?;
        }

        // Parse the XML into rows.
        let t = Instant::now();
        let mut rows = Rows::default();
        for f in corpus_files(corpus)? {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let text = std::fs::read_to_string(&f)?;
            rows.add_file(name, &text)?;
        }
        std::fs::create_dir_all(&self.scratch)?;
        let entry_file = self.scratch.join("entry.tsv");
        let lemma_file = self.scratch.join("lemma.tsv");
        std::fs::File::create(&entry_file)?.write_all(rows.entries.as_bytes())?;
        std::fs::File::create(&lemma_file)?.write_all(rows.lemmas.as_bytes())?;
        drop(rows);
        self.shred = t.elapsed();

        // Bulk-load the rows, then build the indexes.
        let t = Instant::now();
        for (file, table) in [(&entry_file, "entry"), (&lemma_file, "lemma")] {
            self.exec(&format!(
                "LOAD DATA LOCAL INFILE {} INTO TABLE {table} CHARACTER SET utf8mb4 \
                 FIELDS TERMINATED BY '\\t' ESCAPED BY '\\\\' LINES TERMINATED BY '\\n'",
                sql_literal(&file.to_string_lossy())
            ))?;
        }
        for i in INDEXES {
            self.exec(i)?;
        }
        self.exec("ANALYZE TABLE entry, lemma")?;
        self.bulk = t.elapsed();
        let _ = std::fs::remove_dir_all(&self.scratch);
        Ok(())
    }

    fn load_parts(&self) -> Vec<(&'static str, Duration)> {
        vec![("shred", self.shred), ("load", self.bulk)]
    }

    fn size_bytes(&mut self) -> Option<Result<u64, Error>> {
        Some(self.tablespace_bytes())
    }

    fn query_text(&self, lookup: &Lookup, count: bool) -> Option<String> {
        sql_for(lookup, count)
    }

    fn run(&mut self, _lookup: &Lookup, query: &str) -> Result<(String, Answer), Error> {
        let rows: Vec<String> = self.runtime.block_on(self.conn.query(query)).map_err(err)?;
        let bytes = rows.iter().map(String::len).sum();
        Ok((
            rows.concat(),
            Answer {
                bytes,
                server_time: None,
            },
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    const DOC: &str = "<TEI><entry num=\"1\" search=\"vesmir\"><subEntry num=\"1\" search=\"vesmir\">\
<lemma>VESMÍR <usg>kniž.</usg></lemma><example>a&amp;b\tc</example>\
</subEntry><subEntry num=\"2\"><lemma>Obloha &amp; nebe</lemma></subEntry></entry>\
<entry search=\"x\"/></TEI>";

    #[test]
    fn files_become_entry_and_lemma_rows() {
        let mut rows = Rows::default();
        rows.add_file("d1.xml", DOC).unwrap();
        assert_eq!(rows.counts(), (2, 2));
        let entries: Vec<&str> = rows.entries.lines().collect();
        assert!(entries[0].starts_with("1\td1.xml\tvesmir\t<entry num=\"1\""));
        assert!(entries[0].ends_with("</entry>"));
        assert!(entries[0].contains("a&amp;b\\tc"));
        assert_eq!(entries[1], "2\td1.xml\tx\t<entry search=\"x\"/>");
        let lemmas: Vec<&str> = rows.lemmas.lines().collect();
        assert_eq!(
            lemmas[0],
            "1\tvesmir kniz.\tVESMÍR kniž.\t<lemma>VESMÍR <usg>kniž.</usg></lemma>"
        );
        assert_eq!(
            lemmas[1],
            "2\tobloha & nebe\tObloha & nebe\t<lemma>Obloha &amp; nebe</lemma>"
        );
    }

    #[test]
    fn literals_and_fields_are_escaped() {
        assert_eq!(sql_literal("a'b\\c"), "'a''b\\\\c'");
        assert_eq!(like_escape("50%_!"), "50!%!_!!");
        let mut s = String::new();
        field("a\tb\nc\\d", &mut s);
        assert_eq!(s, "a\\tb\\nc\\\\d");
    }

    #[test]
    fn lookups_become_sql_on_the_folded_column() {
        let exact = Lookup {
            kind: Kind::Exact,
            value: "Vesmír".into(),
            document: None,
        };
        assert_eq!(
            sql_for(&exact, false).unwrap(),
            "SELECT xml FROM lemma WHERE folded = 'vesmir'"
        );
        assert_eq!(
            sql_for(&exact, true).unwrap(),
            "SELECT COUNT(*) FROM lemma WHERE folded = 'vesmir'"
        );
        let prefix = Lookup {
            kind: Kind::Prefix,
            value: "ves".into(),
            document: None,
        };
        let p = sql_for(&prefix, true).unwrap();
        assert!(
            p.starts_with("SELECT COUNT(*) FROM (SELECT xml FROM lemma WHERE folded LIKE 'ves%'")
        );
        assert!(p.ends_with("LIMIT 50) AS first50"));
        let fetch = Lookup {
            kind: Kind::Fetch,
            value: "vesmir".into(),
            document: Some("d1.xml".into()),
        };
        assert_eq!(
            sql_for(&fetch, false).unwrap(),
            "SELECT xml FROM entry WHERE file = 'd1.xml' AND search = 'vesmir'"
        );
        let path = Lookup {
            kind: Kind::Path,
            value: "vesmir".into(),
            document: None,
        };
        assert_eq!(sql_for(&path, false), None);
        assert_eq!(reference("#x41"), Some('A'));
        assert_eq!(reference("#65"), Some('A'));
        assert_eq!(reference("nbsp"), None);
    }
}
