//! Runs jobs on an eXist-db server through its REST API.
//!
//! The documents and a jobs file are stored in the collection
//! `/db/urdr-difftest` (replaced on every run), and one REST query runs
//! `drivers/exist.xq`, which evaluates every query with
//! `util:eval-with-context` and returns the results as JSON.

use crate::http::{Server, encode_segment};
use crate::{Doc, Job, Outcome, Processor, ProcessorError, escape, jobs_xml, parse_driver_json};

const DRIVER: &str = include_str!("../drivers/exist.xq");
const COLLECTION: &str = "/db/urdr-difftest";

/// An eXist-db server, for example `http://localhost:8080`.
#[derive(Debug)]
pub struct Exist {
    server: Server,
    url: String,
}

impl Exist {
    /// The server at `url` (`http://host:port`), as `user`.
    ///
    /// # Errors
    /// If the URL is not a plain `http://host:port` URL.
    pub fn new(url: &str, user: &str, password: &str) -> Result<Self, ProcessorError> {
        Ok(Self {
            server: Server::new(url, user, password)?,
            url: url.to_owned(),
        })
    }

    fn rest(path: &str) -> String {
        format!("/exist/rest{path}")
    }

    fn put(&self, name: &str, data: &[u8]) -> Result<(), ProcessorError> {
        let path = Self::rest(&format!("{COLLECTION}/{}", encode_segment(name)));
        let (status, body) = self.server.request("PUT", &path, "application/xml", data)?;
        if status == 201 || status == 200 {
            Ok(())
        } else {
            Err(ProcessorError(format!(
                "eXist-db refused {name} ({status}): {}",
                String::from_utf8_lossy(&body)
                    .chars()
                    .take(300)
                    .collect::<String>()
            )))
        }
    }
}

impl Processor for Exist {
    fn name(&self) -> String {
        "eXist-db".to_owned()
    }

    fn run(&mut self, docs: &[Doc], jobs: &[Job<'_>]) -> Result<Vec<Outcome>, ProcessorError> {
        // Start from an empty collection; a missing one is fine.
        self.server
            .request("DELETE", &Self::rest(COLLECTION), "text/plain", b"")
            .map_err(|e| ProcessorError(format!("cannot reach eXist-db at {}: {e}", self.url)))?;
        for d in docs {
            self.put(&d.name, &d.data)?;
        }
        self.put(
            "jobs.xml",
            jobs_xml(docs, jobs, |d| format!("{COLLECTION}/{}", d.name)).as_bytes(),
        )?;
        let mut query = String::from(
            "<query xmlns=\"http://exist.sourceforge.net/NS/exist\" wrap=\"no\"><text>",
        );
        escape(DRIVER, false, &mut query);
        query.push_str(
            "</text><properties><property name=\"method\" value=\"text\"/></properties></query>",
        );
        let (status, body) = self.server.request(
            "POST",
            &Self::rest("/db"),
            "application/xml",
            query.as_bytes(),
        )?;
        let body = String::from_utf8_lossy(&body);
        if status != 200 {
            return Err(ProcessorError(format!(
                "eXist-db driver failed ({status}): {}",
                body.chars().take(500).collect::<String>()
            )));
        }
        parse_driver_json(&body, jobs.len())
    }
}
