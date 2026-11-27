//! The Urdr XSLT processor under test.
//!
//! It compiles the principal stylesheet, runs it on the environment's
//! source document with the test's entry point and parameters, and wraps
//! the principal result in a document node. Assertions are XPath checks
//! on that document, or comparisons of its serialization.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use urdr_xslt::compile::{CompileOptions, FileLoader};
use urdr_xslt::static_eval::{self, StaticScope};
use urdr_xslt::tree::Pos;
use urdr_xslt::xpath::{NameContext, XPathText, resolve_names, resolve_qname};

use urdr_xdm::{Item, Sequence};
use urdr_xml_parse::ParseOptions;
use urdr_xml_serialize::Params;
use urdr_xml_validate::xsd::{self, ValidationMode};
use urdr_xq_analyze::{ExpandedName, NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, VarName, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};
use urdr_xslt::{Entry, TransformOptions};

use crate::run::{Execution, QueryValue};
use crate::urdr::UrdrValue;
use crate::urdr::available::Available;

use super::catalog::{Initial, XPathCheck, XsltAssertion, XsltParam};
use super::run::{TARGET_FEATURES, XsltProcessor, XsltRequest, XsltRun};

/// Runs test cases on `urdr-xslt`.
#[derive(Debug)]
pub struct UrdrXsltProcessor {
    /// The threads the transformation of a test may use.
    cores: crate::Cores,
    /// The schema the last stylesheet imported, in scope for the
    /// assertions on its results.
    schema: Option<Arc<xsd::Schema>>,
}

impl Default for UrdrXsltProcessor {
    fn default() -> Self {
        Self::new()
    }
}

impl UrdrXsltProcessor {
    /// A new processor. The transformation of a test may use as many
    /// threads as one a server runs may when nobody set a number
    /// ([`crate::Cores::engine_default`]).
    #[must_use]
    pub fn new() -> Self {
        Self {
            cores: crate::Cores::engine_default(),
            schema: None,
        }
    }

    /// The same processor with `cores` threads for the transformation
    /// of a test instead of the engine's default.
    #[must_use]
    pub fn with_cores(mut self, cores: crate::Cores) -> Self {
        self.cores = cores;
        self
    }
}

fn file_uri(path: &Path) -> String {
    // A name that is no file (a collection's URI) still gets the real
    // path of its directory, so that it equals what the stylesheet's own
    // base URI resolves the name to.
    let abs = std::fs::canonicalize(path)
        .ok()
        .or_else(|| {
            let dir = std::fs::canonicalize(path.parent()?).ok()?;
            Some(dir.join(path.file_name()?))
        })
        .unwrap_or_else(|| path.to_path_buf());
    let s = abs.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

/// A parameter's `select`, converted to the atomic type its `as` names
/// (the catalog gives most values as strings this way).
fn typed_select(p: &XsltParam) -> String {
    match p.as_type.as_deref().map(str::trim) {
        Some(t) if !t.contains('(') => {
            let atomic = t.trim_end_matches(['?', '*', '+']);
            format!(
                "for $Q{{urn:urdr:runner}}v in ({}) return $Q{{urn:urdr:runner}}v cast as {atomic}",
                p.select
            )
        }
        _ => p.select.clone(),
    }
}

/// Evaluates a static parameter's value from the catalog.
fn static_param(p: &XsltParam) -> Result<((String, String), urdr_xdm::Sequence), String> {
    let ctx = NameContext {
        namespaces: Arc::new(p.namespaces.clone()),
        default_element_namespace: String::new(),
    };
    let name = p
        .name
        .as_deref()
        .ok_or("a static parameter without a name")?;
    let qname = resolve_qname(name, &ctx, None).map_err(|e| e.to_string())?;
    let mut x = XPathText::default();
    let mut e = x
        .expr(&typed_select(p), Pos::default())
        .map_err(|e| e.0.to_string())?;
    resolve_names(&mut e, &ctx).map_err(|e| e.0.to_string())?;
    let v = static_eval::evaluate(
        e,
        &ctx,
        &StaticScope::default(),
        None,
        &static_eval::StaticHost::default(),
    )
    .map_err(|e| e.0.to_string())?;
    Ok(((qname.uri, qname.local), v))
}

/// The packages a test case offers, by name, version and file.
struct CatalogPackages(Vec<(String, String, std::path::PathBuf)>);

impl urdr_xslt::PackageLoader for CatalogPackages {
    fn versions(&self, name: &str) -> Vec<String> {
        self.0
            .iter()
            .filter(|(n, _, _)| n == name)
            .map(|(_, v, _)| v.clone())
            .collect()
    }

    fn load(&self, name: &str, version: &str) -> Result<(String, Vec<u8>), String> {
        let (_, _, file) = self
            .0
            .iter()
            .find(|(n, v, _)| n == name && v == version)
            .ok_or_else(|| format!("no package {name} {version}"))?;
        let text =
            std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        Ok((file_uri(file), text))
    }
}

/// The XQuery library modules a test's environment lists as resources,
/// by the URI the resource has, which is the module's namespace.
#[derive(Debug)]
struct SuiteModules(Vec<(String, PathBuf)>);

impl urdr_xq_exec::ModuleSource for SuiteModules {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.0
            .iter()
            .filter(|(uri, _)| uri == namespace)
            .filter_map(|(_, file)| std::fs::read_to_string(file).ok())
            .collect()
    }
}

/// Reads modules and schema documents from files, and knows the schemas
/// of the test's environment by their target namespaces.
struct SuiteLoader(Vec<(String, PathBuf)>);

impl urdr_xslt::ModuleLoader for SuiteLoader {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        FileLoader.load(uri)
    }

    fn schema_documents(&self, namespace: &str) -> Vec<(String, Vec<u8>)> {
        self.0
            .iter()
            .filter(|(target, _)| target == namespace)
            .filter_map(|(_, file)| Some((file_uri(file), std::fs::read(file).ok()?)))
            .collect()
    }
}

/// The target namespace of the schema document in `file`: empty when it
/// has none or cannot be read.
fn target_namespace(file: &Path) -> String {
    let Ok(bytes) = std::fs::read(file) else {
        return String::new();
    };
    urdr_xml_parse::parse_tree(&bytes[..], urdr_xml_parse::ParseOptions::default())
        .ok()
        .and_then(|tree| {
            let root = tree
                .root_handle()
                .children()
                .find(|c| c.kind() == urdr_xdm::NodeKind::Element)?;
            root.attributes()
                .find(|a| {
                    a.name().is_some_and(|n| {
                        n.namespace().is_none() && n.local_name() == "targetNamespace"
                    })
                })
                .map(|a| a.string_value().trim().to_owned())
        })
        .unwrap_or_default()
}

