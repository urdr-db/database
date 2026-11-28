//! The Urdr query engine as a QT3 [`Processor`] (P1-03).
//!
//! A test query goes through the same steps as a query sent to the server:
//! parse and analyze (`urdr-xq-analyze`), plan (`urdr-xq-plan`) and
//! evaluate (`urdr-xq-exec`). Source documents are parsed into in-memory
//! trees (`urdr-xml-parse`) and cached, since many tests share them.
//!
//! Grading: the expected values in the catalog are XPath expressions, which
//! the engine evaluates; comparing them with the result (`assert-eq`,
//! `assert-deep-eq`, `assert-permutation`, `assert-xml`) is done by
//! [`compare`], independent of the engine. `assert` and `assert-type` are
//! XPath by nature and run on the engine with `$result` bound.
//!
//! A query that uses a feature the engine does not have yet
//! (`urdr:NIMP0001`) is reported as unsupported, never as an error, so it
//! cannot pass a test that expects "any error".

pub(crate) mod available;
pub use available::{folder_files, uri_path};
pub mod compare;
pub(crate) mod transform;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use urdr_xdm::{Item, NodeHandle, Sequence};
use urdr_xml_parse::ParseOptions;
use urdr_xml_parse::tree::{Tree, parse_tree};
use urdr_xml_serialize::Params;
use urdr_xml_validate::xsd;
use urdr_xq_analyze::{
    ExpandedName, ModuleResolver, OutputDeclarations, SchemaImportError, StaticContext,
    analyze_program, output_declarations,
};
use urdr_xq_exec::{
    DynamicContext, DynamicError, Interrupt, ModuleSource, VarName, evaluate_to_sequence,
};
use urdr_xq_plan::{LowerOptions, Op, lower_with};
use urdr_xq_syntax::{Language, Version};

use crate::catalog::{self, Assertion, Environment, Expected};
use crate::run::{Execution, Processor, QueryValue, TestRequest};
use crate::spec::Spec;

/// Optional features the engine offers, named as in QT3 (invariant 12).
/// Static analysis is tested with the first four, the language features.
/// XSLT is not offered; static typing and XPath 1.0 compatibility mode
/// are chosen per test.
pub const FEATURES: &[&str] = &[
    "moduleImport",
    "higherOrderFunctions",
    "serialization",
    "fn-load-xquery-module",
    // Source documents keep DTD attribute defaults and ID/IDREF types.
    "infoset-dtd",
    // UCA collations with their options, and other collation URIs than
    // the codepoint collation.
    "simple-uca-fallback",
    "advanced-uca-fallback",
    "non_unicode_codepoint_collation",
    // The environment's default collection.
    "non_empty_sequence_collection",
    // The namespace axis of XPath (XQuery has none).
    "namespace-axis",
    // Schema awareness (SA-05 to SA-07): `import schema`, the `validate`
    // expression, and typed values of validated documents.
    "schemaImport",
    "schemaValidation",
    "typedData",
    // `fn:transform` with Urdr's XSLT 3.0 processor, as the engine offers
    // it.
    "fn-transform-XSLT",
    "fn-transform-XSLT30",
    // IANA time zone names in the `$place` of `fn:format-dateTime`, from
    // the IANA database Urdr carries.
    "olson-timezone",
    // `xs:decimal` keeps every digit (`urdr_xdm::Decimal`).
    "arbitraryPrecisionDecimal",
    // A collection URI that names a folder holds its documents.
    "directory-as-collection-uri",
];

/// The namespace of the functions, and of the XML form of JSON.
const FN_NAMESPACE: &str = "http://www.w3.org/2005/xpath-functions";

/// The suite's schema for the XML form of JSON, relative to the catalog.
const JSON_SCHEMA: &str = "fn/json-to-xml/schema-for-json.xsd";

/// The static typing feature, which tests may run with or without.
const STATIC_TYPING: &str = "staticTyping";

/// XPath 1.0 compatibility mode, which tests may run with or without.
const XPATH1_COMPATIBILITY: &str = "xpath-1.0-compatibility";

/// How long one test query may run.
pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(10);

/// Memory one test may hold in collected values, so a runaway query fails
/// that test instead of exhausting the CI runner's memory.
pub(crate) const MEMORY_LIMIT: usize = 256 * 1024 * 1024;

/// How deeply function calls may nest: far more than the engine's
/// default. The runners' threads have a 1 GB stack: one level of a
/// runaway recursion through an XSLT key (test `error-0640a`) takes
/// about 30 KB in a release build, so 20 000 levels need about 600 MB.
pub(crate) const CALL_DEPTH: usize = 20_000;

