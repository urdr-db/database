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
use urdr_xml_validate::check::{
    self, Hint, Step, all_hints, has_schematron, language_of, named_schema,
};
pub use urdr_xml_validate::check::{IssueSeverity, SchemaLanguage};
use urdr_xml_validate::{dtd, rng, schematron, xsd};
use urdr_xq_exec::SchemaXPath;

use crate::available::join;
use crate::error::{EngineError, ErrorCode};
use crate::schemas::{DtdSources, Sources, UriSources, resolve};

/// One way the document breaks its schema: see [`check::Issue`].
pub type ValidationIssue = check::Issue;

/// The XSD locations a document names ([`check::xsd_hints`]).
pub(crate) fn hints(doc: &NodeHandle) -> Vec<String> {
    check::xsd_hints(doc)
}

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
        vec![named_schema(schema)]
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

    /// Checks every hint, in the order [`check::plan`] gives: the XSD
    /// hints together, as one schema, then the others one by one.
    fn all(&mut self, named: &[Hint]) -> Result<(), EngineError> {
        let base = self.base;
        let steps = check::plan(named, |l| resolve(l, base).unwrap_or_else(|u| u));
        for step in steps {
            let checked = match &step {
                Step::Xsd(locations) => {
                    let locations: Vec<&str> = locations.iter().map(String::as_str).collect();
                    self.xsd(&locations)
                }
                Step::Dtd(location) => self.dtd(location),
                Step::RelaxNg { location, embedded } => self.relax_ng(location, *embedded),
                Step::Compact(location) => self.compact(location),
                Step::Schematron { location, phase } => self.schematron(location, phase.as_deref()),
                Step::Detect(location) => self.detect(location),
                Step::Unknown(location) => {
                    self.notes.push(format!(
                        "the schema {location} is in a language the server does not read"
                    ));
                    Ok(())
                }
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
        let language = language_of(&root);
        // Read again by the language's own reader below, so it is listed
        // once.
        self.sources.used.borrow_mut().pop();
        match language {
            Some(SchemaLanguage::Xsd) => self.xsd(&[location]),
            Some(SchemaLanguage::RelaxNg) => self.relax_ng(location, true),
            Some(SchemaLanguage::Schematron) => self.schematron(location, None),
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
            self.issues.extend(check::xsd_issues(errors));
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
        match language_of(&root) {
            Some(SchemaLanguage::Xsd) => {
                self.sources.used.borrow_mut().pop();
                return self.xsd(&[location]);
            }
            Some(SchemaLanguage::Schematron) => {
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
            self.issues.extend(check::rng_issues(self.doc, errors));
        }
    }

    fn schematron(&mut self, location: &str, phase: Option<&str>) -> Result<(), EngineError> {
        let Some(root) = self.uris.root(location, self.base)? else {
            self.not_stored(location);
            return Ok(());
        };
        let rules = check::schematron_rules(&root, &SchemaXPath, &self.uris).map_err(|e| {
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
                self.issues
                    .extend(check::schematron_issues(self.doc, &report));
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
            self.issues.extend(check::dtd_issues(&node, errors));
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