/// The `name` and `package-version` of the `xsl:package` in `file`, for
/// catalog entries that do not give them.
fn package_header(file: &Path) -> (Option<String>, Option<String>) {
    let Ok(text) = std::fs::read_to_string(file) else {
        return (None, None);
    };
    let Some(start) = text.find(":package").or_else(|| text.find("<package")) else {
        return (None, None);
    };
    let tag = &text[start..];
    let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
    let attr = |name: &str| {
        let mut rest = tag;
        while let Some(i) = rest.find(name) {
            let before = rest[..i].chars().last();
            let after = rest[i + name.len()..].trim_start();
            if before.is_some_and(char::is_whitespace) {
                if let Some(v) = after.strip_prefix('=') {
                    let v = v.trim_start();
                    let q = v.chars().next()?;
                    let v = &v[1..];
                    return v.find(q).map(|e| v[..e].trim().to_owned());
                }
            }
            rest = &rest[i + name.len()..];
        }
        None
    };
    (attr("name"), attr("package-version"))
}

impl XsltProcessor for UrdrXsltProcessor {
    fn name(&self) -> String {
        "urdr".into()
    }

    fn supports(&self, kind: &str, value: &str) -> bool {
        match kind {
            "feature" => TARGET_FEATURES.contains(&value),
            // The one Unicode version the character data comes from, as
            // for QT3 (docs/testing/qt3.md).
            "unicode-version" => value == urdr_collation::UNICODE_VERSION,
            // `xsl:use-package` picks the highest matching version.
            "package_version_resolution" => value != "lowest_version",
            // The `html` method writes HTML5 unless `html-version` says
            // otherwise.
            "default_html_version" => value == "5",
            // A document that cannot be read is an error (`FODC0002`),
            // not an empty sequence.
            "ignore_doc_failure" => false,
            _ => true,
        }
    }

    fn switchable(&self, kind: &str, value: &str) -> bool {
        // A test that needs XML 1.1 runs with it, and the others without;
        // a test written for a processor that ignores
        // `disable-output-escaping` runs with it ignored.
        kind == "feature" && matches!(value, "XML_1.1" | "disabling_output_escaping")
    }

    fn transform(&mut self, request: &XsltRequest<'_>) -> XsltRun {
        let unsupported = |why: &str| XsltRun::of(Execution::Unsupported(why.to_owned()));
        let test = &request.test_case.test;
        let packages = test
            .packages
            .iter()
            .chain(request.environment.iter().flat_map(|e| &e.packages));
        let stylesheets = test
            .stylesheets
            .iter()
            .chain(request.environment.iter().flat_map(|e| &e.stylesheets));
        let embedded = request
            .environment
            .iter()
            .flat_map(|e| &e.sources)
            .filter(|s| s.defines_stylesheet)
            .find_map(|s| s.file.as_deref());
        let (principal_file, principal_uri) = match stylesheets.clone().find(|s| s.is_principal()) {
            Some(s) => (s.file.clone(), file_uri(&s.file)),
            None => match packages
                .clone()
                .find(|p| p.role.as_deref() == Some("principal"))
            {
                Some(p) => (p.file.clone(), file_uri(&p.file)),
                // A source names its stylesheet with an `xml-stylesheet`
                // processing instruction.
                None => match embedded.map(stylesheet_of) {
                    Some(Ok(found)) => found,
                    Some(Err(why)) => return unsupported(&why),
                    None => return unsupported("no principal stylesheet"),
                },
            },
        };
        let principal_file = principal_file.as_path();
        let library = CatalogPackages(
            packages
                .filter(|p| p.role.as_deref() != Some("principal"))
                .map(|p| {
                    let (name, version) = package_header(&p.file);
                    (
                        name.or_else(|| p.uri.clone()).unwrap_or_default(),
                        version
                            .or_else(|| p.package_version.clone())
                            .unwrap_or_else(|| "1".into()),
                        p.file.clone(),
                    )
                })
                .collect(),
        );
        let text = match std::fs::read(principal_file) {
            Ok(t) => t,
            Err(e) => {
                return XsltRun::of(Execution::Unsupported(format!(
                    "cannot read {}: {e}",
                    principal_file.display()
                )));
            }
        };
        let mut static_params = HashMap::new();
        let env_params = request.environment.iter().flat_map(|e| &e.params);
        for p in env_params.chain(&test.params).filter(|p| p.is_static) {
            match static_param(p) {
                Ok((k, v)) => {
                    static_params.insert(k, v);
                }
                Err(e) => return unsupported(&format!("cannot evaluate a static parameter: {e}")),
            }
        }
        // The schemas of the environment that the stylesheet may import
        // are known to the processor by their target namespaces: an
        // `xsl:import-schema` for one of them gets it, wherever its
        // `schema-location` hint points.
        let mut known: Vec<(String, PathBuf)> = request
            .environment
            .iter()
            .flat_map(|e| &e.schemas)
            .filter(|s| matches!(s.role.as_deref(), None | Some("stylesheet-import")))
            .map(|s| (target_namespace(&s.file), s.file.clone()))
            .collect();
        // The schemas for the source documents are schemas of the
        // processor too: an `xsl:import-schema` for a namespace that no
        // schema above has finds the one the sources are validated with
        // (`catalog-001` imports its namespace with no location at all).
        let for_sources: Vec<(String, PathBuf)> = request
            .environment
            .iter()
            .flat_map(|e| &e.schemas)
            .filter(|s| !matches!(s.role.as_deref(), None | Some("stylesheet-import")))
            .map(|s| (target_namespace(&s.file), s.file.clone()))
            .filter(|(target, _)| known.iter().all(|(k, _)| k != target))
            .collect();
        known.extend(for_sources);
        let loader = SuiteLoader(known);
        // The query modules of the environment, for `fn:load-xquery-module`.
        let modules: Arc<dyn urdr_xq_exec::ModuleSource> = Arc::new(SuiteModules(
            request
                .environment
                .iter()
                .flat_map(|e| &e.resources)
                .filter(|r| r.media_type.as_deref() == Some("application/xquery"))
                .map(|r| (r.uri.clone(), r.file.clone()))
                .collect(),
        ));
        let options = CompileOptions {
            static_params,
            loader: Some(&loader),
            packages: Some(&library),
            // Tests that need `streaming-fallback` expect constructs written
            // for streaming to run without it, so without the analysis.
            streamability: TARGET_FEATURES.contains(&"streaming") && !needs_fallback(request),
            // A test that needs XML 1.1 runs with it (`switchable`).
            xml11: needs_feature(request, "XML_1.1"),
            ignore_disable_output_escaping: refuses_feature(request, "disabling_output_escaping"),
            // `fn:transform` in a static expression runs on the same
            // processor, over the files of the suite; the test's sources
            // are read only once the stylesheet is compiled.
            static_host: static_eval::StaticHost {
                transformer: Some(Arc::new(crate::urdr::transform::SuiteTransformer {
                    available: Arc::new(Available {
                        root: request.catalog.root.clone(),
                        ..Available::default()
                    }),
                    packages: library.0.clone(),
                })),
                ..static_eval::StaticHost::default()
            },
        };
        let stylesheet = match urdr_xslt::read_stylesheet(&text, &principal_uri, &options) {
            Ok(s) => s,
            Err(e) => {
                return XsltRun::of(Execution::Error {
                    code: format!("err:{}", e.code()),
                    message: e.to_string(),
                });
            }
        };
        let value = |v: Sequence, p: Result<Params, urdr_xslt::XsltError>| {
            let p = p.map_err(|e| format!("err:{}", e.code()));
            Execution::Value(Box::new(UrdrValue(v, p)))
        };
        self.schema.clone_from(&stylesheet.schema);
        let messages = Arc::new(urdr_xslt::Messages::default());
        let mut run = match self.run(&stylesheet, request, &messages, &library.0, &modules) {
            Ok((principal, result)) => {
                let mut run = XsltRun::of(value(principal, result.output));
                run.result_documents = result
                    .result_documents
                    .into_iter()
                    .map(|d| (d.href, value(d.value, d.output)))
                    .collect();
                run
            }
            Err(Failure::Unsupported(why)) => return unsupported(&why),
            Err(Failure::Error(code, message)) => {
                if code.ends_with("NIMP0001") {
                    return unsupported(&message);
                }
                XsltRun::of(Execution::Error { code, message })
            }
        };
        run.messages = messages
            .take()
            .into_iter()
            .map(|m| value(m, Ok(Params::default())))
            .collect();
        run.warnings = messages.take_warnings();
        run
    }

