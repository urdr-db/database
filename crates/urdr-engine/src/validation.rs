//! Checking a document's text against its schemas before it is stored
//! (work package ST-08, decision `validate-request`): the `Validate`
//! request, which an editor sends as the user types.
//!
//! The schemas come from the database, as decision `schema-sources`
//! describes: named by the request, or found through the document's
//! location hints (`xml-model` processing instructions,
//! `xsi:schemaLocation`, `xsi:noNamespaceSchemaLocation` and the DOCTYPE),
//! resolved against the document's own path. Each hint is checked in its
//! own language (protocol 1.7): XML Schema, RELAX NG in XML or compact
//! syntax with the Schematron rules a grammar embeds (as TEI's
//! `tei_all.rng` carries them), ISO Schematron, and DTD. Includes,
//! imports, external references and external subsets resolve the same
//! way. A schema on the web is downloaded once from a site the
//! administrator lists and read from the server's copy after that
//! (package SA-08, [`crate::schemas`]).

use urdr_security::access::Action;
use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::doctype::DocumentType;
use urdr_xml_parse::{ParseOptions, parse_document};
use urdr_xml_validate::xsd::{self, ValidationErrorKind};
use urdr_xml_validate::{dtd, rng, schematron};
use urdr_xq_exec::SchemaXPath;

use crate::available::join;
use crate::error::{EngineError, ErrorCode};
use crate::schemas::{DtdSources, Sources, UriSources, resolve};

const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
const XS: &str = "http://www.w3.org/2001/XMLSchema";
const RNG: &str = "http://relaxng.org/ns/structure/1.0";
const SCH: &str = "http://purl.oclc.org/dsdl/schematron";

/// How a [`Session::validate`](crate::Session::validate) check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationStatus {
    /// The document is valid against its schemas: no issue is an error.
    Valid,
    /// The document breaks a schema; the report lists how.
    Invalid,
    /// No schema was named or found, so nothing was checked; the
    /// report's note says why.
    NoSchema,
}

/// The language of a schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaLanguage {
    /// XML Schema.
    Xsd,
    /// RELAX NG, in XML or compact syntax.
    RelaxNg,
    /// ISO Schematron, standalone or embedded in a RELAX NG grammar.
    Schematron,
    /// A document type definition.
    Dtd,
}

impl SchemaLanguage {
    /// A short name: `xsd`, `relax-ng`, `schematron` or `dtd`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            SchemaLanguage::Xsd => "xsd",
            SchemaLanguage::RelaxNg => "relax-ng",
            SchemaLanguage::Schematron => "schematron",
            SchemaLanguage::Dtd => "dtd",
        }
    }
}

/// How much an issue matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueSeverity {
    /// The document breaks the schema.
    Error,
    /// Advice: a Schematron check with the role `warning`, `warn` or
    /// `nonfatal`. It does not make the document invalid.
    Warning,
    /// Information: a Schematron check with the role `info` or
    /// `information`. It does not make the document invalid.
    Info,
}

/// One way the document breaks its schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationIssue {
    /// The constraint broken: for XSD its name, such as
    /// `cvc-complex-type.2.4`, empty for what the validator cannot check
    /// yet; for Schematron the check's `id`, if it has one; empty for
    /// RELAX NG and DTD.
    pub constraint: String,
    /// Where: the path of the element or attribute, with the position of
    /// each element among its siblings of the same name, such as
    /// `/letters[1]/letter[2]/@date`. Names in a namespace without a
    /// prefix are written `Q{uri}local`. Every language gives paths in
    /// this form; empty for an error in a DTD's declarations.
    pub path: String,
    /// What is wrong, for people.
    pub message: String,
    /// The language of the schema that found it.
    pub language: SchemaLanguage,
    /// How much it matters.
    pub severity: IssueSeverity,
}

/// The result of checking a document against its schemas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationReport {
    pub status: ValidationStatus,
    /// The schema documents used, as paths such as `/archive/letters.xsd`
    /// or the addresses of web copies.
    pub schemas: Vec<String>,
    /// Every problem found: per language in the order checked, and in
    /// document order as each validator met them.
    pub issues: Vec<ValidationIssue>,
    /// Why nothing was checked, with [`ValidationStatus::NoSchema`];
    /// otherwise what was left out, such as a hint whose schema is not
    /// stored, or empty.
    pub note: String,
    /// The languages the document was checked in, in the order checked.
    pub languages: Vec<SchemaLanguage>,
    /// Plain `http:` schemas the document needs that were not downloaded,
    /// as the user has not agreed to plain http and nobody downloaded
    /// them before. A client asks the user, telling them the dangers,
    /// and checks again agreeing.
    pub http_schemas: Vec<String>,
}

