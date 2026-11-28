//! Urdr's validators for the browser (decision `offline-validation`).
//!
//! Urðr Studio checks a document offline, with no server, by running this
//! crate compiled to WebAssembly. It follows the same rules as the
//! server's `Validate` request ([`urdr_xml_validate::check`]): the same
//! hints, the same order, the same validators and the same report, so a
//! document passes or fails the same way in both.
//!
//! The browser finds schema documents asynchronously (in a project's files
//! or on the web) but the validators read them synchronously. So a check
//! is a conversation: the caller passes the document and every schema text
//! it has so far ([`Request::files`]); the report lists the addresses the
//! check needed but was not given ([`Report::needed`]); the caller fetches
//! those and checks again, until nothing new is needed.
//!
//! An everyday picture: a proofreader at home with no library. They read
//! the manuscript, write down which style guides it cites that they do not
//! have, someone brings those, and they read it again.
//!
//! Compiled schemas are kept between checks while their texts stay the
//! same, so a large grammar such as `tei_all.rng` is read once.
//!
//! The module also runs XSLT stylesheets offline, on the engine's own
//! processor ([`transform`], decision `offline-transform`); outlines a
//! document's schema for an editor's suggestions, as the server's
//! `DescribeSchema` does ([`outline`]); and checks queries and
//! stylesheets without running them ([`static_check`]).
//!
//! Layer: 6. See `ARCHITECTURE.md` for what this crate may depend on.
//! The crate is on the `unsafe` list only for the export markers
//! `wasm-bindgen` writes in [`bindings`]; it has no unsafe code of its own.
#![deny(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use serde_json::{Value, json};
use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::doctype::DocumentType;
use urdr_xml_parse::uri::resolve_reference;
use urdr_xml_parse::{EntityResolver, ParseOptions, parse_document, parse_tree};
use urdr_xml_validate::check::{
    self, Hint, Issue, IssueSeverity, SchemaLanguage, Step, all_hints, has_schematron, language_of,
    named_schema,
};
use urdr_xml_validate::xsd::SchemaResolver;
use urdr_xml_validate::{dtd, rng, schematron, xsd};
use urdr_xq_exec::SchemaXPath;

pub mod bindings;
pub mod outline;
pub mod static_check;
pub mod transform;

/// What to check.
#[derive(Debug, Clone, Default)]
pub struct Request {
    /// The document's text.
    pub document: String,
    /// The document's absolute URI, against which its hints resolve, such
    /// as `project:/letters/1.xml`.
    pub base: String,
    /// A schema to check against instead of the document's hints: a URI
    /// reference, relative to `base`. Empty to follow the hints.
    pub schema: String,
    /// Schema texts by absolute URI: every one the caller has found.
    pub files: HashMap<String, String>,
}

/// How a check ended, as the server's `Validate` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// No issue is an error.
    Valid,
    /// An issue is an error.
    Invalid,
    /// Nothing was checked; the note says why.
    NoSchema,
}

impl Status {
    /// `valid`, `invalid` or `no-schema`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Status::Valid => "valid",
            Status::Invalid => "invalid",
            Status::NoSchema => "no-schema",
        }
    }
}

/// The result of a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// How it ended.
    pub status: Status,
    /// The schema documents read, by absolute URI, in the order read.
    pub schemas: Vec<String>,
    /// Every problem found, per language in the order checked.
    pub issues: Vec<Issue>,
    /// Why nothing was checked, or what was left out.
    pub note: String,
    /// The languages checked, in order.
    pub languages: Vec<SchemaLanguage>,
    /// Absolute URIs the check needed and was not given. The caller
    /// fetches them and checks again; those it cannot find it leaves out,
    /// and the note then says they were not found.
    pub needed: Vec<String>,
}

/// Why a check could not be made: `code` is the server's error code for
/// the same failure (`DOC0001` for a document that is not well-formed,
/// `SCHM0001` for a schema that is not usable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The error code.
    pub code: &'static str,
    /// What went wrong, for people.
    pub message: String,
}

