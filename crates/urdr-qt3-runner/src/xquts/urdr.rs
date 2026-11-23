//! The Urdr query engine as an XQUTS processor (U-00).
//!
//! Each state's query runs like a QT3 query, with the Update feature on,
//! through [`urdr_xq_exec::evaluate_updating`]. Its pending update list is
//! then applied to the in-memory documents of the test case
//! ([`urdr_xq_update::apply`]), so the next state reads the changed
//! documents; a state that fails changes nothing. Documents stored with
//! `fn:put` are available to `fn:doc` in later states.
//!
//! Results are compared as XML: the serialized result and the expected
//! file are both parsed as content of a wrapper element and compared
//! node by node ([`crate::urdr::compare::xml_equal`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use urdr_xdm::{AtomicValue, Item, NodeHandle, Sequence};
use urdr_xml_parse::ParseOptions;
use urdr_xml_parse::tree::parse_tree;
use urdr_xml_serialize::Params;
use urdr_xq_analyze::StaticContext;
use urdr_xq_exec::{DynamicContext, Interrupt, VarName, evaluate_updating};
use urdr_xq_syntax::{Language, Version};

use crate::run::{Execution, QueryValue};
use crate::urdr::available::{Available, file_uri};
use crate::urdr::compare::xml_equal;
use crate::urdr::{
    CALL_DEPTH, Failure, MEMORY_LIMIT, Modules, TIME_LIMIT, UrdrProcessor, UrdrValue,
    parse_fragment,
};

use super::catalog::{Compare, XqutsCatalog, XqutsOutput, XqutsState};
use super::run::{XQUTS_FEATURES, XqutsProcessor, XqutsRequest};

/// The engine's XQUTS processor.
#[derive(Debug, Default)]
pub struct UrdrXqutsProcessor;

impl UrdrXqutsProcessor {
    /// A new processor.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

/// The documents of one test case, as its states change them.
#[derive(Default)]
struct Documents {
    /// Source documents by file, in their latest version.
    sources: HashMap<PathBuf, NodeHandle>,
    /// Documents stored with `fn:put`, by URI.
    stored: HashMap<String, NodeHandle>,
}

impl Documents {
    fn source(&mut self, file: &Path) -> Result<NodeHandle, String> {
        if let Some(d) = self.sources.get(file) {
            return Ok(d.clone());
        }
        let bytes =
            std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        let uri = file_uri(file);
        let doc = parse_tree(
            &bytes,
            ParseOptions {
                base_uri: Some(&uri),
                ..ParseOptions::default()
            },
        )
        .map_err(|e| format!("cannot parse {}: {e}", file.display()))?
        .root_handle();
        self.sources.insert(file.to_path_buf(), doc.clone());
        Ok(doc)
    }