/// How a hint's schema is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Xsd,
    RelaxNg,
    /// RELAX NG compact syntax.
    Compact,
    Schematron,
    Dtd,
    /// Named by the request without a telling extension: the document
    /// element says.
    Detect,
    /// A language the server does not read.
    Unknown,
}

/// A schema a document names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hint {
    pub(crate) kind: Kind,
    /// Where, as written; empty for a DTD that is only an internal subset.
    pub(crate) location: String,
    /// The Schematron phase an `xml-model` processing instruction names.
    pub(crate) phase: Option<String>,
}

/// The pseudo-attributes of a processing instruction, such as those of
/// `xml-model`: `name="value"` or `name='value'`, until one does not read.
pub(crate) fn pseudo_attributes(data: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = data;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim().to_owned();
        let after = rest[eq + 1..].trim_start();
        let Some(quote) = after.chars().next().filter(|q| *q == '"' || *q == '\'') else {
            break;
        };
        let Some(end) = after[1..].find(quote).map(|e| e + 1) else {
            break;
        };
        out.push((name, after[1..end].to_owned()));
        rest = &after[end + 1..];
    }
    out
}

/// The kind of the schema at `href`, from an `xml-model`'s
/// `schematypens`, else its `type`, else its file name.
pub(crate) fn kind_of(href: &str, typens: Option<&str>, mime: Option<&str>) -> Kind {
    let lower = href.to_ascii_lowercase();
    let lower = lower.split(['#', '?']).next().unwrap_or_default();
    match typens.map(str::trim) {
        Some(XS) => return Kind::Xsd,
        Some(RNG) if lower.ends_with(".rnc") => return Kind::Compact,
        Some(RNG) => return Kind::RelaxNg,
        Some(SCH) => return Kind::Schematron,
        Some(t) if !t.is_empty() => return Kind::Unknown,
        _ => {}
    }
    match mime.map(|m| m.trim().to_ascii_lowercase()).as_deref() {
        Some("application/xml-dtd") => return Kind::Dtd,
        Some("application/relax-ng-compact-syntax") => return Kind::Compact,
        _ => {}
    }
    if lower.ends_with(".xsd") {
        Kind::Xsd
    } else if lower.ends_with(".rng") {
        Kind::RelaxNg
    } else if lower.ends_with(".rnc") {
        Kind::Compact
    } else if lower.ends_with(".sch") {
        Kind::Schematron
    } else if lower.ends_with(".dtd") {
        Kind::Dtd
    } else {
        Kind::Unknown
    }
}

/// The schema an `xml-model` processing instruction names.
fn xml_model(data: &str) -> Option<Hint> {
    let attrs = pseudo_attributes(data);
    let get = |n: &str| attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
    let href = get("href")?.trim();
    if href.is_empty() {
        return None;
    }
    Some(Hint {
        kind: kind_of(href, get("schematypens"), get("type")),
        location: href.to_owned(),
        phase: get("phase")
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned),
    })
}

/// Every schema a document names, in the order written: `xml-model`
/// processing instructions before the document element, then the
/// document element's `xsi:` hints, then the DOCTYPE's external subset,
/// or its internal subset when that declares elements.
pub(crate) fn all_hints(doc: &NodeHandle, doctype: Option<&DocumentType>) -> Vec<Hint> {
    let mut out = Vec::new();
    let xsd = |location: &str| Hint {
        kind: Kind::Xsd,
        location: location.to_owned(),
        phase: None,
    };
    for child in doc.children() {
        match child.kind() {
            NodeKind::ProcessingInstruction => {
                if child.name().is_some_and(|n| n.local_name() == "xml-model")
                    && let Some(hint) = xml_model(&child.string_value())
                {
                    out.push(hint);
                }
            }
            NodeKind::Element => {
                for a in child.attributes() {
                    let Some(n) = a.name() else { continue };
                    if n.namespace() != Some(XSI) {
                        continue;
                    }
                    let value = a.string_value();
                    match n.local_name() {
                        "noNamespaceSchemaLocation" if !value.trim().is_empty() => {
                            out.push(xsd(value.trim()));
                        }
                        // Pairs of namespace and location.
                        "schemaLocation" => {
                            let words: Vec<&str> = value.split_whitespace().collect();
                            out.extend(words.chunks(2).filter_map(|p| p.get(1).map(|s| xsd(s))));
                        }
                        _ => {}
                    }
                }
                break;
            }
            _ => {}
        }
    }
    if let Some(dt) = doctype {
        match dt.system_id.as_deref().map(str::trim) {
            Some(system) if !system.is_empty() => out.push(Hint {
                kind: Kind::Dtd,
                location: system.to_owned(),
                phase: None,
            }),
            // A DOCTYPE that only declares entities is no schema.
            _ if !dt.elements.is_empty() => out.push(Hint {
                kind: Kind::Dtd,
                location: String::new(),
                phase: None,
            }),
            _ => {}
        }
    }
    out
}