impl Failure {
    fn schema(message: String) -> Failure {
        Failure {
            code: "SCHM0001",
            message,
        }
    }
}

/// Checks a document against its schemas (see the crate's documentation).
///
/// # Errors
/// [`Failure`] when the document is not well-formed or a schema it names
/// is not usable.
pub fn validate(request: &Request) -> Result<Report, Failure> {
    let options = ParseOptions {
        base_uri: Some(&request.base),
        ..ParseOptions::default()
    };
    let (tree, doctype) =
        parse_document(request.document.as_bytes(), options).map_err(|e| Failure {
            code: "DOC0001",
            message: format!("{} (at byte {})", e.message(), e.offset()),
        })?;
    let doc = tree.root_handle();
    let named: Vec<Hint> = if request.schema.is_empty() {
        all_hints(&doc, doctype.as_ref())
    } else {
        vec![named_schema(&request.schema)]
    };
    if named.is_empty() {
        return Ok(no_schema(
            "the document names no schema: add an xml-model processing instruction, \
             xsi:schemaLocation, xsi:noNamespaceSchemaLocation or a DOCTYPE"
                .to_owned(),
            Vec::new(),
            Vec::new(),
        ));
    }
    let files = Files {
        texts: &request.files,
        used: RefCell::default(),
        needed: RefCell::default(),
    };
    let mut run = Run {
        files: &files,
        doc: &doc,
        base: &request.base,
        data: request.document.as_bytes(),
        doctype: doctype.as_ref(),
        issues: Vec::new(),
        notes: Vec::new(),
        languages: Vec::new(),
    };
    let base = request.base.as_str();
    for step in check::plan(&named, |l| absolute(l, base)) {
        run.step(&step)?;
    }
    let Run {
        issues,
        notes,
        languages,
        ..
    } = run;
    let schemas = files.used.into_inner();
    let needed = files.needed.into_inner();
    if languages.is_empty() {
        let note = if notes.is_empty() {
            "the document names no schema Urdr reads".to_owned()
        } else {
            notes.join("; ")
        };
        return Ok(no_schema(note, schemas, needed));
    }
    let invalid = issues.iter().any(|i| i.severity == IssueSeverity::Error);
    Ok(Report {
        status: if invalid {
            Status::Invalid
        } else {
            Status::Valid
        },
        schemas,
        issues,
        note: notes.join("; "),
        languages,
        needed,
    })
}

fn no_schema(note: String, schemas: Vec<String>, needed: Vec<String>) -> Report {
    Report {
        status: Status::NoSchema,
        schemas,
        issues: Vec::new(),
        note,
        languages: Vec::new(),
        needed,
    }
}

/// `location` resolved against `base`, or as written when it cannot be.
fn absolute(location: &str, base: &str) -> String {
    resolve_reference(location, base).unwrap_or_else(|| location.to_owned())
}

/// The schema texts the caller gave, and which were read or missed.
struct Files<'a> {
    texts: &'a HashMap<String, String>,
    used: RefCell<Vec<String>>,
    needed: RefCell<Vec<String>>,
}