    fn check(&mut self, value: &dyn QueryValue, assertion: &XsltAssertion) -> Result<bool, String> {
        let result = &value
            .as_any()
            .downcast_ref::<UrdrValue>()
            .ok_or("not a value of this processor")?
            .0;
        match assertion {
            XsltAssertion::Assert(c) => {
                let v = xpath(
                    c,
                    &[("result", result.clone())],
                    result.iter().next().cloned(),
                    self.schema.as_ref(),
                )?;
                urdr_xq_functions::builtins::ebv(&v).map_err(|e| {
                    format!("the check has no effective boolean value: {}", e.message())
                })
            }
            XsltAssertion::AssertType(c) => {
                let check = XPathCheck {
                    xpath: format!("$result instance of {}", c.xpath),
                    namespaces: c.namespaces.clone(),
                };
                // The type is that of the result as delivered: the document
                // node of a result tree, or the raw items of a test
                // with `output/@tree="no"`.
                let v = xpath(
                    &check,
                    &[("result", result.clone())],
                    None,
                    self.schema.as_ref(),
                )?;
                urdr_xq_functions::builtins::ebv(&v).map_err(|e| e.message().to_owned())
            }
            XsltAssertion::AssertCount(c) => {
                let v = xpath(c, &[], None, self.schema.as_ref())?;
                let n = v
                    .iter()
                    .next()
                    .map(|i| match i {
                        Item::Atomic(a) => urdr_xsd_types::to_string(a),
                        Item::Node(n) => n.string_value(),
                        _ => String::new(),
                    })
                    .unwrap_or_default();
                Ok(n.trim().parse::<usize>().ok() == Some(raw(result).len()))
            }
            XsltAssertion::AssertEq(c) => {
                let check = XPathCheck {
                    xpath: format!("$result eq ({})", c.xpath),
                    namespaces: c.namespaces.clone(),
                };
                let v = xpath(
                    &check,
                    &[("result", raw(result))],
                    None,
                    self.schema.as_ref(),
                )?;
                urdr_xq_functions::builtins::ebv(&v).map_err(|e| e.message().to_owned())
            }
            XsltAssertion::AssertDeepEq(c) => {
                let expected = xpath(c, &[], None, self.schema.as_ref())?;
                Ok(crate::urdr::compare::deep_equal(&raw(result), &expected))
            }
            XsltAssertion::AssertXml {
                expected,
                file,
                xml11,
                ..
            } => {
                // XML 1.1 keeps the result's control characters and its
                // namespace undeclarations.
                let params = Params {
                    omit_xml_declaration: true,
                    version: xml11.then(|| "1.1".to_owned()),
                    undeclare_prefixes: *xml11,
                    ..Params::default()
                };
                let actual = urdr_xml_serialize::serialize(result, &params)
                    .map_err(|e| format!("err:{}", e.code()))?;
                let text = match (expected, file) {
                    (Some(t), _) => t.clone(),
                    (None, Some(f)) => crate::urdr::available::read_expected(f, None)?,
                    (None, None) => return Err("assert-xml without a value".into()),
                };
                if std::env::var_os("URDR_XSLT_SHOW").is_some() {
                    eprintln!("expected: {text}\nactual:   {actual}");
                }
                let expected = crate::urdr::parse_fragment_as(&text, *xml11)?;
                let actual = crate::urdr::parse_fragment_as(&actual, *xml11)?;
                Ok(crate::urdr::compare::xml_equal(&actual, &expected)
                    || crate::urdr::compare::xml_equal_without_whitespace(&actual, &expected))
            }
            XsltAssertion::SerializationMatches { regex, flags } => {
                let actual = value.serialize()?;
                if std::env::var_os("URDR_XSLT_SHOW").is_some() {
                    eprintln!("pattern: {regex}\nactual:  {actual}");
                }
                let regex = urdr_xsd_regex::Regex::new(regex, flags.as_deref().unwrap_or(""))
                    .map_err(|e| format!("bad regex in catalog: {}", e.message()))?;
                regex
                    .is_match(&actual)
                    .map_err(|e| format!("regex failed: {}", e.message()))
            }
            XsltAssertion::AssertSerialization {
                expected,
                file,
                encoding,
                ..
            } => {
                let actual = value.serialize()?;
                let expected = match (expected, file) {
                    (Some(t), _) => t.clone(),
                    (None, Some(f)) => {
                        crate::urdr::available::read_expected(f, encoding.as_deref())?
                    }
                    (None, None) => return Err("assert-serialization without a value".into()),
                };
                // Some expected files were written with CRLF line ends;
                // the serializer writes LF, as the specification has it.
                let expected = expected.replace("\r\n", "\n");
                if std::env::var_os("URDR_XSLT_SHOW").is_some() {
                    eprintln!("expected: {expected}\nactual:   {actual}");
                }
                if actual == expected || actual.trim() == expected.trim() {
                    return Ok(true);
                }
                // Markup compares as XML, without the XML declaration.
                let strip = |s: &str| -> String {
                    let s = s.trim_start_matches('\u{feff}').trim();
                    match s.strip_prefix("<?xml") {
                        Some(rest) => rest
                            .split_once("?>")
                            .map_or(s, |(_, r)| r)
                            .trim()
                            .to_owned(),
                        None => s.to_owned(),
                    }
                };
                // A document type declaration (without an internal subset)
                // must match as text; the rest compares as XML.
                let doctype = |s: String| -> (Option<String>, String) {
                    if s.starts_with("<!DOCTYPE") {
                        if let Some((d, rest)) = s.split_once('>').filter(|(d, _)| !d.contains('['))
                        {
                            let d = d.split_whitespace().collect::<Vec<_>>().join(" ");
                            return (Some(d), rest.trim().to_owned());
                        }
                    }
                    (None, s)
                };
                let (expected_doctype, expected) = doctype(strip(&expected));
                let (actual_doctype, actual) = doctype(strip(&actual));
                if expected_doctype != actual_doctype {
                    return Ok(false);
                }
                match (
                    crate::urdr::parse_fragment(&expected),
                    crate::urdr::parse_fragment(&actual),
                ) {
                    (Ok(e), Ok(a)) => Ok(crate::urdr::compare::xml_equal(&a, &e)),
                    _ => Ok(false),
                }
            }
            other => Err(format!("the runner does not check {other:?} yet")),
        }
    }
}