/// The locations a document names for its XSD schema, in the order
/// written: `xml-model` processing instructions before the document
/// element, then the document element's `xsi:` hints.
pub(crate) fn hints(doc: &NodeHandle) -> Vec<String> {
    all_hints(doc, None)
        .into_iter()
        .filter(|h| h.kind == Kind::Xsd)
        .map(|h| h.location)
        .collect()
}

/// Checks `data` as the document at `path` of `database` would be stored,
/// against `schema` (a path in the server such as `/archive/letters.xsd`,
/// relative to the document, or an `https:` address) or, without one, the
/// schemas its location hints name.
pub(crate) fn validate(
    sources: Sources<'_>,
    database: &str,
    path: &str,
    data: &[u8],
    schema: &str,
) -> Result<ValidationReport, EngineError> {
    // The document's place decides what relative hints mean, so the user
    // must be able to read there, as for a stored document.
    let (collection, _) = path
        .rsplit_once('/')
        .filter(|(c, n)| !c.is_empty() && !n.is_empty())
        .ok_or_else(|| {
            EngineError::new(
                ErrorCode::RES0003,
                format!("document path {path:?} names no collection"),
            )
        })?;
    sources.resources.check(
        sources.user,
        &Action::Read {
            database,
            collection,
        },
    )?;
    let base = join(database, path);
    let options = ParseOptions {
        base_uri: Some(&base),
        ..ParseOptions::default()
    };
    let (tree, doctype) = parse_document(data, options).map_err(|e| {
        EngineError::new(
            ErrorCode::DOC0001,
            format!("{} (at byte {})", e.message(), e.offset()),
        )
    })?;
    let doc = tree.root_handle();

    let named: Vec<Hint> = if schema.is_empty() {
        all_hints(&doc, doctype.as_ref())
    } else {
        let kind = match kind_of(schema, None, None) {
            Kind::Unknown => Kind::Detect,
            k => k,
        };
        vec![Hint {
            kind,
            location: schema.to_owned(),
            phase: None,
        }]
    };
    if named.is_empty() {
        return Ok(no_schema(
            "the document names no schema: add an xml-model processing instruction, \
             xsi:schemaLocation, xsi:noNamespaceSchemaLocation or a DOCTYPE",
            Vec::new(),
        ));
    }
    let mut run = Run {
        sources: &sources,
        uris: UriSources(&sources),
        doc: &doc,
        base: &base,
        data,
        doctype: doctype.as_ref(),
        issues: Vec::new(),
        notes: Vec::new(),
        languages: Vec::new(),
        asked: 0,
    };
    run.all(&named)?;
    if let Some(e) = sources.failure.take() {
        return Err(e);
    }
    let Run {
        issues,
        notes,
        languages,
        ..
    } = run;
    let http_schemas = sources.needs_http.into_inner();
    let schemas = sources.used.into_inner();
    if languages.is_empty() {
        let note = if notes.is_empty() {
            "the document names no schema the server reads".to_owned()
        } else {
            notes.join("; ")
        };
        return Ok(ValidationReport {
            http_schemas,
            ..no_schema(note, schemas)
        });
    }
    let invalid = issues.iter().any(|i| i.severity == IssueSeverity::Error);
    Ok(ValidationReport {
        status: if invalid {
            ValidationStatus::Invalid
        } else {
            ValidationStatus::Valid
        },
        schemas,
        issues,
        note: notes.join("; "),
        languages,
        http_schemas,
    })
}

fn no_schema(note: impl Into<String>, schemas: Vec<String>) -> ValidationReport {
    ValidationReport {
        status: ValidationStatus::NoSchema,
        schemas,
        issues: Vec::new(),
        note: note.into(),
        languages: Vec::new(),
        http_schemas: Vec::new(),
    }
}

/// A compiled RELAX NG grammar, as validation keeps it
/// ([`crate::schema_cache`]): the grammar, and the Schematron rules it
/// carries when they were asked for and it has any, or why they could not
/// be read.
pub(crate) struct Grammar {
    rng: rng::Schema,
    rules: Option<Result<schematron::Schema, String>>,
}

impl std::fmt::Debug for Grammar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Grammar").finish_non_exhaustive()
    }
}

/// One check of a document against the schemas it names.
struct Run<'r, 'a> {
    sources: &'r Sources<'a>,
    uris: UriSources<'a, 'r>,
    doc: &'r NodeHandle,
    base: &'r str,
    data: &'r [u8],
    doctype: Option<&'r DocumentType>,
    issues: Vec<ValidationIssue>,
    notes: Vec<String>,
    languages: Vec<SchemaLanguage>,
    /// How many of [`Sources::needs_http`] are noted already.
    asked: usize,
}