/// The engine's processor.
#[derive(Debug)]
pub struct UrdrProcessor {
    /// The threads the query of a test may use.
    cores: crate::Cores,
    /// Parsed source documents by file.
    documents: HashMap<(PathBuf, Option<String>), Result<Arc<Tree>, String>>,
    /// Schemas built from environments' schema documents, by files.
    schemas: HashMap<Vec<PathBuf>, Result<Arc<xsd::Schema>, String>>,
    /// Validated source documents, by file and schema files, so that a
    /// document keeps its node identity across the tests that share it.
    validated: HashMap<(PathBuf, Vec<PathBuf>), Result<NodeHandle, String>>,
    /// Namespaces of the environment of the last test, for checks.
    namespaces: Vec<(String, String)>,
}

/// The schema documents of an environment, and those they include or
/// import, read from the suite's files. Each file is read once, so an
/// include cycle gives the same tree; files outside the suite are not read.
struct SchemaFiles<'a> {
    root: &'a Path,
    read: RefCell<HashMap<PathBuf, NodeHandle>>,
}

impl SchemaFiles<'_> {
    fn read(&self, file: &Path) -> Result<NodeHandle, String> {
        let file = file.canonicalize().map_err(|e| e.to_string())?;
        if let Some(root) = self.read.borrow().get(&file) {
            return Ok(root.clone());
        }
        let bytes = std::fs::read(&file).map_err(|e| e.to_string())?;
        let uri = available::file_uri(&file);
        let tree = parse_tree(
            &bytes,
            ParseOptions {
                base_uri: Some(&uri),
                xml11: true,
                ..ParseOptions::default()
            },
        )
        .map_err(|e| e.to_string())?;
        self.read.borrow_mut().insert(file, tree.root_handle());
        Ok(tree.root_handle())
    }
}

/// The schema compiled from the suite's schema documents `files` (at
/// least one), with the documents they include or import.
pub(crate) fn schema_of_files(root: &Path, files: &[PathBuf]) -> Result<Arc<xsd::Schema>, String> {
    let found = SchemaFiles {
        root,
        read: RefCell::default(),
    };
    let mut roots = Vec::new();
    for file in files {
        roots.push(
            found
                .read(file)
                .map_err(|e| format!("{}: {e}", file.display()))?,
        );
    }
    // Assertions in a schema run the engine's XPath.
    xsd::load_with_xpath(&roots, &found, Arc::new(urdr_xq_exec::SchemaXPath))
        .map(Arc::new)
        .map_err(|e| format!("schema {}: {e}", files[0].display()))
}

impl xsd::SchemaResolver for SchemaFiles<'_> {
    fn resolve(
        &self,
        base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<NodeHandle>, String> {
        let (Some(base), Some(location)) = (base, location) else {
            return Ok(None);
        };
        if location.contains(':') {
            return Ok(None);
        }
        let Some(dir) =
            available::uri_path(base).and_then(|b| Path::new(&b).parent().map(Path::to_path_buf))
        else {
            return Ok(None);
        };
        let Some(location) = available::percent_decode(location) else {
            return Ok(None);
        };
        let Ok(file) = dir.join(location).canonicalize() else {
            return Ok(None);
        };
        let inside = self
            .root
            .canonicalize()
            .is_ok_and(|root| file.starts_with(root));
        if !inside {
            return Ok(None);
        }
        self.read(&file).map(Some)
    }
}

/// A query result, with the serialization parameters its query declares
/// (or the error setting them raised, reported when the result is
/// serialized).
#[derive(Debug)]
pub struct UrdrValue(pub Sequence, pub Result<Params, String>);

impl QueryValue for UrdrValue {
    fn count(&self) -> usize {
        self.0.len()
    }

