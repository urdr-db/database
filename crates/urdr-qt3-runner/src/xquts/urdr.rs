//! The Urdr query engine as an XQUTS processor (U-00).
//!
//! Each state's query runs like a QT3 query, with the Update feature on,
//! through [`urdr_xq_exec::evaluate_updating`]. Its pending update list is
//! then applied to the in-memory documents of the test case
//! ([`urdr_xq_update::apply`]), so the next state reads the changed
//! documents; a state that fails changes nothing. Documents stored with
//! `fn:put` are available to `fn:doc` in later states.
//!
//! The engine is schema-aware: a source document that names a schema of
//! the catalog is read validated against it, and `import schema` finds
//! the catalog's schemas by target namespace.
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
use urdr_xml_validate::xsd;
use urdr_xq_analyze::StaticContext;
use urdr_xq_exec::{DynamicContext, Interrupt, VarName, evaluate_updating};
use urdr_xq_syntax::{Language, Version};

use crate::run::{Execution, QueryValue};
use crate::urdr::available::{Available, file_uri};
use crate::urdr::compare::xml_equal;
use crate::urdr::{
    CALL_DEPTH, Failure, MEMORY_LIMIT, Modules, TIME_LIMIT, UrdrProcessor, UrdrValue,
    parse_fragment, schema_of_files,
};

use super::catalog::{Compare, XqutsCatalog, XqutsOutput, XqutsState};
use super::run::{STATIC_TYPING, XQUTS_FEATURES, XqutsProcessor, XqutsRequest};

/// The engine's XQUTS processor.
#[derive(Debug)]
pub struct UrdrXqutsProcessor {
    /// The threads the query of a test may use.
    cores: crate::Cores,
    /// The catalog's schemas, compiled on first use, by ID.
    schemas: HashMap<String, Result<Arc<xsd::Schema>, String>>,
}

impl Default for UrdrXqutsProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl UrdrXqutsProcessor {
    /// A new processor. The query of a test may use as many threads as
    /// a query sent to a server may when nobody set a number
    /// ([`crate::Cores::engine_default`]).
    #[must_use]
    pub fn new() -> Self {
        Self {
            cores: crate::Cores::engine_default(),
            schemas: HashMap::new(),
        }
    }

    /// The same processor with `cores` threads for the query of a test
    /// instead of the engine's default.
    #[must_use]
    pub fn with_cores(mut self, cores: crate::Cores) -> Self {
        self.cores = cores;
        self
    }

    /// The catalog's schema `id`, compiled.
    fn schema(&mut self, catalog: &XqutsCatalog, id: &str) -> Result<Arc<xsd::Schema>, String> {
        self.schemas
            .entry(id.to_owned())
            .or_insert_with(|| match catalog.schemas.get(id) {
                Some(s) => schema_of_files(&catalog.root, std::slice::from_ref(&s.file)),
                None => Err(format!("unknown schema {id}")),
            })
            .clone()
    }

    /// What `import schema` finds: every schema of the catalog that
    /// compiles, by target namespace; and what `import module` finds: the
    /// library modules in the directory of the query `query`, by their
    /// namespaces. The catalog lists no modules; its queries name them
    /// with location hints, relative to themselves.
    fn modules(&mut self, catalog: &XqutsCatalog, query: &Path) -> Modules {
        let mut ids: Vec<&String> = catalog.schemas.keys().collect();
        ids.sort();
        let schemas = ids
            .into_iter()
            .filter_map(|id| {
                let schema = self.schema(catalog, id).ok()?;
                Some((vec![catalog.schemas[id].uri.clone()], schema))
            })
            .collect();
        Modules(library_modules(query), schemas)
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
    /// The source document `file`, validated against `schema` when it
    /// names one.
    fn source(
        &mut self,
        file: &Path,
        schema: Option<Arc<xsd::Schema>>,
    ) -> Result<NodeHandle, String> {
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
        let doc = match schema {
            Some(schema) => xsd::validate(&schema, &doc).map_err(|errors| {
                let first = errors.first().map(ToString::to_string).unwrap_or_default();
                format!("{} is not valid: {first}", file.display())
            })?,
            None => doc,
        };
        self.sources.insert(file.to_path_buf(), doc.clone());
        Ok(doc)
    }

    /// What `fn:doc` reads: stored documents, then the sources read so
    /// far in their latest version, by their `file:` URIs.
    fn available(&self, root: &Path) -> Available {
        let mut documents: HashMap<String, urdr_xdm::SentNode> = self
            .sources
            .iter()
            .map(|(file, doc)| (file_uri(file), doc.to_sent()))
            .collect();
        documents.extend(self.stored.iter().map(|(u, d)| (u.clone(), d.to_sent())));
        Available {
            root: root.to_path_buf(),
            documents,
            ..Available::default()
        }
    }
}

/// The library modules next to `query`: the `.xq` files in its directory
/// that begin with `module namespace p = "uri";`, as `(uri, file)`.
fn library_modules(query: &Path) -> Vec<(String, PathBuf)> {
    let Some(entries) = query.parent().and_then(|d| std::fs::read_dir(d).ok()) else {
        return Vec::new();
    };
    let mut modules: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "xq") && p != query)
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            Some((module_namespace(&text)?, p))
        })
        .collect();
    modules.sort();
    modules
}