/// Why a test could not run.
enum Failure {
    Unsupported(String),
    Error(String, String),
}

impl From<urdr_xslt::XsltError> for Failure {
    fn from(e: urdr_xslt::XsltError) -> Self {
        Failure::Error(format!("err:{}", e.code()), e.message().to_owned())
    }
}

/// The items of a result wrapped in a document node: its children.
fn raw(result: &Sequence) -> Sequence {
    match result.as_singleton() {
        Some(Item::Node(n)) if n.kind() == urdr_xdm::NodeKind::Document => {
            n.children().map(Item::Node).collect()
        }
        _ => result.clone(),
    }
}

/// Evaluates a catalog XPath expression with `variables` bound (no
/// namespace) and `context_item` as the context item.
fn xpath(
    check: &XPathCheck,
    variables: &[(&str, Sequence)],
    context_item: Option<Item>,
    schema: Option<&Arc<xsd::Schema>>,
) -> Result<Sequence, String> {
    xpath_text(
        &check.xpath,
        &check.namespaces,
        variables,
        context_item,
        Language::XPath,
        schema,
    )
}

fn xpath_text(
    text: &str,
    namespaces: &[(String, String)],
    variables: &[(&str, Sequence)],
    context_item: Option<Item>,
    language: Language,
    schema: Option<&Arc<xsd::Schema>>,
) -> Result<Sequence, String> {
    xpath_reading(
        text,
        namespaces,
        variables,
        context_item,
        language,
        schema,
        None,
    )
}