impl Run<'_, '_> {
    fn checked(&mut self, language: SchemaLanguage) {
        if !self.languages.contains(&language) {
            self.languages.push(language);
        }
    }

    fn not_stored(&mut self, location: &str) {
        let shown = resolve(location, self.base).unwrap_or_else(|u| u);
        self.notes.push(format!("the schema {shown} is not stored"));
    }

    /// The failure a resolver met, or `make`'s error.
    fn unusable(&self, make: impl FnOnce() -> EngineError) -> EngineError {
        self.sources.failure.take().unwrap_or_else(make)
    }

    /// Checks every hint: the XSD hints together, as one schema, then the
    /// others one by one.
    fn all(&mut self, named: &[Hint]) -> Result<(), EngineError> {
        let xsd_locations: Vec<&str> = named
            .iter()
            .filter(|h| h.kind == Kind::Xsd)
            .map(|h| h.location.as_str())
            .collect();
        if !xsd_locations.is_empty() {
            let checked = self.xsd(&xsd_locations);
            self.unless_agreement_needed(checked)?;
        }
        // A Schematron hint that names a grammar runs its embedded rules,
        // so the grammar's own hint need not run them again.
        let schematron_targets: Vec<String> = named
            .iter()
            .filter(|h| h.kind == Kind::Schematron)
            .map(|h| resolve(&h.location, self.base).unwrap_or_else(|u| u))
            .collect();
        for hint in named.iter().filter(|h| h.kind != Kind::Xsd) {
            let checked = match hint.kind {
                Kind::Dtd => self.dtd(&hint.location),
                Kind::RelaxNg => {
                    let target = resolve(&hint.location, self.base).unwrap_or_else(|u| u);
                    let embedded = !schematron_targets.contains(&target);
                    self.relax_ng(&hint.location, embedded)
                }
                Kind::Compact => self.compact(&hint.location),
                Kind::Schematron => self.schematron(&hint.location, hint.phase.as_deref()),
                Kind::Detect => self.detect(&hint.location),
                Kind::Unknown => {
                    self.notes.push(format!(
                        "the schema {} is in a language the server does not read",
                        hint.location
                    ));
                    Ok(())
                }
                Kind::Xsd => Ok(()),
            };
            self.unless_agreement_needed(checked)?;
        }
        Ok(())
    }

