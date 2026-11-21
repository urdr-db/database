//! Urdr through its wire protocol (`urdr serve`), with `urdr-client`.
//!
//! The corpus is loaded with [`Client::import_with`], the path `urdr
//! import` takes, compacting at the end as a big import does. Urdr indexes
//! every path and value by itself; the one index declared is a full-text
//! index on `lemma` and `example` for [`Kind::Phrase`] (FT-03), built after
//! the import.
//!
//! Lookups name their documents with `fn:collection("<db>/dict")` and
//! `fn:doc("<db>/dict/<file>")` (P1-34), so no context document is set.
//! [`Kind::Exact`] and [`Kind::Prefix`] ignore accents and case with the
//! fold collation (P1-34 b); [`Kind::Phrase`] uses `ft:search`.

use std::path::Path;
use std::time::Duration;

use tokio::runtime::Runtime;
use urdr_client::{Client, Compaction, ConnectOptions, Query, v1};

use crate::workload::{Kind, Lookup};
use crate::{Answer, Database, Error, string_literal};

/// Urdr's accent- and case-insensitive collation (decision `fold-collation`).
const FOLD: &str = "\"urn:urdr:collation:fold\"";

/// The words of a text separated by single spaces, for the phrase
/// lookup's own-text check; the fold collation then ignores accents and
/// case, so the check matches as eXist-db's `local:fold` does.
pub const WORDS: &str = "declare function local:words($s as xs:string?) as xs:string { \
normalize-space(replace($s, '[^\\p{L}\\p{N}]+', ' ')) };";

/// The full-text index the phrase lookup uses.
const PHRASE_INDEX: &str = "phrases";

/// The Czech collation for ordering prefix results.
const CZECH: &str = "\"http://www.w3.org/2013/collation/UCA?lang=cs\"";

/// A logged-in Urdr connection.
#[derive(Debug)]
pub struct Urdr {
    runtime: Runtime,
    client: Client,
    database: String,
    collection: String,
}

fn err(e: impl std::fmt::Display) -> Error {
    Error(format!("Urdr: {e}"))
}

impl Urdr {
    /// Connects to `address` (`host:port`), trusting the PEM certificate
    /// `ca` if given, and logs in.
    ///
    /// # Errors
    /// If the server cannot be reached or refuses the login.
    pub fn connect(
        address: &str,
        ca: Option<&Path>,
        user: &str,
        password: &str,
        database: &str,
    ) -> Result<Self, Error> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut options = ConnectOptions::new(address, user, password);
        options.client_name = "urdr-compare".into();
        options.timeout = Duration::from_secs(3600);
        if let Some(ca) = ca {
            options.ca_pem = Some(std::fs::read(ca)?);
        }
        let client = runtime.block_on(Client::connect(&options)).map_err(err)?;
        Ok(Self {
            runtime,
            client,
            database: database.to_owned(),
            collection: "dict".to_owned(),
        })
    }
}

impl Urdr {
    /// The plan Urdr would run `query` with, as `EXPLAIN` prints it.
    ///
    /// # Errors
    /// If the query does not compile or the server cannot be reached.
    pub fn explain(&mut self, query: &str) -> Result<String, Error> {
        self.runtime
            .block_on(self.client.explain(&Query::new(query)))
            .map_err(err)
    }
}

impl Database for Urdr {
    fn name(&self) -> &'static str {
        "Urdr"
    }

    fn load(&mut self, corpus: &Path) -> Result<(), Error> {
        let Self {
            runtime,
            client,
            database,
            collection,
        } = self;
        runtime.block_on(async {
            // A missing database is fine.
            let _ = client.drop_database(database).await;
            client.create_database(database).await.map_err(err)?;
            let report = client
                .import_with(corpus, database, collection, Compaction::Always)
                .await
                .map_err(err)?;
            if let Some((path, e)) = report.failed.first() {
                return Err(Error(format!(
                    "Urdr refused {}: {e} ({} files failed)",
                    path.display(),
                    report.failed.len()
                )));
            }
            // The full-text index the phrase lookup uses, on the elements
            // eXist-db's Lucene index covers, built over the loaded data.
            client
                .create_fulltext_index(v1::CreateFullTextIndex {
                    database: database.clone(),
                    collection: collection.clone(),
                    name: PHRASE_INDEX.into(),
                    units: vec!["//lemma".into(), "//example".into()],
                    language: "cs".into(),
                    ..v1::CreateFullTextIndex::default()
                })
                .await
                .map_err(err)?;
            Ok(())
        })
    }

    fn query_text(&self, lookup: &Lookup, count: bool) -> Option<String> {
        let coll = string_literal(&format!("{}/{}", self.database, self.collection));
        let v = string_literal(&lookup.value);
        let mut prolog = String::new();
        let body = match lookup.kind {
            Kind::Path => format!("collection({coll})//subEntry[@search = {v}]"),
            Kind::Fetch => format!(
                "doc({})//entry[@search = {}]",
                string_literal(&format!(
                    "{}/{}/{}",
                    self.database,
                    self.collection,
                    lookup.document.as_deref()?
                )),
                string_literal(&lookup.value)
            ),
            // The fold collation compares accent- and case-insensitively,
            // on the value index's folded keys (P1-34 b).
            Kind::Exact => {
                prolog = format!("declare default collation {FOLD};");
                format!("collection({coll})//lemma[. = {v}]")
            }
            Kind::Prefix => format!(
                "(for $l in collection({coll})//lemma[starts-with(., {v}, {FOLD})] \
                 order by string($l) collation {CZECH} return $l)[position() le 50]"
            ),
            // The full-text index on lemmas and examples answers the
            // phrase (FT-03). BaseX matches an element's own text nodes,
            // so a filter like eXist-db's keeps Urdr to those matches; the
            // snippet marks the words in the element's whole text.
            Kind::Phrase => {
                let q = string_literal(&format!("\"{}\"", lookup.value));
                prolog = WORDS.to_owned();
                format!(
                    "(ft:search(collection({coll})//lemma | collection({coll})//example, {q})\
                     [some $t in text() satisfies contains(concat(' ', local:words($t), ' '), \
                     concat(' ', local:words({v}), ' '), {FOLD})])\
                     [position() le 20] ! ft:snippet(., {q}, map {{ 'width': 100000 }})"
                )
            }
        };
        Some(if count {
            format!("{prolog} count({body})")
        } else {
            format!("{prolog} {body}")
        })
    }

    fn run(&mut self, _lookup: &Lookup, query: &str) -> Result<(String, Answer), Error> {
        let q = Query::new(query);
        let result = self.runtime.block_on(self.client.query(&q)).map_err(err)?;
        let bytes = result.items.iter().map(|i| i.data.len()).sum();
        let text = result.items.iter().map(urdr_client::Item::text).collect();
        Ok((
            text,
            Answer {
                bytes,
                server_time: Some(Duration::from_micros(result.elapsed_micros)),
            },
        ))
    }
}