/// Evaluates an expression of the catalog; `reading` gives the static
/// base URI and the documents `fn:doc` can read, for an expression that
/// names the files of its test set.
fn xpath_reading(
    text: &str,
    namespaces: &[(String, String)],
    variables: &[(&str, Sequence)],
    context_item: Option<Item>,
    language: Language,
    schema: Option<&Arc<xsd::Schema>>,
    reading: Option<(&str, Arc<dyn urdr_xq_exec::AvailableDocuments>)>,
) -> Result<Sequence, String> {
    let mut sc = StaticContext::new(language, Version::V3_1);
    sc.schema = schema.cloned();
    sc.namespaces
        .extend(namespaces.iter().filter(|(p, _)| !p.is_empty()).cloned());
    for (name, _) in variables {
        sc.variables.push(ExpandedName::new("", *name));
    }
    let program = analyze_program(text, &sc, &NoModules)
        .map_err(|e| format!("err:{}: {}", e.code(), e.message()))?;
    let plan = lower_with(
        &program.main,
        &LowerOptions {
            namespaces: &sc.namespaces,
            base_uri: reading.as_ref().map(|(base, _)| *base),
            default_collation: None,
            libraries: &program.libraries,
            places: &[],
            schemas: &program.schemas,
            collations: &[],
            no_builtin_schemas: false,
            strip_keeps_ids: false,
            typed_copy_clauses: false,
            rising_maps: None,
            documents: 0,
        },
    )
    .map_err(|e| format!("err:{}: {}", e.code, e.message))?;
    // An expression of the catalog is not what is under test, so it
    // stays on one thread whatever the processor was told: a check must
    // not differ with the machine it runs on.
    let mut dc = DynamicContext {
        context_item,
        documents: reading.map(|(_, documents)| documents),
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
    evaluate_to_sequence(&plan, &dc).map_err(|e| format!("{}: {}", e.prefixed_code(), e.message))
}

/// How long one transformation may run.
const CASE_SECONDS: u64 = 30;

/// The schema that validates the environment's source documents: its
/// schemas other than those the stylesheet imports itself.
fn source_schema(
    env: &super::catalog::XsltEnvironment,
    root: &Path,
) -> Result<Arc<xsd::Schema>, Failure> {
    let files: Vec<std::path::PathBuf> = env
        .schemas
        .iter()
        .filter(|s| s.role.as_deref() != Some("stylesheet-import"))
        .map(|s| s.file.clone())
        .collect();
    if files.is_empty() {
        return Err(Failure::Unsupported(
            "validation without a schema in the environment".into(),
        ));
    }
    crate::urdr::schema_of_files(root, &files).map_err(Failure::Unsupported)
}

/// The source documents of a test.
struct Sources {
    context_item: Option<Item>,
    /// The text and URI of the global context item when the test streams
    /// it, and whether it was read with the suite's external entities.
    streamed: Option<(Vec<u8>, Option<String>, bool)>,
    params: Vec<(String, urdr_xdm::NodeHandle)>,
    available: Available,
}

/// A document of a collection, read with the stylesheet's whitespace
/// rules; a file name with a fragment (`doc.xml#f`) gives the element
/// whose `xml:id` is the fragment.
fn collection_member(
    src: &super::catalog::XsltSource,
    space: &Arc<urdr_xslt::SpaceRules>,
    available: &Available,
) -> Result<urdr_xdm::NodeHandle, Failure> {
    let Some(file) = &src.file else {
        return Err(Failure::Unsupported(
            "a collection member without a file".into(),
        ));
    };
    let name = file.to_string_lossy();
    let (path, fragment) = match name.split_once('#') {
        Some((p, f)) => (std::path::PathBuf::from(p), Some(f.to_owned())),
        None => (file.clone(), None),
    };
    let bytes = std::fs::read(&path)
        .map_err(|e| Failure::Unsupported(format!("cannot read {}: {e}", path.display())))?;
    let uri = file_uri(&path);
    let options = ParseOptions {
        base_uri: Some(&uri),
        xml11: true,
        ..ParseOptions::default()
    };
    let tree = urdr_xslt::parse_source(
        &bytes,
        ParseOptions {
            resolver: Some(available),
            ..options
        },
        space,
    )
    .or_else(|_| urdr_xslt::parse_source(&bytes, options, space))
    .map_err(|e| Failure::Unsupported(format!("cannot parse a collection member: {e}")))?;
    let root = tree.root_handle();
    let Some(fragment) = fragment else {
        return Ok(root);
    };
    let has_id = |n: &urdr_xdm::NodeHandle| {
        n.attributes().any(|a| {
            a.name().is_some_and(|q| {
                q.local_name() == "id"
                    && q.namespace() == Some("http://www.w3.org/XML/1998/namespace")
            }) && a.string_value() == fragment
        })
    };
    let mut stack = vec![root];
    let mut found = None;
    while let Some(n) = stack.pop() {
        if n.kind() == urdr_xdm::NodeKind::Element && has_id(&n) {
            found = Some(n);
            break;
        }
        let children: Vec<_> = n.children().collect();
        stack.extend(children.into_iter().rev());
    }
    found.ok_or_else(|| Failure::Unsupported(format!("no element with the ID '{fragment}'")))
}

impl UrdrXsltProcessor {
    /// Reads the environment's source documents with the stylesheet's
    /// whitespace rules: the global context item (role `.`), documents
    /// for parameters (role `$name`), and documents `fn:doc` finds by
    /// URI. Other suite files are read on demand.
    fn sources(
        &mut self,
        request: &XsltRequest<'_>,
        space: &Arc<urdr_xslt::SpaceRules>,
        imported: Option<&Arc<xsd::Schema>>,
    ) -> Result<Sources, Failure> {
        let mut out = Sources {
            context_item: None,
            streamed: None,
            params: Vec::new(),
            available: Available {
                root: request.catalog.root.clone(),
                space: Some(Arc::clone(space)),
                ..Available::default()
            },
        };
        let Some(env) = request.environment else {
            return Ok(out);
        };
        for src in &env.sources {
            let validation = match src.validation.as_deref() {
                Some("strict") => Some(ValidationMode::Strict),
                Some("lax") => Some(ValidationMode::Lax),
                None | Some("skip") => None,
                Some(_) => return Err(Failure::Unsupported("this source document setup".into())),
            };
            let (bytes, file) = match (&src.file, &src.content) {
                (Some(f), _) => (
                    std::fs::read(f).map_err(|e| {
                        Failure::Unsupported(format!("cannot read {}: {e}", f.display()))
                    })?,
                    Some(file_uri(f)),
                ),
                (None, Some(c)) => (c.clone().into_bytes(), None),
                // Without a document, `select` alone gives the item, as
                // `parse-xml('<root/>')` does.
                (None, None) => {
                    if let (Some(select), Some(".")) = (&src.select, src.role.as_deref()) {
                        let selected = xpath_text(select, &[], &[], None, Language::XPath, None)
                            .map_err(Failure::Unsupported)?;
                        match selected.iter().next() {
                            Some(item) if selected.len() == 1 => {
                                out.context_item = Some(item.clone());
                            }
                            _ => {
                                return Err(Failure::Unsupported(
                                    "a source select that is not one item".into(),
                                ));
                            }
                        }
                    }
                    continue;
                }
            };
            // An inline document has the base URI of the catalog file it
            // is written in, but `fn:doc` does not find it there. A
            // relative `uri` is relative to the test set.
            let set = file_uri(&request.test_set.file);
            let named = src.uri.as_ref().map(|u| {
                urdr_xml_parse::uri::resolve_reference(u, &set).unwrap_or_else(|| u.clone())
            });
            let uri = named
                .clone()
                .or_else(|| file.clone())
                .or_else(|| src.content_file.as_deref().map(file_uri));
            let options = ParseOptions {
                base_uri: uri.as_deref(),
                xml11: true,
                ..ParseOptions::default()
            };
            // The suite's external DTDs and entities are read; a document
            // whose DTD is not in the suite is read without it, as a
            // processor that does not read external DTDs would.
            let mut external = true;
            let tree = urdr_xslt::parse_source(
                &bytes,
                ParseOptions {
                    resolver: Some(&out.available),
                    ..options
                },
                space,
            )
            .or_else(|_| {
                external = false;
                urdr_xslt::parse_source(&bytes, options, space)
            })
            .map_err(|e| Failure::Unsupported(format!("cannot parse the source: {e}")))?;
            let mut node = tree.root_handle();
            // A source to validate is validated against the environment's
            // schemas for source documents. A document the validator
            // cannot type must never pass a test that expects an error.
            if let Some(mode) = validation {
                // The stylesheet's own schema when it declares the
                // document element, so that the stylesheet's types and
                // the document's are the same components.
                let root_name = node
                    .children()
                    .find(|c| c.kind() == urdr_xdm::NodeKind::Element)
                    .and_then(|e| e.name());
                let declares = |s: &Arc<xsd::Schema>| {
                    root_name.as_ref().is_some_and(|n| {
                        s.element(n.namespace().unwrap_or(""), n.local_name())
                            .is_some()
                    })
                };
                let schema = match imported.filter(|s| declares(s)) {
                    Some(s) => Arc::clone(s),
                    None => source_schema(env, &request.catalog.root)?,
                };
                let validated = |node: &urdr_xdm::NodeHandle| {
                    xsd::validate_with(&schema, node, mode).map_err(|errors| {
                        let messages: Vec<String> =
                            errors.iter().take(3).map(ToString::to_string).collect();
                        messages.join("; ")
                    })
                };
                // A source that is not valid cannot be the context item
                // or a parameter, so the test cannot run. A source the
                // stylesheet only reads by its URI is found invalid when
                // it is read.
                let by_uri_only = src.role.is_none() && src.select.is_none();
                let unusable =
                    |why: String| Failure::Unsupported(format!("the source is not valid: {why}"));
                // The document is validated as it is written. Whitespace
                // the stylesheet strips is then left out, except in
                // elements that validation gave simple content (section
                // 4.4.2), and the document that is left is validated for
                // its annotations.
                if !space.is_empty() {
                    let plain = urdr_xslt::SpaceRules::default();
                    let options = ParseOptions {
                        resolver: external
                            .then_some(&out.available as &dyn urdr_xml_parse::EntityResolver),
                        ..options
                    };
                    let whole = urdr_xslt::parse_source(&bytes, options, &plain).map_err(|e| {
                        Failure::Unsupported(format!("cannot parse the source: {e}"))
                    })?;
                    let whole = match validated(&whole.root_handle()) {
                        Ok(valid) => valid,
                        Err(why) if by_uri_only => {
                            for u in [&src.uri, &named, &file].into_iter().flatten() {
                                out.available.invalid.insert(u.clone(), why.clone());
                            }
                            continue;
                        }
                        Err(why) => return Err(unusable(why)),
                    };
                    let keep = urdr_xslt::SimpleContent::of(&whole);
                    if !keep.is_empty() {
                        node = urdr_xslt::parse_validated_source(&bytes, options, space, &keep)
                            .map_err(|e| {
                                Failure::Unsupported(format!("cannot parse the source: {e}"))
                            })?
                            .root_handle();
                    }
                }
                node = match validated(&node) {
                    Ok(valid) => valid,
                    Err(why) if by_uri_only => {
                        for u in [&src.uri, &named, &file].into_iter().flatten() {
                            out.available.invalid.insert(u.clone(), why.clone());
                        }
                        continue;
                    }
                    Err(why) => return Err(unusable(why)),
                };
            }
            for u in [&src.uri, &named, &file].into_iter().flatten() {
                out.available.documents.insert(u.clone(), node.to_sent());
            }
            if let Some(select) = &src.select {
                let selected = xpath_text(
                    select,
                    &[],
                    &[],
                    Some(Item::Node(node)),
                    Language::XPath,
                    None,
                )
                .map_err(Failure::Unsupported)?;
                node = match selected.iter().next() {
                    Some(Item::Node(n)) if selected.len() == 1 => n.clone(),
                    // The node is a whitespace text node the stylesheet
                    // strips: as if it had not been supplied (XSLT 3.0,
                    // section 4.3.1).
                    None if !space.is_empty() => continue,
                    _ => {
                        return Err(Failure::Unsupported(
                            "a source select that is not one node".into(),
                        ));
                    }
                };
            }
            match src.role.as_deref() {
                Some(".") => {
                    // A source to stream is also read whole, for the
                    // stylesheets the streaming executor declines.
                    if src.streaming && src.select.is_none() && validation.is_none() {
                        out.streamed = Some((bytes.clone(), uri.clone(), external));
                    }
                    out.context_item = Some(Item::Node(node));
                }
                Some(r) if r.starts_with('$') => out.params.push((r[1..].to_owned(), node)),
                _ => {}
            }
        }
        // Collections: the documents of each, under its URI as written
        // and resolved against the test set; `uri=""` is the default
        // collection.
        let set_dir = request.test_set.file.parent().unwrap_or(Path::new(""));
        for c in &env.collections {
            let mut items = Vec::new();
            for src in &c.sources {
                items.push(urdr_xdm::SentItem::Node(
                    collection_member(src, space, &out.available)?.to_sent(),
                ));
            }
            if c.uri.is_empty() {
                out.available.collections.insert(None, items);
            } else {
                out.available
                    .collections
                    .insert(Some(file_uri(&set_dir.join(&c.uri))), items.clone());
                out.available.collections.insert(Some(c.uri.clone()), items);
            }
        }
        Ok(out)
    }

    fn run(
        &mut self,
        stylesheet: &urdr_xslt::compile::Stylesheet,
        request: &XsltRequest<'_>,
        messages: &Arc<urdr_xslt::Messages>,
        packages: &[(String, String, PathBuf)],
        modules: &Arc<dyn urdr_xq_exec::ModuleSource>,
    ) -> Result<(Sequence, urdr_xslt::TransformResult), Failure> {
        let test = &request.test_case.test;
        let space = Arc::new(urdr_xslt::SpaceRules::of(stylesheet));
        let sources = self.sources(request, &space, stylesheet.schema.as_ref())?;
        let context_item = sources.context_item;
        let streamed = sources.streamed;
        let mut params = HashMap::new();
        for (name, node) in sources.params {
            let ctx = NameContext {
                namespaces: Arc::new(test.namespaces.clone()),
                default_element_namespace: String::new(),
            };
            let q = resolve_qname(&name, &ctx, None)
                .map_err(|e| Failure::Unsupported(e.to_string()))?;
            params.insert((q.uri, q.local), Sequence::one(Item::Node(node)));
        }
        let env_params = request.environment.iter().flat_map(|e| &e.params);
        for p in env_params.chain(&test.params).filter(|p| !p.is_static) {
            let name = p
                .name
                .as_deref()
                .ok_or(Failure::Unsupported("a parameter without a name".into()))?;
            let ctx = NameContext {
                namespaces: Arc::new(p.namespaces.clone()),
                default_element_namespace: String::new(),
            };
            let q =
                resolve_qname(name, &ctx, None).map_err(|e| Failure::Unsupported(e.to_string()))?;
            let check = XPathCheck {
                xpath: typed_select(p),
                namespaces: p.namespaces.clone(),
            };
            let v = xpath(
                &check,
                &[],
                context_item.clone(),
                stylesheet.schema.as_ref(),
            )
            .map_err(Failure::Unsupported)?;
            params.insert((q.uri, q.local), v);
        }
        let ns_ctx = NameContext {
            namespaces: Arc::new(test.namespaces.clone()),
            default_element_namespace: String::new(),
        };
        let resolve = |n: &str| {
            resolve_qname(n, &ns_ctx, None)
                .map(|q| (q.uri, q.local))
                .map_err(|e| Failure::Unsupported(e.to_string()))
        };
        let available = Arc::new(sources.available);
        let mut select = None;
        let mut template_params = HashMap::new();
        let mut tunnel_params = HashMap::new();
        let mut function_params = Vec::new();
        let entry = match &test.initial {
            // Without an entry point, templates are applied to the source
            // document when there is one, and `xsl:initial-template` is
            // called when there is none.
            None if context_item.is_some() => Some(Entry::Mode(None)),
            None => None,
            Some(Initial::Mode {
                name,
                select: sel,
                params: ps,
            }) => {
                entry_params(ps, &context_item, &mut template_params, &mut tunnel_params)?;
                if let Some(sel) = sel {
                    let check = XPathCheck {
                        xpath: sel.clone(),
                        namespaces: test.namespaces.clone(),
                    };
                    // The selection may read the files of its test set
                    // (`doc('mode-14.xml')//v`): the documents of the
                    // environment, by their URIs.
                    let set = file_uri(&request.test_set.file);
                    select = Some(
                        xpath_reading(
                            &check.xpath,
                            &check.namespaces,
                            &[],
                            context_item.clone(),
                            Language::XPath,
                            stylesheet.schema.as_ref(),
                            Some((
                                &set,
                                Arc::clone(&available) as Arc<dyn urdr_xq_exec::AvailableDocuments>,
                            )),
                        )
                        .map_err(Failure::Unsupported)?,
                    );
                }
                Some(match name.as_str() {
                    "#default" | "" => Entry::Mode(None),
                    "#unnamed" => Entry::Mode(Some((
                        "http://www.w3.org/1999/XSL/Transform".to_owned(),
                        "unnamed".to_owned(),
                    ))),
                    n => Entry::Mode(Some(resolve(n)?)),
                })
            }
            Some(Initial::Template { name, params: ps }) => {
                entry_params(ps, &context_item, &mut template_params, &mut tunnel_params)?;
                Some(Entry::Template(resolve(name)?))
            }
            Some(Initial::Function { name, params: ps }) => {
                for p in ps {
                    let check = XPathCheck {
                        xpath: p.select.clone(),
                        namespaces: p.namespaces.clone(),
                    };
                    function_params.push(
                        xpath(
                            &check,
                            &[],
                            context_item.clone(),
                            stylesheet.schema.as_ref(),
                        )
                        .map_err(Failure::Unsupported)?,
                    );
                }
                Some(Entry::Function(resolve(name)?, ps.len()))
            }
        };
        // The base output URI: the test's `output/@file`, relative to the
        // test set, and `#absent` for none. A test that names no file
        // leaves the choice to the processor: `results/` and the test's
        // name, beside the test set.
        let named = test.output.as_ref().and_then(|o| o.file.clone());
        let file = named.unwrap_or_else(|| format!("results/{}.xml", request.test_case.name));
        let base_output_uri = (file != "#absent").then(|| {
            let set = file_uri(&request.test_set.file);
            urdr_xml_parse::uri::resolve_reference(&file, &set).unwrap_or(set)
        });
        let result_base = base_output_uri.clone();
        let raw = test.output.as_ref().and_then(|o| o.tree) == Some(false);
        // A streamed source in an initial mode, with no selection or
        // parameters of the mode, goes through the streaming executor
        // when it can stream the stylesheet and writes XML, which the
        // runner reads back for the assertions.
        let streamer = match (&streamed, &entry) {
            (Some(_), Some(Entry::Mode(mode)))
                if select.is_none()
                    && template_params.is_empty()
                    && tunnel_params.is_empty()
                    && !raw
                    && xml_output(stylesheet) =>
            {
                urdr_xslt::stream::Streamer::new(stylesheet, mode.as_ref())?
            }
            _ => None,
        };
        // A source streamed into a streamable initial mode is the initial
        // match selection only: the global context item cannot be a
        // streamed node (XSLT 3.0, section 2.3.2), so there is none.
        let (context_item, select) = match (&streamed, &entry) {
            (Some(_), Some(Entry::Mode(mode)))
                if select.is_none()
                    && urdr_xslt::streamability::stream_gen(stylesheet)
                        .modes
                        .contains(&mode.clone().or_else(|| {
                            stylesheet
                                .settings
                                .default_mode
                                .as_ref()
                                .map(|n| (n.uri.clone(), n.local.clone()))
                        })) =>
            {
                (None, context_item.map(Sequence::one))
            }
            _ => (context_item, select),
        };
        let options = TransformOptions {
            xml11: needs_feature(request, "XML_1.1"),
            entry,
            context_item,
            select,
            params,
            documents: Some(Arc::clone(&available) as Arc<dyn urdr_xq_exec::AvailableDocuments>),
            // A used package with whitespace rules of its own reads the
            // suite's files with them.
            package_documents: Some(Arc::new(crate::urdr::available::WithRules(Arc::clone(
                &available,
            )))),
            // `fn:transform` in the stylesheet runs on the same
            // processor, over the same files.
            transformer: Some(Arc::new(crate::urdr::transform::SuiteTransformer {
                available: Arc::clone(&available),
                packages: packages.to_vec(),
            })),
            modules: Some(Arc::clone(modules)),
            // The environment's schemas for source documents are loaded
            // schemas of the processor: validation finds in them what
            // the stylesheet does not import.
            validation_schemas: request
                .environment
                .iter()
                .filter_map(|e| source_schema(e, &request.catalog.root).ok())
                .collect(),
            max_call_depth: Some(crate::urdr::CALL_DEPTH),
            // A runaway test stops instead of holding up the run.
            interrupt: urdr_xq_exec::Interrupt::with(
                Some(std::time::Instant::now() + std::time::Duration::from_secs(CASE_SECONDS)),
                None,
            ),
            current_datetime: None,
            template_params,
            tunnel_params,
            function_params,
            messages: Some(Arc::clone(messages)),
            // The suite's `enable_assertions` dependency is met.
            assertions: true,
            base_output_uri,
            // `output/@tree="no"`: the raw result, without building
            // a result tree from it (XSLT 3.0, section 2.3.6).
            raw,
            // The transformation of the test runs as a user's does.
            // One test runs at a time, so there is no count to share.
            cores: self.cores.0,
            shared_cores: None,
        };
        if let (Some(streamer), Some((bytes, uri, external))) = (streamer, streamed) {
            let mut out = Vec::new();
            let parse = ParseOptions {
                base_uri: uri.as_deref(),
                xml11: true,
                resolver: external.then_some(&*available as &dyn urdr_xml_parse::EntityResolver),
                ..ParseOptions::default()
            };
            streamer.run(stylesheet, &mut bytes.as_slice(), parse, &mut out, &options)?;
            let principal = streamed_result(&out)?;
            let output = urdr_xslt::output::output_settings(stylesheet, None)
                .and_then(|o| o.params(&principal));
            let result = urdr_xslt::TransformResult {
                principal: principal.clone(),
                output,
                result_documents: Vec::new(),
            };
            return Ok((principal, result));
        }
        let result = urdr_xslt::transform(stylesheet, options)?;
        // The principal is already a result tree unless `build-tree`
        // says otherwise; the assertions still read a tree then, unless
        // the test asks for the raw result (`output/@tree="no"`).
        let single_document = matches!(
            result.principal.iter().collect::<Vec<_>>().as_slice(),
            [Item::Node(n)] if n.kind() == urdr_xdm::NodeKind::Document
        );
        // Only nodes: atomic values and maps stay as they are for the
        // assertions on values.
        let nodes = result.principal.iter().all(|i| matches!(i, Item::Node(_)));
        let principal = if raw || single_document || !nodes || result.principal.is_empty() {
            result.principal.clone()
        } else {
            urdr_xslt::result_tree(result.principal.clone(), None, result_base.as_deref())
                .unwrap_or_else(|_| result.principal.clone())
        };
        Ok((principal, result))
    }
}

/// Whether the test, or its test set, needs the `streaming-fallback`
/// feature.
fn needs_fallback(request: &XsltRequest<'_>) -> bool {
    needs_feature(request, "streaming-fallback")
}

/// The stylesheet a source document names in its `xml-stylesheet`
/// processing instruction (the W3C recommendation "Associating Style
/// Sheets with XML documents"): its file and its URI, with the fragment
/// identifier that names a stylesheet embedded in a document.
fn stylesheet_of(source: &Path) -> Result<(PathBuf, String), String> {
    let text =
        std::fs::read(source).map_err(|e| format!("cannot read {}: {e}", source.display()))?;
    let options = ParseOptions {
        base_uri: None,
        ..ParseOptions::default()
    };
    let tree = urdr_xml_parse::parse_tree(&text[..], options)
        .map_err(|e| format!("cannot read {}: {e}", source.display()))?;
    let href = tree
        .root_handle()
        .children()
        .filter(|n| n.kind() == urdr_xdm::NodeKind::ProcessingInstruction)
        .filter(|n| n.name().is_some_and(|q| q.local_name() == "xml-stylesheet"))
        .find_map(|n| {
            let data = n.string_value();
            let attrs = pseudo_attributes(&data);
            let get = |name: &str| {
                attrs
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
            };
            let xslt = get("type").is_none_or(|t| {
                matches!(
                    t.as_str(),
                    "text/xsl" | "application/xslt+xml" | "text/xml" | "application/xml"
                )
            });
            (xslt && get("alternate").as_deref() != Some("yes"))
                .then(|| get("href"))
                .flatten()
        })
        .ok_or_else(|| format!("{} names no stylesheet", source.display()))?;
    let (path, fragment) = match href.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (href.as_str(), None),
    };
    let file = if path.is_empty() {
        source.to_path_buf()
    } else {
        source.parent().unwrap_or(Path::new(".")).join(path)
    };
    let uri = match fragment {
        Some(f) => format!("{}#{f}", file_uri(&file)),
        None => file_uri(&file),
    };
    Ok((file, uri))
}