    fn as_boolean(&self) -> Option<bool> {
        match self.0.as_singleton()? {
            Item::Atomic(a) => match a.payload() {
                urdr_xdm::Payload::Boolean(b)
                    if a.type_annotation() == urdr_xdm::AtomicType::Boolean =>
                {
                    Some(*b)
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn string_value(&self) -> String {
        self.0
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                Item::Node(n) => n.string_value(),
                // Function items have no string value; the check fails.
                _ => "(function item)".to_owned(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn serialize(&self) -> Result<String, String> {
        let params = self.1.clone()?;
        let text = urdr_xml_serialize::serialize(&self.0, &params)
            .map_err(|e| format!("err:{}", e.code()))?;
        // The byte order mark is part of the file the test reads back.
        Ok(if params.byte_order_mark {
            format!("\u{feff}{text}")
        } else {
            text
        })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// Library modules of a test case, by namespace.
#[derive(Debug, Clone, Default)]
pub(crate) struct Modules(
    pub(crate) Vec<(String, PathBuf)>,
    /// The schemas `import schema` finds, with the target namespaces of
    /// their documents: the environment's, and the schema for the XML
    /// form of JSON, which the catalog expects the driver to know.
    pub(crate) Vec<(Vec<String>, Arc<xsd::Schema>)>,
);

impl Modules {
    fn sources(&self, namespace: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|(uri, _)| uri == namespace)
            .filter_map(|(_, file)| std::fs::read_to_string(file).ok())
            .collect()
    }
}

impl ModuleResolver for Modules {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.sources(namespace)
    }

    /// The environment's schema, when one of its documents has the
    /// namespace as its target namespace; location hints are not followed.
    fn schema(
        &self,
        namespace: &str,
        _locations: &[String],
    ) -> Result<Option<Arc<xsd::Schema>>, SchemaImportError> {
        Ok(self
            .1
            .iter()
            .find(|(uris, _)| uris.iter().any(|u| u == namespace))
            .map(|(_, s)| Arc::clone(s)))
    }
}

/// The same modules and schemas for `fn:load-xquery-module`.
impl ModuleSource for Modules {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.sources(namespace)
    }

    fn schema(
        &self,
        namespace: &str,
        locations: &[String],
    ) -> Result<Option<Arc<xsd::Schema>>, SchemaImportError> {
        ModuleResolver::schema(self, namespace, locations)
    }
}

fn qname(lexical: &str, namespaces: &[(String, String)]) -> ExpandedName {
    match lexical.split_once(':') {
        Some((p, l)) => {
            let uri = namespaces
                .iter()
                .rev()
                .find(|(prefix, _)| prefix == p)
                .map(|(_, u)| u.clone())
                .unwrap_or_default();
            ExpandedName::new(uri, l)
        }
        None => ExpandedName::new("", lexical),
    }
}

fn var_name(n: &ExpandedName) -> VarName {
    VarName {
        namespace: Arc::from(n.ns.as_str()),
        local: Arc::from(n.local.as_str()),
    }
}

/// Why a test cannot be run or what it raised.
pub(crate) enum Failure {
    /// A feature the engine lacks.
    Unsupported(String),
    /// A static or dynamic error with its prefixed code.
    Error(String, String),
}

impl From<DynamicError> for Failure {
    fn from(e: DynamicError) -> Self {
        if e.code == "NIMP0001" {
            Failure::Unsupported(e.message)
        } else {
            Failure::Error(e.prefixed_code(), e.message)
        }
    }
}

fn plan_error(e: urdr_xq_plan::PlanError) -> Failure {
    if e.code == "NIMP0001" {
        Failure::Unsupported(e.message)
    } else {
        Failure::Error(e.prefixed_code(), e.message)
    }
}

impl Default for UrdrProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl UrdrProcessor {
    /// A processor with an empty document cache. The query of a test
    /// may use as many threads as a query sent to a server may when
    /// nobody set a number ([`crate::Cores::engine_default`]).
    #[must_use]
    pub fn new() -> Self {
        Self {
            cores: crate::Cores::engine_default(),
            documents: HashMap::new(),
            schemas: HashMap::new(),
            validated: HashMap::new(),
            namespaces: Vec::new(),
        }
    }

    /// The same processor with `cores` threads for the query of a test
    /// instead of the engine's default.
    #[must_use]
    pub fn with_cores(mut self, cores: crate::Cores) -> Self {
        self.cores = cores;
        self
    }

    fn document(&mut self, file: &Path) -> Result<NodeHandle, String> {
        self.document_at(file, None)
    }

    /// The document in `file`, with `uri` as its base and document URI
    /// (its `file:` URI if `None`).
    fn document_at(&mut self, file: &Path, uri: Option<&str>) -> Result<NodeHandle, String> {
        let tree = self
            .documents
            .entry((file.to_path_buf(), uri.map(str::to_owned)))
            .or_insert_with(|| {
                let bytes = std::fs::read(file)
                    .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
                let uri = uri.map_or_else(|| available::file_uri(file), str::to_owned);
                parse_tree(
                    &bytes,
                    ParseOptions {
                        base_uri: Some(&uri),
                        // Documents that declare XML 1.1 are read as 1.1.
                        xml11: true,
                        ..ParseOptions::default()
                    },
                )
                .map_err(|e| format!("cannot parse {}: {e}", file.display()))
            })
            .clone()?;
        Ok(tree.root_handle())
    }

    /// The schema for the XML form of JSON, for `import schema` of the
    /// functions namespace.
    fn json_schema(&mut self, root: &Path) -> Option<(Vec<String>, Arc<xsd::Schema>)> {
        let json = catalog::Schema {
            uri: Some(FN_NAMESPACE.to_owned()),
            file: None,
            role: None,
            xsd_version: None,
        };
        let (_, schema) = self.schema(&[json], root).ok()?;
        Some((vec![FN_NAMESPACE.to_owned()], schema))
    }

    /// The schema built from an environment's schema documents.
    fn schema(
        &mut self,
        schemas: &[catalog::Schema],
        root: &Path,
    ) -> Result<(Vec<PathBuf>, Arc<xsd::Schema>), Failure> {
        let mut files = Vec::new();
        for s in schemas {
            match (&s.file, s.uri.as_deref()) {
                (Some(f), _) => files.push(f.clone()),
                // The schema for the XML that fn:json-to-xml makes, which
                // the catalog names by its namespace only and expects the
                // driver or the processor to know. The suite ships it.
                (None, Some(FN_NAMESPACE)) => files.push(root.join(JSON_SCHEMA)),
                (None, _) => return Err(Failure::Unsupported("a schema without a file".into())),
            }
        }
        let schema = self
            .schemas
            .entry(files.clone())
            .or_insert_with(|| schema_of_files(root, &files))
            .clone()
            .map_err(Failure::Unsupported)?;
        Ok((files, schema))
    }

    /// A source document, validated when the environment asks for it.
    fn source(
        &mut self,
        file: &Path,
        validation: Option<&str>,
        schema: Option<&(Vec<PathBuf>, Arc<xsd::Schema>)>,
    ) -> Result<NodeHandle, Failure> {
        let doc = self
            .document(file)
            .map_err(|e| Failure::Error("err:FODC0002".into(), e))?;
        match validation {
            None | Some("skip") => Ok(doc),
            Some("strict") => {
                let Some((files, schema)) = schema else {
                    return Err(Failure::Unsupported(
                        "validation without a schema in the environment".into(),
                    ));
                };
                self.validated
                    .entry((file.to_path_buf(), files.clone()))
                    .or_insert_with(|| {
                        xsd::validate(schema, &doc).map_err(|errors| {
                            let messages: Vec<String> =
                                errors.iter().take(3).map(ToString::to_string).collect();
                            format!("{}: {}", file.display(), messages.join("; "))
                        })
                    })
                    .clone()
                    // A document the validator cannot type is not the
                    // test's fault, and must never pass a test that expects
                    // an error.
                    .map_err(Failure::Unsupported)
            }
            Some(other) => Err(Failure::Unsupported(format!("{other} validation"))),
        }
    }

    /// Compiles `query` in `static_context`.
    pub(crate) fn compile(
        query: &str,
        static_context: &StaticContext,
        modules: &Modules,
    ) -> Result<(Op, OutputDeclarations), Failure> {
        let base_uri = static_context.base_uri.as_deref();
        let program = analyze_program(query, static_context, modules)
            .map_err(|e| Failure::Error(format!("err:{}", e.code()), e.message().to_owned()))?;
        let outputs = output_declarations(&program.main, static_context);
        let mut namespaces = static_context.namespaces.clone();
        if !static_context.default_element_namespace.is_empty() {
            namespaces.push((
                String::new(),
                static_context.default_element_namespace.clone(),
            ));
        }
        Ok((
            lower_with(
                &program.main,
                &LowerOptions {
                    namespaces: &namespaces,
                    base_uri,
                    default_collation: static_context.default_collation.as_deref(),
                    libraries: &program.libraries,
                    places: &[],
                    schemas: &program.schemas,
                    collations: &host_collations(&static_context.collations),
                    no_builtin_schemas: false,
                    strip_keeps_ids: false,
                    typed_copy_clauses: false,
                    rising_maps: None,
                    documents: 0,
                },
            )
            .map_err(plan_error)?,
            outputs,
        ))
    }

    /// Evaluates an XPath expression of the catalog (a parameter value or
    /// an expected result), with `variables` bound.
    fn xpath(
        &self,
        expr: &str,
        variables: &[(&str, Sequence)],
        context_item: Option<Item>,
    ) -> Result<Sequence, Failure> {
        let mut sc = StaticContext::new(Language::XPath, Version::V3_1);
        sc.namespaces.extend(self.namespaces.iter().cloned());
        for (name, _) in variables {
            sc.variables.push(ExpandedName::new("", *name));
        }
        let (plan, _) = Self::compile(expr, &sc, &Modules::default())?;
        // An expression of the catalog is not what is under test, so it
        // stays on one thread whatever the processor was told: a check
        // must not differ with the machine it runs on.
        let mut dc = DynamicContext {
            context_item,
            interrupt: Interrupt::with_memory_limit(
                Some(Instant::now() + TIME_LIMIT),
                None,
                Some(MEMORY_LIMIT),
            ),
            max_call_depth: Some(CALL_DEPTH),
            ..DynamicContext::default()
        };
        for (name, value) in variables {
            dc.variables.insert(
                VarName {
                    namespace: Arc::from(""),
                    local: Arc::from(*name),
                },
                value.clone(),
            );
        }
        Ok(evaluate_to_sequence(&plan, &dc)?)
    }

    /// The items a collection's query gives: XPath 3.1 with the static
    /// base URI `base_uri`, reading what `available` holds.
    fn collection_query(
        &self,
        expr: &str,
        base_uri: Option<&str>,
        available: available::Available,
    ) -> Result<Sequence, Failure> {
        let mut sc = StaticContext::new(Language::XPath, Version::V3_1);
        sc.namespaces.extend(self.namespaces.iter().cloned());
        sc.base_uri = base_uri.map(str::to_owned);
        let (plan, _) = Self::compile(expr, &sc, &Modules::default())?;
        // On one thread, as every expression of the catalog (`xpath`).
        let dc = DynamicContext {
            interrupt: Interrupt::with_memory_limit(
                Some(Instant::now() + TIME_LIMIT),
                None,
                Some(MEMORY_LIMIT),
            ),
            max_call_depth: Some(CALL_DEPTH),
            documents: Some(Arc::new(available)),
            ..DynamicContext::default()
        };
        Ok(evaluate_to_sequence(&plan, &dc)?)
    }

    fn run(
        &mut self,
        request: &TestRequest<'_>,
    ) -> Result<(Sequence, Result<Params, String>), Failure> {
        let language = if request.spec.code().starts_with("XP") {
            Language::XPath
        } else {
            Language::XQuery
        };
        let env = request.environment;
        let mut sc = StaticContext::new(language, language_version(request.spec));
        // A test that needs XML 1.1, and cannot run with 1.0, runs with it.
        let xml11 = request
            .test_set
            .dependencies
            .iter()
            .chain(&request.test_case.dependencies)
            .any(|d| {
                d.kind == "xml-version"
                    && d.satisfied
                    && d.value.split_whitespace().all(|v| v == "1.1")
            });
        sc.xml11 = xml11;
        self.namespaces = env
            .map(|e| {
                e.namespaces
                    .iter()
                    .map(|n| (n.prefix.clone(), n.uri.clone()))
                    .collect()
            })
            .unwrap_or_default();
        // An empty prefix sets the default element namespace.
        for (prefix, uri) in &self.namespaces {
            if prefix.is_empty() {
                sc.default_element_namespace.clone_from(uri);
            } else {
                sc.namespaces.push((prefix.clone(), uri.clone()));
            }
        }
        let mut dc = DynamicContext {
            interrupt: Interrupt::with_memory_limit(
                Some(Instant::now() + TIME_LIMIT),
                None,
                Some(MEMORY_LIMIT),
            ),
            max_call_depth: Some(CALL_DEPTH),
            // The query of the test runs as a user's query does.
            cores: self.cores.0,
            // A test may ask for another default language.
            default_language: request
                .test_set
                .dependencies
                .iter()
                .chain(&request.test_case.dependencies)
                .find(|d| d.kind == "default-language" && d.satisfied)
                .map(|d| d.value.trim().to_owned()),
            xml11,
            version: sc.version,
            // A test that needs XPath 1.0 compatibility mode runs in it.
            xpath1_compatibility: request
                .test_set
                .dependencies
                .iter()
                .chain(&request.test_case.dependencies)
                .any(|d| {
                    d.kind == "feature"
                        && d.satisfied
                        && d.value
                            .split_whitespace()
                            .any(|v| v == XPATH1_COMPATIBILITY)
                }),
            ..DynamicContext::default()
        };
        // The static base URI is the test set's location unless the
        // environment says otherwise.
        sc.base_uri = Some(available::file_uri(&request.test_set.file));
        let mut available = available::Available {
            root: request.catalog.root.clone(),
            ..available::Available::default()
        };
        if let Some(env) = env {
            self.environment(env, &mut sc, &mut dc, &mut available)?;
        }
        let available = Arc::new(available);
        dc.transformer = Some(Arc::new(transform::SuiteTransformer {
            available: Arc::clone(&available),
            packages: Vec::new(),
        }));
        dc.documents = Some(available);
        let modules = Modules(
            request
                .test_case
                .modules
                .iter()
                .map(|m| (m.uri.clone(), m.file.clone()))
                .collect(),
            env.filter(|e| !e.schemas.is_empty())
                .and_then(|e| {
                    let (_, schema) = self.schema(&e.schemas, &request.catalog.root).ok()?;
                    let uris = e.schemas.iter().map(|s| s.uri.clone().unwrap_or_default());
                    Some((uris.collect(), schema))
                })
                .into_iter()
                .chain(self.json_schema(&request.catalog.root))
                .collect(),
        );
        let (plan, outputs) = Self::compile(&request.query, &sc, &modules)?;
        // A test that needs the static typing feature runs with it.
        let static_typing = request
            .test_set
            .dependencies
            .iter()
            .chain(&request.test_case.dependencies)
            .any(|d| {
                d.kind == "feature"
                    && d.satisfied
                    && d.value.split_whitespace().any(|v| v == STATIC_TYPING)
            });
        if static_typing {
            urdr_xq_plan::check_static_types(&plan).map_err(plan_error)?;
        }
        dc.modules = Some(Arc::new(modules));
        let dir = request.test_set.file.parent().unwrap_or(Path::new("."));
        let params = self.output_params(&outputs, dir, xml11);
        Ok((evaluate_to_sequence(&plan, &dc)?, params))
    }

    /// The serialization parameters a query declares: a parameter
    /// document first (relative to the test set's file), then the other
    /// declarations, which take precedence over it. A query run as XML
    /// 1.1 is written as XML 1.1 unless it says otherwise, so the C0
    /// controls its strings may hold can be written at all.
    fn output_params(
        &mut self,
        outputs: &OutputDeclarations,
        dir: &Path,
        xml11: bool,
    ) -> Result<Params, String> {
        let mut params = Params::default();
        let code = |e: urdr_xml_serialize::XdmError| format!("err:{}", e.code());
        for (name, value) in &outputs.options {
            if name == "parameter-document" {
                let doc = self
                    .document(&dir.join(value.trim()))
                    .map_err(|_| "err:SEPM0017".to_owned())?;
                params.apply_document(&doc).map_err(code)?;
            }
        }
        let resolve = |p: &str| outputs.resolve(p);
        for (name, value) in &outputs.options {
            if name != "parameter-document" {
                params.set(name, value, &resolve).map_err(code)?;
            }
        }
        if xml11 && params.version.is_none() && params.method != urdr_xml_serialize::Method::Html {
            params.version = Some("1.1".to_owned());
        }
        Ok(params)
    }

    /// Applies an environment: namespaces, base URI, source documents,
    /// parameters and the context item.
    fn environment(
        &mut self,
        env: &Environment,
        sc: &mut StaticContext,
        dc: &mut DynamicContext,
        available: &mut available::Available,
    ) -> Result<(), Failure> {
        let schema = if env.schemas.is_empty() {
            None
        } else {
            Some(self.schema(&env.schemas, &available.root)?)
        };
        // An XPath expression has the environment's schema in scope; an
        // XQuery module imports it (`import schema` finds it).
        // `validate` finds it either way, as a host's loaded schemas.
        if sc.language == Language::XPath {
            sc.schema = schema.as_ref().map(|(_, s)| Arc::clone(s));
        }
        dc.validation_schemas
            .extend(schema.as_ref().map(|(_, s)| Arc::clone(s)));
        match env.static_base_uri.as_deref() {
            Some("#UNDEFINED") => sc.base_uri = None,
            Some(u) => sc.base_uri = Some(u.to_owned()),
            None => {}
        }
        sc.collations
            .extend(env.collations.iter().map(|c| c.uri.clone()));
        if let Some(c) = env.collations.iter().find(|c| c.default) {
            sc.default_collation = Some(c.uri.clone());
        }
        for f in &env.decimal_formats {
            // A prefix may be declared on the decimal-format element itself.
            let mut namespaces = self.namespaces.clone();
            namespaces.extend(
                f.properties.iter().filter_map(|(k, v)| {
                    k.strip_prefix("xmlns:").map(|p| (p.to_owned(), v.clone()))
                }),
            );
            let name = f.name.as_ref().map(|n| qname(n, &namespaces));
            if let Some(n) = &name {
                sc.decimal_formats.push(n.clone());
            }
            dc.decimal_formats.push(urdr_xq_plan::DecimalFormatDecl {
                name: name.as_ref().map(var_name),
                properties: f
                    .properties
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            });
        }
        for r in &env.resources {
            let resource = available::TextResource {
                file: r.file.clone(),
                encoding: r.encoding.clone(),
            };
            // Known by its URI as written and as resolved.
            if let Some(base) = &sc.base_uri
                && let Ok(u) = urdr_xq_functions::builtins::resolve_uri(&r.uri, base)
            {
                available.resources.insert(u, resource.clone());
            }
            available.resources.insert(r.uri.clone(), resource);
        }
        for c in &env.collections {
            let mut items = Vec::new();
            for s in &c.sources {
                let Some(file) = &s.file else {
                    return Err(Failure::Unsupported("a source without a file".into()));
                };
                let doc = self.source(file, s.validation.as_deref(), schema.as_ref())?;
                if s.role.as_deref() == Some(".") {
                    dc.context_item = Some(Item::Node(doc.clone()));
                }
                items.push(Item::Node(doc));
            }
            // A query's results join the collection: it is XPath, with the
            // static base URI the test's query has, and reads the suite's
            // files and the resources declared so far.
            for q in &c.queries {
                let reader = available::Available {
                    root: available.root.clone(),
                    resources: available.resources.clone(),
                    ..available::Available::default()
                };
                let value = self.collection_query(q, sc.base_uri.as_deref(), reader)?;
                items.extend(value.iter().cloned());
            }
            available
                .collections
                .insert(c.uri.clone(), items.iter().map(Item::to_sent).collect());
        }
        for s in &env.sources {
            let Some(file) = &s.file else {
                return Err(Failure::Unsupported("a source without a file".into()));
            };
            let resolved = s.uri.as_ref().map(|uri| {
                sc.base_uri
                    .as_ref()
                    .and_then(|b| urdr_xq_functions::builtins::resolve_uri(uri, b).ok())
                    .unwrap_or_else(|| uri.clone())
            });
            let doc = match (&resolved, s.validation.as_deref()) {
                (Some(u), None | Some("skip")) => self
                    .document_at(file, Some(u))
                    .map_err(|e| Failure::Error("err:FODC0002".into(), e))?,
                _ => self.source(file, s.validation.as_deref(), schema.as_ref())?,
            };
            if let Some(uri) = &s.uri {
                if let Some(base) = &sc.base_uri
                    && let Ok(u) = urdr_xq_functions::builtins::resolve_uri(uri, base)
                {
                    available.files.insert(u.clone(), file.clone());
                    available.documents.insert(u, doc.to_sent());
                }
                available.files.insert(uri.clone(), file.clone());
                available.documents.insert(uri.clone(), doc.to_sent());
            }
            available
                .documents
                .insert(available::file_uri(file), doc.to_sent());
            match s.role.as_deref() {
                Some(".") => dc.context_item = Some(Item::Node(doc)),
                Some(role) => {
                    if let Some(var) = role.strip_prefix('$') {
                        let name = qname(var, &self.namespaces);
                        sc.variables.push(name.clone());
                        dc.variables.insert(var_name(&name), Sequence::one(doc));
                    }
                }
                None => {}
            }
        }
        for p in &env.params {
            let mut namespaces = self.namespaces.clone();
            namespaces.extend(
                p.namespaces
                    .iter()
                    .map(|n| (n.prefix.clone(), n.uri.clone())),
            );
            let name = qname(&p.name, &namespaces);
            if !p.declared {
                sc.variables.push(name.clone());
            }
            if let Some(select) = &p.select {
                let value = self.xpath(select, &[], None)?;
                dc.variables.insert(var_name(&name), value);
            }
        }
        if let Some(expr) = &env.context_item {
            let item = self.xpath(expr, &[], dc.context_item.clone())?;
            dc.context_item = item.as_singleton().cloned();
        }
        Ok(())
    }

    /// Evaluates an expected-value expression.
    fn expected(&self, expr: &str) -> Result<Sequence, String> {
        self.xpath(expr, &[], None).map_err(|f| match f {
            Failure::Unsupported(why) => format!("cannot evaluate expected value: {why}"),
            Failure::Error(code, message) => {
                format!("expected value raised {code}: {message}")
            }
        })
    }

    /// Evaluates a check with `$result` bound, as a boolean.
    /// Whether an `assert` holds. The catalog binds `$result`; when the
    /// result is one item it is the context item too, as other test
    /// drivers do, since some assertions are paths such as `/result/a`.
    fn holds(&self, expr: &str, result: &Sequence) -> Result<bool, String> {
        let context_item = match result.len() {
            1 => result.iter().next().cloned(),
            _ => None,
        };
        let value = self
            .xpath(expr, &[("result", result.clone())], context_item)
            .map_err(|f| match f {
                Failure::Unsupported(why) => format!("cannot evaluate check: {why}"),
                Failure::Error(code, message) => format!("check raised {code}: {message}"),
            })?;
        // The catalog: "an XPath expression whose effective boolean value
        // must be true".
        urdr_xq_functions::builtins::ebv(&value)
            .map_err(|e| format!("the check has no effective boolean value: {}", e.message()))
    }
}

/// Parses an XML fragment wrapped in an element, for `assert-xml`.
pub(crate) fn parse_fragment(text: &str) -> Result<NodeHandle, String> {
    parse_fragment_as(text, false)
}

/// Parses an XML fragment wrapped in an element, by the XML 1.1 rules when
/// `xml11` is set (the catalog's `xml-version="1.1"` on `assert-xml`).
pub(crate) fn parse_fragment_as(text: &str, xml11: bool) -> Result<NodeHandle, String> {
    let text = text.trim_start_matches('\u{feff}');
    let text = match text.strip_prefix("<?xml") {
        Some(rest) => rest.split_once("?>").map_or("", |(_, r)| r),
        None => text,
    };
    // Whitespace around the fragment is layout in the catalog (an expected
    // result indented inside its CDATA section), not part of the value.
    let text = text.trim_matches([' ', '\t', '\n', '\r']);
    let declaration = if xml11 { "<?xml version=\"1.1\"?>" } else { "" };
    let wrapped = format!("{declaration}<urdr-fragment>{text}</urdr-fragment>");
    let options = ParseOptions {
        xml11,
        ..ParseOptions::default()
    };
    let tree =
        parse_tree(wrapped.as_bytes(), options).map_err(|e| format!("not well-formed: {e}"))?;
    tree.root_handle()
        .children()
        .next()
        .ok_or_else(|| "empty fragment".to_owned())
}

/// The suite's case-blind collation, which a driver must supply.
const CASEBLIND: &str = "http://www.w3.org/2010/09/qt-fots-catalog/collation/caseblind";

/// The collations an environment names that the runner defines: the
/// case-blind one compares strings like the UCA at secondary strength,
/// which ignores case (as Saxon's driver does with its own case-blind
/// collation).
fn host_collations(uris: &[String]) -> Vec<(String, String)> {
    uris.iter()
        .filter(|u| *u == CASEBLIND)
        .map(|u| {
            (
                u.clone(),
                "http://www.w3.org/2013/collation/UCA?strength=secondary".to_owned(),
            )
        })
        .collect()
}

fn expected_text(e: &Expected) -> Result<String, String> {
    match e {
        Expected::Inline(s) => Ok(s.clone()),
        Expected::File(p) => {
            std::fs::read_to_string(p).map_err(|e| format!("cannot read {}: {e}", p.display()))
        }
    }
}

impl Processor for UrdrProcessor {
    fn name(&self) -> String {
        "urdr".into()
    }

    fn supports(&self, kind: &str, value: &str) -> bool {
        match kind {
            "feature" => FEATURES.contains(&value),
            // XML 1.0 (fifth edition) by default, XML 1.1 for the tests
            // that ask for it (as other processors' drivers do). Names
            // follow the fifth edition, so "1.0:4-" is not met.
            "xml-version" => !value.contains("1.0:4-"),
            // Lexical forms and casts follow XSD 1.1, as the validator
            // does: +INF, year 0000, lenient xs:anyURI (maintainer's
            // choice).
            "xsd-version" => value == "1.1",
            // The character data is that of one Unicode version; tests
            // written against older data expect characters that version
            // left unassigned (maintainer's choice: report it, do not
            // ship old data).
            "unicode-version" => value == urdr_collation::UNICODE_VERSION,
            _ => true,
        }
    }

    fn switchable(&self, kind: &str, value: &str) -> bool {
        kind == "feature" && (value == STATIC_TYPING || value == XPATH1_COMPATIBILITY)
    }

    fn execute(&mut self, request: &TestRequest<'_>) -> Execution {
        match self.run(request) {
            Ok((v, params)) => Execution::Value(Box::new(UrdrValue(v, params))),
            Err(Failure::Unsupported(why)) => Execution::Unsupported(why),
            Err(Failure::Error(code, message)) => Execution::Error { code, message },
        }
    }

    fn check(&mut self, value: &dyn QueryValue, assertion: &Assertion) -> Result<bool, String> {
        let result = &value
            .as_any()
            .downcast_ref::<UrdrValue>()
            .ok_or("not a value of this processor")?
            .0;
        match assertion {
            Assertion::Assert(expr) => self.holds(expr, result),
            Assertion::AssertType(ty) => self.holds(&format!("$result instance of {ty}"), result),
            Assertion::AssertEq(expr) => {
                let expected = self.expected(expr)?;
                // "Under the rules of the XPath 'eq' operator", which
                // atomizes: a single node compares by its typed value.
                let actual = match result.as_singleton() {
                    Some(Item::Atomic(a)) => Some(a.clone()),
                    // `None`: element-only content, which has no typed value.
                    Some(Item::Node(n)) => n
                        .typed_value()
                        .filter(|values| values.len() == 1)
                        .and_then(|values| values.into_iter().next()),
                    _ => None,
                };
                Ok(match (actual, expected.as_singleton()) {
                    (Some(a), Some(Item::Atomic(b))) => compare::atomic_equal(&a, b),
                    _ => false,
                })
            }
            Assertion::AssertDeepEq(expr) => Ok(compare::deep_equal(result, &self.expected(expr)?)),
            Assertion::AssertPermutation(expr) => {
                Ok(compare::permutation(result, &self.expected(expr)?))
            }
            Assertion::AssertXml { expected, .. } => {
                // Prefixes are never compared: deep equality uses expanded
                // names. The result is compared as XML whatever output
                // method the query declares.
                let params = Params {
                    omit_xml_declaration: true,
                    ..Params::default()
                };
                let actual = urdr_xml_serialize::serialize(result, &params)
                    .map_err(|e| format!("err:{}", e.code()))?;
                let expected = parse_fragment(&expected_text(expected)?)?;
                let actual = parse_fragment(&actual)?;
                Ok(compare::xml_equal(&actual, &expected))
            }
            Assertion::SerializationMatches { expected, flags } => {
                let actual = value.serialize()?;
                let regex = urdr_xsd_regex::Regex::new(
                    &expected_text(expected)?,
                    flags.as_deref().unwrap_or(""),
                )
                .map_err(|e| format!("bad regex in catalog: {}", e.message()))?;
                regex
                    .is_match(&actual)
                    .map_err(|e| format!("regex failed: {}", e.message()))
            }
            other => Err(format!("unexpected assertion {other:?}")),
        }
    }
}

/// Whether `spec` is an XQuery spec. Kept for callers that pick a language.
#[must_use]
pub fn is_xquery(spec: Spec) -> bool {
    spec.code().starts_with("XQ")
}

/// The language version a spec's tests run in: XPath 2.0 is the XQuery 1.0
/// edition.
fn language_version(spec: Spec) -> Version {
    match spec {
        Spec::XP20 | Spec::XQ10 => Version::V1_0,
        Spec::XP30 | Spec::XQ30 => Version::V3_0,
        Spec::XP31 | Spec::XQ31 | Spec::XT30 => Version::V3_1,
    }
}
