//! The Urdr query engine as an XQFTTS processor (FT-06).
//!
//! Each test's query runs like a QT3 query, on in-memory documents.
//! External variables (`$input-context`) and the context item are bound
//! to the source documents. The stop-word lists and thesauri the test
//! needs are made available by the URI queries name them with, as
//! documents in the database are (maintainer's choice, 24 Nov 2026): a
//! thesaurus as an XML document, a stop-word list as a text resource. A
//! resource whose file is missing on purpose is not made available.
//! Stemming dictionaries are not loaded: English stemming is the
//! engine's own.
//!
//! Results are compared as XML, as for XQUTS.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use urdr_xdm::{Item, NodeHandle, Sequence};
use urdr_xml_parse::ParseOptions;
use urdr_xml_parse::tree::parse_tree;
use urdr_xml_serialize::Params;
use urdr_xq_analyze::StaticContext;
use urdr_xq_exec::{DynamicContext, Interrupt, VarName, evaluate_to_sequence};
use urdr_xq_syntax::{Language, Version};

use crate::run::{Execution, QueryValue};
use crate::urdr::available::{Available, TextResource, file_uri};
use crate::urdr::compare::xml_equal;
use crate::urdr::{
    CALL_DEPTH, Failure, MEMORY_LIMIT, Modules, TIME_LIMIT, UrdrProcessor, UrdrValue,
    parse_fragment,
};

use super::catalog::{AuxKind, Compare, XqfttsCase, XqfttsCatalog, XqfttsOutput};
use super::run::{XqfttsProcessor, XqfttsRequest};

/// The engine's XQFTTS processor.
#[derive(Debug)]
pub struct UrdrXqfttsProcessor {
    /// The threads the query of a test may use.
    cores: crate::Cores,
    /// Parsed source documents by file.
    documents: HashMap<std::path::PathBuf, NodeHandle>,
}

impl Default for UrdrXqfttsProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl UrdrXqfttsProcessor {
    /// A new processor. The query of a test may use as many threads as
    /// a query sent to a server may when nobody set a number
    /// ([`crate::Cores::engine_default`]).
    #[must_use]
    pub fn new() -> Self {
        Self {
            cores: crate::Cores::engine_default(),
            documents: HashMap::new(),
        }
    }

    /// The same processor with `cores` threads for the query of a test
    /// instead of the engine's default.
    #[must_use]
    pub fn with_cores(mut self, cores: crate::Cores) -> Self {
        self.cores = cores;
        self
    }

    fn source(&mut self, file: &Path) -> Result<NodeHandle, String> {
        if let Some(d) = self.documents.get(file) {
            return Ok(d.clone());
        }
        let doc = read_document(file, &file_uri(file))?;
        self.documents.insert(file.to_path_buf(), doc.clone());
        Ok(doc)
    }
}

fn read_document(file: &Path, uri: &str) -> Result<NodeHandle, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    parse_tree(
        &bytes,
        ParseOptions {
            base_uri: Some(uri),
            ..ParseOptions::default()
        },
    )
    .map(|t| t.root_handle())
    .map_err(|e| format!("cannot parse {}: {e}", file.display()))
}

fn failure(f: Failure) -> Execution {
    match f {
        Failure::Unsupported(why) => Execution::Unsupported(why),
        Failure::Error(code, message) => Execution::Error { code, message },
    }
}

/// The documents and text resources a test can read: the suite's files
/// by their `file:` URIs, and its stop-word lists and thesauri by the
/// URIs queries name them with.
fn available(catalog: &XqfttsCatalog, case: &XqfttsCase) -> Result<Available, String> {
    let mut out = Available {
        root: catalog.root.clone(),
        ..Available::default()
    };
    for id in &case.aux {
        let Some(res) = catalog.resources.get(id) else {
            return Err(format!("unknown resource {id}"));
        };
        // `##default` lists and thesauri are the engine's own defaults.
        let Some(uri) = res.uri.as_deref().filter(|u| *u != "##default") else {
            continue;
        };
        if !res.file.exists() {
            continue;
        }
        match res.kind {
            AuxKind::StopWords => {
                out.resources.insert(
                    uri.to_owned(),
                    TextResource {
                        file: res.file.clone(),
                        encoding: None,
                    },
                );
            }
            AuxKind::Thesaurus => {
                out.documents
                    .insert(uri.to_owned(), read_document(&res.file, uri)?.to_sent());
            }
            AuxKind::StemmingDictionary => {}
        }
    }
    Ok(out)
}