impl Files<'_> {
    /// The text at the absolute URI `uri`, noting it as read, or as
    /// needed when the caller did not give it.
    fn text(&self, uri: &str) -> Option<&str> {
        let uri = uri.split('#').next().unwrap_or(uri);
        match self.texts.get(uri) {
            Some(t) => {
                let mut used = self.used.borrow_mut();
                if !used.iter().any(|u| u == uri) {
                    used.push(uri.to_owned());
                }
                Some(t)
            }
            None => {
                let mut needed = self.needed.borrow_mut();
                if !needed.iter().any(|u| u == uri) {
                    needed.push(uri.to_owned());
                }
                None
            }
        }
    }

    /// The document at the absolute URI `uri`, read with that base URI.
    fn document(&self, uri: &str) -> Result<Option<NodeHandle>, String> {
        let Some(text) = self.text(uri) else {
            return Ok(None);
        };
        let options = ParseOptions {
            base_uri: Some(uri),
            ..ParseOptions::default()
        };
        parse_tree(text.as_bytes(), options)
            .map(|t| Some(t.root_handle()))
            .map_err(|e| format!("{uri} is not well-formed: {}", e.message()))
    }

    /// What the texts read from `first` on say: their URIs and a hash of
    /// each, so a kept schema is used again only while they are unchanged.
    fn prints(&self, first: usize) -> Vec<(String, u64)> {
        self.used.borrow()[first..]
            .iter()
            .map(|u| {
                (
                    u.clone(),
                    hash(self.texts.get(u).map_or("", String::as_str)),
                )
            })
            .collect()
    }

    /// Whether `prints` still describe the texts given.
    fn unchanged(&self, prints: &[(String, u64)]) -> bool {
        prints
            .iter()
            .all(|(u, h)| self.texts.get(u).is_some_and(|t| hash(t) == *h))
    }
}

fn hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// Stylesheet modules (`xsl:include`, `xsl:import`), for an offline run
/// ([`transform`]), read as schemas are.
impl urdr_xslt::ModuleLoader for Files<'_> {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        self.text(uri)
            .map(|t| t.as_bytes().to_vec())
            .ok_or_else(|| format!("{uri} was not found"))
    }
}

impl rng::Resolver for Files<'_> {
    fn resolve(&self, uri: &str) -> Result<Option<NodeHandle>, String> {
        self.document(uri)
    }

    fn resolve_compact(&self, uri: &str) -> Result<Option<String>, String> {
        Ok(self.text(uri).map(str::to_owned))
    }
}

impl SchemaResolver for Files<'_> {
    fn resolve(
        &self,
        base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<NodeHandle>, String> {
        let (Some(base), Some(location)) = (base, location) else {
            return Ok(None);
        };
        self.document(&absolute(location, base))
    }
}

impl EntityResolver for Files<'_> {
    fn resolve(
        &self,
        _public_id: Option<&str>,
        system_id: &str,
        base: Option<&str>,
    ) -> std::io::Result<(Box<dyn std::io::Read>, String)> {
        let uri = base.map_or_else(|| system_id.to_owned(), |b| absolute(system_id, b));
        match self.text(&uri) {
            Some(text) => Ok((
                Box::new(std::io::Cursor::new(text.as_bytes().to_vec())),
                uri,
            )),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{uri} was not found"),
            )),
        }
    }
}

/// A compiled RELAX NG grammar and the Schematron rules it carries.
struct Grammar {
    rng: rng::Schema,
    rules: Option<Result<schematron::Schema, String>>,
}

/// A compiled schema kept between checks.
enum Kept {
    Xsd(Rc<xsd::Schema>),
    Grammar(Rc<Grammar>),
}

/// The URIs and text hashes a kept schema was read from.
type Prints = Vec<(String, u64)>;

/// How many compiled schemas are kept; past this, all are dropped.
const KEPT: usize = 16;

thread_local! {
    /// Compiled schemas by step, with the prints of the texts they were
    /// read from.
    static CACHE: RefCell<HashMap<String, (Prints, Kept)>> =
        RefCell::new(HashMap::new());
}

fn kept(key: &str, files: &Files<'_>) -> Option<Kept> {
    CACHE.with(|c| {
        let c = c.borrow();
        let (prints, kept) = c.get(key)?;
        if !files.unchanged(prints) {
            return None;
        }
        // Listed as read, as a fresh compile would list them.
        let mut used = files.used.borrow_mut();
        for (u, _) in prints {
            if !used.contains(u) {
                used.push(u.clone());
            }
        }
        Some(match kept {
            Kept::Xsd(s) => Kept::Xsd(Rc::clone(s)),
            Kept::Grammar(g) => Kept::Grammar(Rc::clone(g)),
        })
    })
}