    /// What `fn:doc` reads: stored documents, then the sources read so
    /// far in their latest version, by their `file:` URIs.
    fn available(&self, root: &Path) -> Available {
        let mut documents: HashMap<String, NodeHandle> = self
            .sources
            .iter()
            .map(|(file, doc)| (file_uri(file), doc.clone()))
            .collect();
        documents.extend(self.stored.iter().map(|(u, d)| (u.clone(), d.clone())));
        Available {
            root: root.to_path_buf(),
            documents,
            ..Available::default()
        }
    }
}

fn failure(f: Failure) -> Execution {
    match f {
        Failure::Unsupported(why) => Execution::Unsupported(why),
        Failure::Error(code, message) => Execution::Error { code, message },
    }
}

fn run_state(catalog: &XqutsCatalog, state: &XqutsState, docs: &mut Documents) -> Execution {
    let query = match std::fs::read_to_string(&state.query) {
        Ok(q) => q,
        Err(e) => {
            return Execution::Unsupported(format!("cannot read {}: {e}", state.query.display()));
        }
    };
    let mut sc = StaticContext::new(Language::XQuery, Version::V3_1);
    sc.update = true;
    sc.base_uri = Some(file_uri(&state.query));
    let mut dc = DynamicContext {
        interrupt: Interrupt::with_memory_limit(
            Some(Instant::now() + TIME_LIMIT),
            None,
            Some(MEMORY_LIMIT),
        ),
        max_call_depth: Some(CALL_DEPTH),
        version: sc.version,
        ..DynamicContext::default()
    };
    for input in &state.inputs {
        let Some(file) = catalog.sources.get(&input.source) else {
            return Execution::Unsupported(format!("unknown source {}", input.source));
        };
        let value = if input.uri {
            Sequence::one(Item::Atomic(AtomicValue::string(file_uri(file).as_str())))
        } else {
            match docs.source(file) {
                Ok(d) => Sequence::one(Item::Node(d)),
                Err(e) => return Execution::Unsupported(e),
            }
        };
        // The queries declare their external variables themselves.
        dc.variables.insert(
            VarName {
                namespace: Arc::from(""),
                local: Arc::from(input.variable.as_str()),
            },
            value,
        );
    }
    dc.documents = Some(Arc::new(docs.available(&catalog.root)));
    let plan = match UrdrProcessor::compile(&query, &sc, &Modules::default()) {
        Ok((plan, _)) => plan,
        Err(f) => return failure(f),
    };
    let (result, pul) = match evaluate_updating(&plan, &dc) {
        Ok(r) => r,
        Err(e) => return failure(e.into()),
    };
    let applied = match urdr_xq_update::apply(&pul) {
        Ok(a) => a,
        Err(e) => {
            return Execution::Error {
                code: format!("err:{}", e.code),
                message: e.message,
            };
        }
    };
    for doc in docs.sources.values_mut() {
        if let Some(new) = applied.new_root(doc) {
            *doc = new.clone();
        }
    }
    for (node, uri) in pul.puts() {
        let node = applied.new_node(node).unwrap_or(node).clone();
        match stored_document(&node, uri) {
            Ok(doc) => {
                docs.stored.insert(uri.to_owned(), doc);
            }
            Err(e) => return Execution::Unsupported(e),
        }
    }
    let params = Params {
        omit_xml_declaration: true,
        ..Params::default()
    };
    Execution::Value(Box::new(UrdrValue(result, Ok(params))))
}

/// What `fn:doc(uri)` reads after `fn:put(node, uri)`: the node written
/// out and read back, as a file would be, so an element becomes the
/// document element of a new document.
fn stored_document(node: &NodeHandle, uri: &str) -> Result<NodeHandle, String> {
    let params = Params {
        omit_xml_declaration: true,
        ..Params::default()
    };
    let text = urdr_xml_serialize::serialize(&Sequence::one(Item::Node(node.clone())), &params)
        .map_err(|e| format!("cannot store a node: err:{}", e.code()))?;
    parse_tree(
        text.as_bytes(),
        ParseOptions {
            base_uri: Some(uri),
            ..ParseOptions::default()
        },
    )
    .map(|t| t.root_handle())
    .map_err(|e| format!("cannot read a stored node back: {e}"))
}

impl XqutsProcessor for UrdrXqutsProcessor {
    fn name(&self) -> String {
        "urdr".into()
    }

    fn supports(&self, feature: &str) -> bool {
        XQUTS_FEATURES.contains(&feature)
    }

    fn run(&mut self, request: &XqutsRequest<'_>) -> Vec<Execution> {
        let mut docs = Documents::default();
        request
            .case
            .states
            .iter()
            .map(|s| run_state(request.catalog, s, &mut docs))
            .collect()
    }

    fn compare(&mut self, value: &dyn QueryValue, expected: &XqutsOutput) -> Result<bool, String> {
        let want = std::fs::read_to_string(&expected.file)
            .map_err(|e| format!("cannot read {}: {e}", expected.file.display()))?;
        let got = value.serialize()?;
        // An `XML` result is a whole document: whitespace outside its
        // document element is layout, not content, so both sides are read
        // as documents when they are well-formed ones.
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