/// The pseudo-attributes of an `xml-stylesheet` processing instruction,
/// with the predefined entity references expanded.
fn pseudo_attributes(data: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = data.trim_start();
    while let Some((name, after)) = rest.split_once('=') {
        let after = after.trim_start();
        let Some(quote) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            break;
        };
        let Some((value, tail)) = after[1..].split_once(quote) else {
            break;
        };
        let value = value
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&");
        out.push((name.trim().to_owned(), value));
        rest = tail.trim_start();
    }
    out
}

/// Whether the test or its test set is written for a processor without
/// `feature` (a dependency on it that is not `satisfied`).
fn refuses_feature(request: &XsltRequest<'_>, feature: &str) -> bool {
    request
        .test_set
        .dependencies
        .iter()
        .chain(&request.test_case.dependencies)
        .any(|d| {
            d.kind == "feature" && !d.satisfied && d.value.split_whitespace().any(|v| v == feature)
        })
}

/// Whether the test or its test set needs `feature` (a dependency on it
/// that is `satisfied`).
fn needs_feature(request: &XsltRequest<'_>, feature: &str) -> bool {
    request
        .test_set
        .dependencies
        .iter()
        .chain(&request.test_case.dependencies)
        .any(|d| {
            d.kind == "feature" && d.satisfied && d.value.split_whitespace().any(|v| v == feature)
        })
}