    /// `checked`, or the failure a resolver kept; but when the check
    /// stopped at a plain `http:` schema the user has not agreed to
    /// download, a note instead, so the other hints are still checked
    /// and the client can ask.
    fn unless_agreement_needed(
        &mut self,
        checked: Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let needed = self.sources.needs_http.borrow().len();
        if needed > self.asked {
            self.asked = needed;
            self.sources.failure.take();
            let addresses = self.sources.needs_http.borrow().clone();
            if let Some(url) = addresses.last() {
                self.notes.push(format!(
                    "the schema {url} is on plain http: and was not downloaded; \
                     it is downloaded once you agree to plain http"
                ));
            }
            return Ok(());
        }
        checked?;
        match self.sources.failure.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// A schema the request names whose file name does not tell its
    /// language: its document element does.
    fn detect(&mut self, location: &str) -> Result<(), EngineError> {
        let Some(root) = self.uris.root(location, self.base)? else {
            self.not_stored(location);
            return Ok(());
        };
        let namespace = element_namespace(&root);
        // Read again by the language's own reader below, so it is listed
        // once.
        self.sources.used.borrow_mut().pop();
        match namespace.as_deref() {
            Some(XS) => self.xsd(&[location]),
            Some(RNG) => self.relax_ng(location, true),
            Some(SCH) => self.schematron(location, None),
            _ => Err(EngineError::new(
                ErrorCode::SCHM0001,
                format!(
                    "{location} is not a schema the server reads: XML Schema, RELAX NG, \
                     Schematron or a DTD (.dtd)"
                ),
            )),
        }
    }

    fn xsd(&mut self, locations: &[&str]) -> Result<(), EngineError> {
        let key = self.key("xsd", locations);
        let cache = &self.sources.web.compiled;
        let compiled = if let Some((schema, used)) = cache.get(&key, self.sources) {
            self.sources.used.borrow_mut().extend(used);
            schema
        } else {
            let Some(schema) = self.compile_xsd(locations)? else {
                return Ok(());
            };
            schema
        };
        self.checked(SchemaLanguage::Xsd);
        self.xsd_issues(&compiled);
        Ok(())
    }

    /// The cache key for checking with the schema at `locations`, in
    /// `language`: the locations as they resolve, so the same schema named
    /// from two places is one entry.
    fn key(&self, language: &str, locations: &[&str]) -> String {
        let mut key = format!("validate\n{language}");
        for l in locations {
            key.push('\n');
            key.push_str(&resolve(l, self.base).unwrap_or_else(|u| u));
        }
        key
    }

    /// Compiles the XML Schema at `locations` and keeps it; `None` when one
    /// of its documents is not stored, which the notes say.
    fn compile_xsd(
        &mut self,
        locations: &[&str],
    ) -> Result<Option<std::sync::Arc<xsd::Schema>>, EngineError> {
        let key = self.key("xsd", locations);
        self.sources.take_prints();
        let first_used = self.sources.used.borrow().len();
        let mut roots = Vec::new();
        for location in locations {
            match resolve(location, self.base) {
                Err(uri) => roots.push(self.sources.web(&uri)?),
                Ok(p) => match self.sources.stored(&p) {
                    Ok(root) => roots.push(root),
                    // Without every document the schema is not whole, so
                    // nothing is checked in XSD.
                    Err(e) if e.code == ErrorCode::RES0001 => {
                        self.not_stored(location);
                        return Ok(None);
                    }
                    Err(e) => return Err(e),
                },
            }
        }
        let compiled = xsd::load_with(&roots, self.sources).map_err(|e| {
            // A refused or failed download of an include or import is
            // reported as itself, with its own code.
            self.unusable(|| {
                EngineError::new(
                    ErrorCode::SCHM0001,
                    format!("the schema {} is not usable: {e}", locations.join(", ")),
                )
            })
        })?;
        if let Some(e) = self.sources.failure.take() {
            return Err(e);
        }
        let compiled = std::sync::Arc::new(compiled);
        let used = self.sources.used.borrow()[first_used..].to_vec();
        self.sources
            .web
            .compiled
            .put(&key, self.sources.take_prints(), used, &compiled);
        Ok(Some(compiled))
    }

    fn xsd_issues(&mut self, compiled: &xsd::Schema) {
        if let Err(errors) = xsd::validate(compiled, self.doc) {
            self.issues
                .extend(errors.into_iter().map(|e| ValidationIssue {
                    constraint: match e.kind {
                        ValidationErrorKind::Invalid(c) => c.to_owned(),
                        ValidationErrorKind::Unsupported => String::new(),
                    },
                    path: e.path,
                    message: match e.kind {
                        ValidationErrorKind::Invalid(_) => e.message,
                        ValidationErrorKind::Unsupported => {
                            format!("not checked: {}", e.message)
                        }
                    },
                    language: SchemaLanguage::Xsd,
                    severity: IssueSeverity::Error,
                }));
        }
    }

    fn relax_ng(&mut self, location: &str, embedded: bool) -> Result<(), EngineError> {
        let key = self.key(if embedded { "rng+sch" } else { "rng" }, &[location]);
        if let Some((grammar, used)) = self.sources.web.grammars.get(&key, self.sources) {
            self.sources.used.borrow_mut().extend(used);
            self.use_grammar(location, &grammar);
            return Ok(());
        }
        self.sources.take_prints();
        let first_used = self.sources.used.borrow().len();
        let Some(root) = self.uris.root(location, self.base)? else {
            self.not_stored(location);
            return Ok(());
        };
        // Documents in the wild name an XSD with RELAX NG's schematypens
        // (the TEI fixture does): the schema's own element decides.
        match element_namespace(&root).as_deref() {
            Some(XS) => {
                self.sources.used.borrow_mut().pop();
                return self.xsd(&[location]);
            }
            Some(SCH) => {
                self.sources.used.borrow_mut().pop();
                return self.schematron(location, None);
            }
            _ => {}
        }
        let schema = rng::load_with(&root, &self.uris).map_err(|e| {
            self.unusable(|| {
                EngineError::new(
                    ErrorCode::SCHM0001,
                    format!("the schema {location} is not usable: {e}"),
                )
            })
        })?;
        // Rules the grammar carries are a bonus: when they cannot run, the
        // grammar's own check still stands.
        let rules = if embedded && has_schematron(&root) {
            match schematron::load_embedded(&root, &SchemaXPath, &self.uris) {
                Ok(rules) => Some(Ok(rules)),
                Err(e) => {
                    if let Some(f) = self.sources.failure.take() {
                        return Err(f);
                    }
                    Some(Err(e.to_string()))
                }
            }
        } else {
            None
        };
        let grammar = std::sync::Arc::new(Grammar { rng: schema, rules });
        self.keep_grammar(&key, first_used, &grammar);
        self.use_grammar(location, &grammar);
        Ok(())
    }

    /// Keeps `grammar`, read from the documents listed in
    /// [`Sources::used`] from `first_used` on.
    fn keep_grammar(&self, key: &str, first_used: usize, grammar: &std::sync::Arc<Grammar>) {
        let used = self.sources.used.borrow()[first_used..].to_vec();
        self.sources
            .web
            .grammars
            .put(key, self.sources.take_prints(), used, grammar);
    }

    fn use_grammar(&mut self, location: &str, grammar: &Grammar) {
        self.checked(SchemaLanguage::RelaxNg);
        self.rng_issues(&grammar.rng);
        match &grammar.rules {
            Some(Ok(rules)) => self.run_schematron(location, rules, None),
            Some(Err(e)) => self.notes.push(format!(
                "the Schematron rules in {location} were not checked: {e}"
            )),
            None => {}
        }
    }

    fn compact(&mut self, location: &str) -> Result<(), EngineError> {
        let key = self.key("rnc", &[location]);
        if let Some((grammar, used)) = self.sources.web.grammars.get(&key, self.sources) {
            self.sources.used.borrow_mut().extend(used);
            self.use_grammar(location, &grammar);
            return Ok(());
        }
        self.sources.take_prints();
        let first_used = self.sources.used.borrow().len();
        let Some((text, base)) = self.uris.text(location, self.base)? else {
            self.not_stored(location);
            return Ok(());
        };
        let schema = rng::load_compact(&text, Some(&base), &self.uris).map_err(|e| {
            self.unusable(|| {
                EngineError::new(
                    ErrorCode::SCHM0001,
                    format!("the schema {location} is not usable: {e}"),
                )
            })
        })?;
        let grammar = std::sync::Arc::new(Grammar {
            rng: schema,
            rules: None,
        });
        self.keep_grammar(&key, first_used, &grammar);
        self.use_grammar(location, &grammar);
        Ok(())
    }

    fn rng_issues(&mut self, schema: &rng::Schema) {
        if let Err(errors) = rng::validate(schema, self.doc) {
            let doc = self.doc;
            self.issues
                .extend(errors.into_iter().map(|e| ValidationIssue {
                    constraint: String::new(),
                    path: canonical(doc, &e.path),
                    message: e.message,
                    language: SchemaLanguage::RelaxNg,
                    severity: IssueSeverity::Error,
                }));
        }
    }

    fn schematron(&mut self, location: &str, phase: Option<&str>) -> Result<(), EngineError> {
        let Some(root) = self.uris.root(location, self.base)? else {
            self.not_stored(location);
            return Ok(());
        };
        let element = root
            .children()
            .find(|c| c.kind() == NodeKind::Element)
            .unwrap_or_else(|| root.clone());
        // Rules embedded in a RELAX NG grammar or an XSD's annotations.
        let is_schematron = element.name().is_some_and(|n| n.namespace() == Some(SCH));
        let loaded = if !is_schematron {
            schematron::load_embedded(&element, &SchemaXPath, &self.uris)
        } else {
            schematron::load(&element, &SchemaXPath, &self.uris)
        };
        let rules = loaded.map_err(|e| {
            self.unusable(|| {
                EngineError::new(
                    ErrorCode::SCHM0001,
                    format!("the schema {location} is not usable: {e}"),
                )
            })
        })?;
        self.run_schematron(location, &rules, phase);
        Ok(())
    }

    fn run_schematron(&mut self, location: &str, rules: &schematron::Schema, phase: Option<&str>) {
        let options = schematron::Options {
            phase: phase.map(str::to_owned),
        };
        match schematron::validate_with(rules, self.doc, &options, &self.uris) {
            Ok(report) => {
                self.checked(SchemaLanguage::Schematron);
                let doc = self.doc;
                self.issues
                    .extend(report.messages().map(|m| ValidationIssue {
                        constraint: m.id.clone().unwrap_or_default(),
                        path: canonical(doc, &m.location),
                        message: m.text.clone(),
                        language: SchemaLanguage::Schematron,
                        severity: severity(m.role.as_deref()),
                    }));
            }
            // A rule that fails while it runs, such as on a value it
            // cannot cast, stops the check; the others still stand.
            Err(e) => self
                .notes
                .push(format!("the Schematron rules in {location} stopped: {e}")),
        }
    }

    /// Checks the DTD the document's DOCTYPE names (`location` its system
    /// identifier, or empty for an internal subset alone) or, for one the
    /// request names, that DTD.
    fn dtd(&mut self, location: &str) -> Result<(), EngineError> {
        let own = self
            .doctype
            .and_then(|d| d.system_id.as_deref())
            .is_some_and(|s| s.trim() == location);
        let resolver = DtdSources {
            sources: self.sources,
            missing: std::cell::RefCell::default(),
        };
        let options = ParseOptions {
            base_uri: Some(self.base),
            resolver: Some(&resolver),
            ..ParseOptions::default()
        };
        let (tree, doctype) = if location.is_empty() {
            match self.doctype {
                Some(d) => (None, d.clone()),
                None => return Ok(()),
            }
        } else if own {
            // Read again with the external subset, so its defaults and
            // entities apply as a validating parser applies them.
            match parse_document(self.data, options) {
                Ok((tree, Some(d))) => (Some(tree), d),
                Ok((_, None)) => return Ok(()),
                Err(e) => return self.dtd_failed(location, &resolver, &e.to_string()),
            }
        } else {
            // A DTD the request names, for a document that may have no
            // DOCTYPE: read as if it had one.
            let Some(root) = self.doc.children().find(|c| c.kind() == NodeKind::Element) else {
                return Ok(());
            };
            let name = root
                .name()
                .map(|n| match n.prefix() {
                    Some(p) if !p.is_empty() => format!("{p}:{}", n.local_name()),
                    _ => n.local_name().to_owned(),
                })
                .unwrap_or_default();
            let quote = if location.contains('"') { '\'' } else { '"' };
            let text = format!("<!DOCTYPE {name} SYSTEM {quote}{location}{quote}><{name}/>");
            match parse_document(
                text.as_bytes(),
                ParseOptions {
                    namespaces: false,
                    ..options
                },
            ) {
                Ok((_, Some(mut d))) => {
                    // The document itself was read with namespaces.
                    d.namespaces = true;
                    (None, d)
                }
                Ok((_, None)) => return Ok(()),
                Err(e) => return self.dtd_failed(location, &resolver, &e.to_string()),
            }
        };
        let node = tree
            .as_ref()
            .map_or_else(|| self.doc.clone(), |t| t.root_handle());
        self.checked(SchemaLanguage::Dtd);
        if let Err(errors) = dtd::validate(&doctype, &node) {
            self.issues
                .extend(errors.into_iter().map(|e| ValidationIssue {
                    constraint: String::new(),
                    path: if e.path.is_empty() {
                        String::new()
                    } else {
                        canonical(&node, &e.path)
                    },
                    message: e.message,
                    language: SchemaLanguage::Dtd,
                    severity: IssueSeverity::Error,
                }));
        }
        Ok(())
    }

    fn dtd_failed(
        &mut self,
        location: &str,
        resolver: &DtdSources<'_, '_>,
        message: &str,
    ) -> Result<(), EngineError> {
        if let Some(e) = self.sources.failure.take() {
            return Err(e);
        }
        if let Some(missing) = resolver.missing.borrow().as_deref() {
            self.notes.push(format!("the DTD {missing} is not stored"));
            return Ok(());
        }
        Err(EngineError::new(
            ErrorCode::SCHM0001,
            format!("the DTD {location} is not usable: {message}"),
        ))
    }
}

/// The namespace of a schema document's element.
fn element_namespace(root: &NodeHandle) -> Option<String> {
    let element = match root.kind() {
        NodeKind::Document => root.children().find(|c| c.kind() == NodeKind::Element)?,
        _ => root.clone(),
    };
    element
        .name()
        .and_then(|n| n.namespace().map(str::to_owned))
}

/// Whether a RELAX NG grammar holds Schematron rules.
fn has_schematron(node: &NodeHandle) -> bool {
    node.children().any(|c| {
        c.kind() == NodeKind::Element
            && (c.name().is_some_and(|n| n.namespace() == Some(SCH)) || has_schematron(&c))
    })
}

/// The severity of a Schematron message with `role` (decision
/// `schematron-validity`).
fn severity(role: Option<&str>) -> IssueSeverity {
    match role.map(|r| r.trim().to_ascii_lowercase()).as_deref() {
        Some("warning" | "warn" | "nonfatal") => IssueSeverity::Warning,
        Some("info" | "information") => IssueSeverity::Info,
        _ => IssueSeverity::Error,
    }
}

/// `path`, as a validator wrote it, in the form XSD paths have:
/// `prefix:local` or `Q{uri}local` (for a name in a default namespace) or
/// `local`, with every element's position. Validators write names
/// differently (RELAX NG and DTD as in the text, Schematron always as
/// `Q{uri}local`), so the node is found first. A path that does not lead
/// to a node is kept as written.
fn canonical(doc: &NodeHandle, path: &str) -> String {
    node_at(doc, path).map_or_else(|| path.to_owned(), |n| node_path(&n))
}

/// The steps of a path, split at slashes outside `Q{…}`.
fn steps(path: &str) -> Option<Vec<&str>> {
    let rest = path.strip_prefix('/')?;
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, c) in rest.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            '/' if depth == 0 => {
                out.push(&rest[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&rest[start..]);
    out.retain(|s| !s.is_empty());
    Some(out)
}

/// Whether `node`'s name is the step's `name`: `Q{uri}local`,
/// `prefix:local` or `local` (no prefix).
fn named(node: &NodeHandle, name: &str) -> bool {
    let Some(q) = node.name() else { return false };
    if let Some(rest) = name.strip_prefix("Q{")
        && let Some((ns, local)) = rest.split_once('}')
    {
        return q.namespace().unwrap_or("") == ns && q.local_name() == local;
    }
    match name.split_once(':') {
        Some((prefix, local)) => q.prefix() == Some(prefix) && q.local_name() == local,
        None => q.prefix().is_none_or(str::is_empty) && q.local_name() == name,
    }
}

fn node_at(doc: &NodeHandle, path: &str) -> Option<NodeHandle> {
    let mut cur = doc.clone();
    let steps = steps(path)?;
    let last = steps.len().checked_sub(1)?;
    for (i, step) in steps.into_iter().enumerate() {
        if let Some(name) = step.strip_prefix('@') {
            if i != last {
                return None;
            }
            return cur.attributes().find(|a| named(a, name));
        }
        let (name, position) = match step.strip_suffix(']').and_then(|s| s.rsplit_once('[')) {
            Some((name, n)) => (name, n.parse::<usize>().ok()?),
            None => (step, 1),
        };
        let next = cur
            .children()
            .filter(|c| c.kind() == NodeKind::Element && named(c, name))
            .nth(position.checked_sub(1)?)?;
        cur = next;
    }
    Some(cur)
}

/// The path of a node as XSD writes it: `/a[1]/b[2]/@c`.
fn node_path(node: &NodeHandle) -> String {
    let show = |n: &NodeHandle| n.name().map(|q| q.to_string()).unwrap_or_default();
    let mut steps = Vec::new();
    let mut n = Some(node.clone());
    while let Some(cur) = n {
        match cur.kind() {
            NodeKind::Element => {
                let name = cur.name();
                let position = cur.parent().map_or(1, |p| {
                    p.children()
                        .take_while(|c| *c != cur)
                        .filter(|c| c.kind() == NodeKind::Element && c.name() == name)
                        .count()
                        + 1
                });
                steps.push(format!("{}[{position}]", show(&cur)));
            }
            NodeKind::Attribute => steps.push(format!("@{}", show(&cur))),
            _ => {}
        }
        n = cur.parent();
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use urdr_xml_parse::parse_tree;

    #[test]
    fn xml_model_names_the_language() {
        let kind = |data: &str| xml_model(data).map(|h| (h.kind, h.location));
        assert_eq!(
            kind(r#"href="a.xsd" type="application/xml""#),
            Some((Kind::Xsd, "a.xsd".to_owned()))
        );
        assert_eq!(
            kind(&format!(r#"href='s' schematypens="{XS}""#)),
            Some((Kind::Xsd, "s".to_owned()))
        );
        assert_eq!(
            kind(&format!(r#"href="tei.rng" schematypens="{RNG}""#)).map(|k| k.0),
            Some(Kind::RelaxNg)
        );
        assert_eq!(
            kind(&format!(r#"href="tei.rnc" schematypens="{RNG}""#)).map(|k| k.0),
            Some(Kind::Compact)
        );
        assert_eq!(
            kind(&format!(r#"href="tei.rng" schematypens="{SCH}""#)).map(|k| k.0),
            Some(Kind::Schematron)
        );
        assert_eq!(
            kind(r#"href="x" type="application/xml-dtd""#).map(|k| k.0),
            Some(Kind::Dtd)
        );
        assert_eq!(kind(r#"href="r.sch""#).map(|k| k.0), Some(Kind::Schematron));
        assert_eq!(
            kind(r#"href="x.nvdl" schematypens="http://purl.oclc.org/dsdl/nvdl/ns/structure/1.0""#)
                .map(|k| k.0),
            Some(Kind::Unknown)
        );
        assert_eq!(kind(r#"href="a.xsd" broken"#).map(|k| k.0), Some(Kind::Xsd));
        assert_eq!(
            xml_model(r#"href="r.sch" phase="quick""#)
                .unwrap()
                .phase
                .as_deref(),
            Some("quick")
        );
    }

    #[test]
    fn paths_take_the_form_xsd_gives_them() {
        let tree = parse_tree(
            br#"<TEI xmlns="urn:t" xmlns:p="urn:p"><text/><p:x a="1"/><text n="2"/></TEI>"#,
            ParseOptions::default(),
        )
        .unwrap();
        let doc = tree.root_handle();
        // RELAX NG: names as written, no position on the root.
        assert_eq!(
            canonical(&doc, "/TEI/text[2]/@n"),
            "/Q{urn:t}TEI[1]/Q{urn:t}text[2]/@n"
        );
        assert_eq!(canonical(&doc, "/TEI/p:x[1]"), "/Q{urn:t}TEI[1]/p:x[1]");
        // Schematron: expanded names everywhere.
        assert_eq!(
            canonical(&doc, "/Q{urn:t}TEI[1]/Q{urn:p}x[1]/@Q{}a"),
            "/Q{urn:t}TEI[1]/p:x[1]/@a"
        );
        // Nothing there: kept.
        assert_eq!(canonical(&doc, "/TEI/body[1]"), "/TEI/body[1]");
        assert_eq!(canonical(&doc, "/"), "/");
    }
}
