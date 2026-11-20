//! Urdr through its wire protocol (`urdr serve`), with `urdr-client`.
//!
//! The corpus is loaded with [`Client::import_with`], the path `urdr
//! import` takes, compacting at the end as a big import does. Urdr indexes
//! every path and value by itself, so nothing is declared.
//!
//! A query reads one stored document, its context document: searching a
//! whole collection needs `fn:collection`, which is not built yet
//! (decision 32). Until it is, only [`Kind::Fetch`] runs in Urdr, and the
//! other lookups are reported as not supported.

use std::path::Path;
use std::time::Duration;

use tokio::runtime::Runtime;
use urdr_client::{Client, Compaction, ConnectOptions, Query};

use crate::workload::{Kind, Lookup};
use crate::{Answer, Database, Error, string_literal};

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
        let body = match lookup.kind {
            Kind::Fetch => format!("//entry[@search = {}]", string_literal(&lookup.value)),
            // These search the whole dictionary: they need fn:collection.
            Kind::Exact | Kind::Prefix | Kind::Path | Kind::Phrase => return None,
        };
        Some(if count {
            format!("count({body})")
        } else {
            body
        })
    }

    fn run(&mut self, lookup: &Lookup, query: &str) -> Result<(String, Answer), Error> {
        let mut q = Query::new(query);
        if let Some(doc) = &lookup.document {
            q = q.context(&self.database, &format!("{}/{doc}", self.collection));
        }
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