impl XqfttsProcessor for UrdrXqfttsProcessor {
    fn name(&self) -> String {
        "urdr".into()
    }

    fn run(&mut self, request: &XqfttsRequest<'_>) -> Execution {
        let (catalog, case) = (request.catalog, request.case);
        let query = match std::fs::read_to_string(&case.query) {
            Ok(q) => q,
            Err(e) => {
                return Execution::Unsupported(format!(
                    "cannot read {}: {e}",
                    case.query.display()
                ));
            }
        };
        let mut sc = StaticContext::new(Language::XQuery, Version::V3_1);
        sc.base_uri = Some(file_uri(&case.query));
        let mut dc = DynamicContext {
            interrupt: Interrupt::with_memory_limit(
                Some(Instant::now() + TIME_LIMIT),
                None,
                Some(MEMORY_LIMIT),
            ),
            max_call_depth: Some(CALL_DEPTH),
            version: sc.version,
            // The query of the test runs as a user's query does.
            cores: self.cores.0,
            ..DynamicContext::default()
        };
        for input in &case.inputs {
            let Some(file) = catalog.sources.get(&input.source) else {
                return Execution::Unsupported(format!("unknown source {}", input.source));
            };
            let doc = match self.source(file) {
                Ok(d) => d,
                Err(e) => return Execution::Unsupported(e),
            };
            // The queries declare their external variables themselves.
            dc.variables.insert(
                VarName {
                    namespace: Arc::from(""),
                    local: Arc::from(input.variable.as_str()),
                },
                Sequence::one(Item::Node(doc)),
            );
        }
        if let Some(source) = &case.context_item {
            let Some(file) = catalog.sources.get(source) else {
                return Execution::Unsupported(format!("unknown source {source}"));
            };
            match self.source(file) {
                Ok(d) => dc.context_item = Some(Item::Node(d)),
                Err(e) => return Execution::Unsupported(e),
            }
        }
        match available(catalog, case) {
            Ok(a) => dc.documents = Some(Arc::new(a)),
            Err(e) => return Execution::Unsupported(e),
        }
        let plan = match UrdrProcessor::compile(&query, &sc, &Modules::default()) {
            Ok((plan, _)) => plan,
            Err(f) => return failure(f),
        };
        let result = match evaluate_to_sequence(&plan, &dc) {
            Ok(r) => r,
            Err(e) => return failure(e.into()),
        };
        let params = Params {
            omit_xml_declaration: true,
            ..Params::default()
        };
        Execution::Value(Box::new(UrdrValue(result, Ok(params))))
    }

    fn compare(&mut self, value: &dyn QueryValue, expected: &XqfttsOutput) -> Result<bool, String> {
        let want = std::fs::read_to_string(&expected.file)
            .map_err(|e| format!("cannot read {}: {e}", expected.file.display()))?;
        let got = value.serialize()?;
        // An `XML` result is a whole document: whitespace outside its
        // document element is layout, not content.
        if expected.compare == Compare::Xml
            && let (Some(want), Some(got)) = (parse_document(&want), parse_document(&got))
        {
            return Ok(xml_equal(&got, &want));
        }
        let want = parse_fragment(&want).map_err(|e| format!("expected result {e}"))?;
        let Ok(got) = parse_fragment(&got) else {
            return Ok(false);
        };
        Ok(xml_equal(&got, &want))
    }
}

/// `text` read as an XML document, if it is a well-formed one.
fn parse_document(text: &str) -> Option<NodeHandle> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    parse_tree(text.as_bytes(), ParseOptions::default())
        .ok()
        .map(|t| t.root_handle())
}