fn keep(key: String, prints: Vec<(String, u64)>, value: Kept) {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= KEPT {
            c.clear();
        }
        c.insert(key, (prints, value));
    });
}

/// One check of a document against the schemas it names.
struct Run<'r> {
    files: &'r Files<'r>,
    doc: &'r NodeHandle,
    base: &'r str,
    data: &'r [u8],
    doctype: Option<&'r DocumentType>,
    issues: Vec<Issue>,
    notes: Vec<String>,
    languages: Vec<SchemaLanguage>,
}

impl Run<'_> {
    fn step(&mut self, step: &Step) -> Result<(), Failure> {
        match step {
            Step::Xsd(locations) => {
                let locations: Vec<&str> = locations.iter().map(String::as_str).collect();
                self.xsd(&locations)
            }
            Step::Dtd(location) => self.dtd(location),
            Step::RelaxNg { location, embedded } => self.relax_ng(location, *embedded, false),
            Step::Compact(location) => self.relax_ng(location, false, true),
            Step::Schematron { location, phase } => self.schematron(location, phase.as_deref()),
            Step::Detect(location) => self.detect(location),
            Step::Unknown(location) => {
                self.notes.push(format!(
                    "the schema {location} is in a language Urdr does not read"
                ));
                Ok(())
            }
        }
    }

    fn checked(&mut self, language: SchemaLanguage) {
        if !self.languages.contains(&language) {
            self.languages.push(language);
        }
    }

    fn absolute(&self, location: &str) -> String {
        absolute(location, self.base)
    }

    fn not_found(&mut self, uri: &str) {
        self.notes.push(format!("the schema {uri} was not found"));
    }

    fn unusable(location: &str, e: impl std::fmt::Display) -> Failure {
        Failure::schema(format!("the schema {location} is not usable: {e}"))
    }

    /// The schema document at `location`; `None` when it was not given,
    /// which the notes say.
    fn root(&mut self, location: &str) -> Result<Option<NodeHandle>, Failure> {
        let uri = self.absolute(location);
        match self.files.document(&uri) {
            Ok(Some(root)) => Ok(Some(root)),
            Ok(None) => {
                self.not_found(&uri);
                Ok(None)
            }
            Err(e) => Err(Self::unusable(location, e)),
        }
    }

    fn detect(&mut self, location: &str) -> Result<(), Failure> {
        let Some(root) = self.root(location)? else {
            return Ok(());
        };
        match language_of(&root) {
            Some(SchemaLanguage::Xsd) => self.xsd(&[location]),
            Some(SchemaLanguage::RelaxNg) => self.relax_ng(location, true, false),
            Some(SchemaLanguage::Schematron) => self.schematron(location, None),
            _ => Err(Failure::schema(format!(
                "{location} is not a schema Urdr reads: XML Schema, RELAX NG, \
                 Schematron or a DTD (.dtd)"
            ))),
        }
    }

    fn key(&self, language: &str, locations: &[&str]) -> String {
        let mut key = language.to_owned();
        for l in locations {
            key.push('\n');
            key.push_str(&self.absolute(l));
        }
        key
    }

    fn xsd(&mut self, locations: &[&str]) -> Result<(), Failure> {
        let key = self.key("xsd", locations);
        let compiled = if let Some(Kept::Xsd(s)) = kept(&key, self.files) {
            s
        } else {
            let needed_before = self.files.needed.borrow().len();
            let first = self.files.used.borrow().len();
            let mut roots = Vec::new();
            for location in locations {
                // Without every document the schema is not whole, so
                // nothing is checked in XSD.
                let Some(root) = self.root(location)? else {
                    return Ok(());
                };
                roots.push(root);
            }
            let compiled = xsd::load_with(&roots, self.files);
            if self.files.needed.borrow().len() > needed_before {
                // An include or import was missing: check again once it is
                // given, rather than keep a schema read without it.
                return self.missing_part(locations.join(", "));
            }
            let compiled = compiled.map_err(|e| Self::unusable(&locations.join(", "), e))?;
            let compiled = Rc::new(compiled);
            keep(
                key,
                self.files.prints(first),
                Kept::Xsd(Rc::clone(&compiled)),
            );
            compiled
        };
        self.checked(SchemaLanguage::Xsd);
        if let Err(errors) = xsd::validate(&compiled, self.doc) {
            self.issues.extend(check::xsd_issues(errors));
        }
        Ok(())
    }

    fn missing_part(&mut self, location: String) -> Result<(), Failure> {
        self.notes.push(format!(
            "the schema {location} needs documents that were not found"
        ));
        Ok(())
    }

    fn relax_ng(&mut self, location: &str, embedded: bool, compact: bool) -> Result<(), Failure> {
        let language = match (compact, embedded) {
            (true, _) => "rnc",
            (false, true) => "rng+sch",
            (false, false) => "rng",
        };
        let key = self.key(language, &[location]);
        if let Some(Kept::Grammar(g)) = kept(&key, self.files) {
            self.use_grammar(location, &g);
            return Ok(());
        }
        let needed_before = self.files.needed.borrow().len();
        let first = self.files.used.borrow().len();
        let grammar = if compact {
            let uri = self.absolute(location);
            let Some(text) = self.files.text(&uri) else {
                self.not_found(&uri);
                return Ok(());
            };
            let schema = rng::load_compact(text, Some(&uri), self.files)
                .map_err(|e| Self::unusable(location, e))?;
            Grammar {
                rng: schema,
                rules: None,
            }
        } else {
            let Some(root) = self.root(location)? else {
                return Ok(());
            };
            match language_of(&root) {
                Some(SchemaLanguage::Xsd) => return self.xsd(&[location]),
                Some(SchemaLanguage::Schematron) => return self.schematron(location, None),
                _ => {}
            }
            let schema = rng::load_with(&root, self.files);
            if self.files.needed.borrow().len() > needed_before {
                return self.missing_part(location.to_owned());
            }
            let schema = schema.map_err(|e| Self::unusable(location, e))?;
            // Rules the grammar carries are a bonus: when they cannot run,
            // the grammar's own check still stands.
            let rules = (embedded && has_schematron(&root)).then(|| {
                schematron::load_embedded(&root, &SchemaXPath, self.files)
                    .map_err(|e| e.to_string())
            });
            Grammar { rng: schema, rules }
        };
        if self.files.needed.borrow().len() > needed_before {
            return self.missing_part(location.to_owned());
        }
        let grammar = Rc::new(grammar);
        keep(
            key,
            self.files.prints(first),
            Kept::Grammar(Rc::clone(&grammar)),
        );
        self.use_grammar(location, &grammar);
        Ok(())
    }

    fn use_grammar(&mut self, location: &str, grammar: &Grammar) {
        self.checked(SchemaLanguage::RelaxNg);
        if let Err(errors) = rng::validate(&grammar.rng, self.doc) {
            self.issues.extend(check::rng_issues(self.doc, errors));
        }
        match &grammar.rules {
            Some(Ok(rules)) => self.run_schematron(location, rules, None),
            Some(Err(e)) => self.notes.push(format!(
                "the Schematron rules in {location} were not checked: {e}"
            )),
            None => {}
        }
    }

    fn schematron(&mut self, location: &str, phase: Option<&str>) -> Result<(), Failure> {
        let Some(root) = self.root(location)? else {
            return Ok(());
        };
        let rules = check::schematron_rules(&root, &SchemaXPath, self.files)
            .map_err(|e| Self::unusable(location, e))?;
        self.run_schematron(location, &rules, phase);
        Ok(())
    }

    fn run_schematron(&mut self, location: &str, rules: &schematron::Schema, phase: Option<&str>) {
        let options = schematron::Options {
            phase: phase.map(str::to_owned),
        };
        match schematron::validate_with(rules, self.doc, &options, self.files) {
            Ok(report) => {
                self.checked(SchemaLanguage::Schematron);
                self.issues
                    .extend(check::schematron_issues(self.doc, &report));
            }
            // A rule that fails while it runs stops the check; the others
            // still stand.
            Err(e) => self
                .notes
                .push(format!("the Schematron rules in {location} stopped: {e}")),
        }
    }

    /// Checks the DTD the DOCTYPE names (`location` its system identifier,
    /// or empty for an internal subset alone) or one the request names.
    fn dtd(&mut self, location: &str) -> Result<(), Failure> {
        let own = self
            .doctype
            .and_then(|d| d.system_id.as_deref())
            .is_some_and(|s| s.trim() == location);
        let needed_before = self.files.needed.borrow().len();
        let options = ParseOptions {
            base_uri: Some(self.base),
            resolver: Some(self.files),
            ..ParseOptions::default()
        };
        let parsed = if location.is_empty() {
            match self.doctype {
                Some(d) => Ok((None, d.clone())),
                None => return Ok(()),
            }
        } else if own {
            // Read again with the external subset, so its defaults and
            // entities apply as a validating parser applies them.
            match parse_document(self.data, options) {
                Ok((tree, Some(d))) => Ok((Some(tree), d)),
                Ok((_, None)) => return Ok(()),
                Err(e) => Err(e.to_string()),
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
                    d.namespaces = true;
                    Ok((None, d))
                }
                Ok((_, None)) => return Ok(()),
                Err(e) => Err(e.to_string()),
            }
        };
        let (tree, doctype) = match parsed {
            Ok(p) => p,
            Err(message) => {
                let needed = self.files.needed.borrow();
                if let Some(missing) = needed.get(needed_before) {
                    let note = format!("the DTD {missing} was not found");
                    drop(needed);
                    self.notes.push(note);
                    return Ok(());
                }
                return Err(Failure::schema(format!(
                    "the DTD {location} is not usable: {message}"
                )));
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
}

/// A request from JSON: `{"document", "base", "schema"?, "files"?: {uri:
/// text}}`.
///
/// # Errors
/// A message when the JSON is not such an object.
pub fn request_from_json(text: &str) -> Result<Request, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let field = |name: &str| v.get(name).and_then(Value::as_str).unwrap_or_default();
    let mut files = HashMap::new();
    if let Some(map) = v.get("files").and_then(Value::as_object) {
        for (uri, text) in map {
            if let Some(t) = text.as_str() {
                files.insert(uri.clone(), t.to_owned());
            }
        }
    }
    if v.get("document").and_then(Value::as_str).is_none() {
        return Err("the request has no document".to_owned());
    }
    Ok(Request {
        document: field("document").to_owned(),
        base: field("base").to_owned(),
        schema: field("schema").to_owned(),
        files,
    })
}

/// A report or failure as JSON, in the shape of the TypeScript client's
/// `ValidationReport` plus `needed`, or `{"error": {"code", "message"}}`.
#[must_use]
pub fn result_to_json(result: &Result<Report, Failure>) -> String {
    let value = match result {
        Ok(r) => json!({
            "status": r.status.name(),
            "schemas": r.schemas,
            "issues": r.issues.iter().map(|i| json!({
                "constraint": i.constraint,
                "path": i.path,
                "message": i.message,
                "language": i.language.name(),
                "severity": match i.severity {
                    IssueSeverity::Error => "error",
                    IssueSeverity::Warning => "warning",
                    IssueSeverity::Info => "info",
                },
            })).collect::<Vec<_>>(),
            "note": r.note,
            "languages": r.languages.iter().map(|l| l.name()).collect::<Vec<_>>(),
            "needed": r.needed,
        }),
        Err(f) => json!({ "error": { "code": f.code, "message": f.message } }),
    };
    value.to_string()
}