/// The namespace a library module declares, from `module namespace p =
/// "uri";` after any comments.
fn module_namespace(text: &str) -> Option<String> {
    let mut rest = text.trim_start();
    while let Some(r) = rest.strip_prefix("(:") {
        rest = r.split_once(":)")?.1.trim_start();
    }
    let rest = rest.strip_prefix("module")?.trim_start();
    let rest = rest.strip_prefix("namespace")?;
    let (_, rest) = rest.split_once('=')?;
    let rest = rest.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let (uri, _) = rest[1..].split_once(quote)?;
    Some(uri.to_owned())
}

fn failure(f: Failure) -> Execution {
    match f {
        Failure::Unsupported(why) => Execution::Unsupported(why),
        Failure::Error(code, message) => Execution::Error { code, message },
    }
}

fn run_state(
    processor: &mut UrdrXqutsProcessor,
    catalog: &XqutsCatalog,
    state: &XqutsState,
    static_typing: bool,
    docs: &mut Documents,
) -> Execution {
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
        // The query of the test runs as a user's query does.
        cores: processor.cores.0,
        ..DynamicContext::default()
    };
    for input in &state.inputs {
        let Some(file) = catalog.sources.get(&input.source) else {
            return Execution::Unsupported(format!("unknown source {}", input.source));
        };
        let value = if input.uri {
            Sequence::one(Item::Atomic(AtomicValue::string(file_uri(file).as_str())))
        } else {
            let schema = match catalog.source_schemas.get(&input.source) {
                Some(id) => match processor.schema(catalog, id) {
                    Ok(s) => Some(s),
                    Err(e) => return Execution::Unsupported(e),
                },
                None => None,
            };
            match docs.source(file, schema) {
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
    let modules = processor.modules(catalog, &state.query);
    let plan = match UrdrProcessor::compile(&query, &sc, &modules) {
        Ok((plan, _)) => plan,
        Err(f) => return failure(f),
    };
    if static_typing && let Err(e) = urdr_xq_plan::check_static_types(&plan) {
        return Execution::Error {
            code: e.prefixed_code(),
            message: e.message,
        };
    }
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
        feature == "schema-aware" || XQUTS_FEATURES.contains(&feature)
    }

    fn run(&mut self, request: &XqutsRequest<'_>) -> Vec<Execution> {
        let mut docs = Documents::default();
        // A test that needs the static typing feature runs with it.
        let static_typing = request
            .group
            .features
            .iter()
            .any(|f| f.supported && f.name == STATIC_TYPING);
        request
            .case
            .states
            .iter()
            .map(|s| run_state(self, request.catalog, s, static_typing, &mut docs))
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

#[cfg(test)]
mod tests {
    use super::module_namespace;

    #[test]
    fn finds_the_namespace_of_a_library_module() {
        assert_eq!(
            module_namespace("(: Name: m :)\n(: x :)\nmodule namespace m1 = \"urn:m\";").as_deref(),
            Some("urn:m")
        );
        assert_eq!(
            module_namespace("module namespace m='urn:n'; declare variable $m:x := 1;").as_deref(),
            Some("urn:n")
        );
        assert_eq!(module_namespace("declare variable $x external; $x"), None);
    }
}