/// Whether the stylesheet's principal output uses the `xml` method: only
/// then can the result tree the assertions read be read back from the
/// output of the streaming executor.
fn xml_output(stylesheet: &urdr_xslt::compile::Stylesheet) -> bool {
    urdr_xslt::output::output_settings(stylesheet, None)
        .and_then(|o| o.params(&Sequence::default()))
        .is_ok_and(|p| p.method == urdr_xml_serialize::Method::Xml)
}

/// The XML output of the streaming executor read back as a document
/// node, for the assertions: the markup after its XML declaration as the
/// document's children.
fn streamed_result(out: &[u8]) -> Result<Sequence, Failure> {
    let text = String::from_utf8_lossy(out);
    let items = {
        let body = match text.strip_prefix("<?xml") {
            Some(rest) => rest.split_once("?>").map_or("", |(_, r)| r),
            None => &text,
        };
        let wrapped = format!("<urdr-streamed>{body}</urdr-streamed>");
        let tree = urdr_xml_parse::tree::parse_tree(wrapped.as_bytes(), ParseOptions::default())
            .map_err(|e| {
                Failure::Error(
                    "err:SERE0001".into(),
                    format!("the streamed result is not well-formed: {e}"),
                )
            })?;
        tree.root_handle()
            .children()
            .find(|c| c.kind() == urdr_xdm::NodeKind::Element)
            .map(|w| w.children().map(Item::Node).collect())
            .unwrap_or_default()
    };
    Ok(urdr_xslt::result_tree(items, None, None)?)
}

