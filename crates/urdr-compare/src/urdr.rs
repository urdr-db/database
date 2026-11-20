//! Urdr through its wire protocol (`urdr serve`), with `urdr-client`.
//!
//! The corpus is loaded with [`Client::import_with`], the path `urdr
//! import` takes, compacting at the end as a big import does. Urdr indexes
//! every path and value by itself, so nothing is declared.
//!
//! Lookups name their documents with `fn:collection("<db>/dict")` and
//! `fn:doc("<db>/dict/<file>")` (P1-34), so no context document is set.
//! [`Kind::Exact`] and [`Kind::Prefix`] ignore accents and case, which needs
//! the fold collation (P1-34 b), and [`Kind::Phrase`] needs full-text search
//! from XQuery (FT-03); until those land they are reported as not
//! supported.

use std::path::Path;
use std::time::Duration;

use tokio::runtime::Runtime;
use urdr_client::{Client, Compaction, ConnectOptions, Query};

use crate::workload::{Kind, Lookup};
use crate::{Answer, Database, Error, string_literal};

/// Urdr's accent- and case-insensitive collation (decision `fold-collation`).
const FOLD: &str = "\"urn:urdr:collation:fold\"";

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
            // Full-text search from XQuery comes with FT-03.
            Kind::Phrase => return None,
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