/// Evaluates the parameters of the initial mode or template into the
/// ordinary and tunnel parameter maps.
fn entry_params(
    ps: &[XsltParam],
    context_item: &Option<Item>,
    params: &mut HashMap<(String, String), Sequence>,
    tunnel: &mut HashMap<(String, String), Sequence>,
) -> Result<(), Failure> {
    for p in ps {
        let name = p
            .name
            .as_deref()
            .ok_or(Failure::Unsupported("a parameter without a name".into()))?;
        let ctx = NameContext {
            namespaces: Arc::new(p.namespaces.clone()),
            default_element_namespace: String::new(),
        };
        let q = resolve_qname(name, &ctx, None).map_err(|e| Failure::Unsupported(e.to_string()))?;
        let check = XPathCheck {
            xpath: p.select.clone(),
            namespaces: p.namespaces.clone(),
        };
        let v = xpath(&check, &[], context_item.clone(), None).map_err(Failure::Unsupported)?;
        if p.tunnel { &mut *tunnel } else { &mut *params }.insert((q.uri, q.local), v);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::file_uri;

    /// A collection's URI names no file. It must come out as the
    /// stylesheet's base URI resolves it, also when the suite's path has
    /// `..` in it, as the default path has.
    #[test]
    fn a_name_that_is_no_file_gets_the_real_path_of_its_directory() {
        let dir = std::env::temp_dir();
        let real = std::fs::canonicalize(&dir).expect("the temporary directory exists");
        let name = "urdr-no-such-collection.xml";
        let direct = file_uri(&real.join(name));
        assert!(!direct.contains(".."));
        let sub = real.join("urdr-file-uri-test");
        std::fs::create_dir_all(&sub).expect("a directory to go through");
        let through = sub.join("..").join(name);
        assert_eq!(file_uri(&through), direct);
        let _ = std::fs::remove_dir(&sub);
    }
}
