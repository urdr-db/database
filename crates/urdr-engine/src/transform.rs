//! Running an XSLT stylesheet over a stored document (work package X-03,
//! decision `transform-request`).
//!
//! The stylesheet is a stored document, or a text sent with the request
//! as if it were stored at a path. Its base URI is `urdr:/database/path`,
//! so `xsl:import`, `xsl:include` and relative `fn:doc` URIs resolve
//! against its place in the database, as schema locations do (decision
//! `schema-sources`). Imported modules are read with the caller's
//! permissions, and a stored stylesheet, module or package runs only if
//! everyone who may change it holds every privilege of the caller, as for
//! XQuery library modules (decision `module-imports`, package MOD-04).
//!
//! As for queries, the evaluator never waits for storage: the documents
//! the stylesheet names with `fn:doc`, `fn:collection` and
//! `fn:uri-collection` (literal arguments) are read before it runs, in one
//! snapshot per database.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use urdr_xdm::{Item, NodeHandle, Sequence, TreeSource};
use urdr_xml_parse::ParseOptions;
use urdr_xml_serialize::{Method, Params};
use urdr_xq_exec::{AvailableDocuments, DynamicError, Interrupt, Span, Transformer};
use urdr_xslt::{
    CompileOptions, Entry, Messages, ModuleLoader, Note, SpaceRules, TransformOptions, XsltError,
};

use crate::available::STORED_SCHEME;
use crate::error::{EngineError, ErrorCode, URDR_ERRORS, W3C_ERRORS};
use crate::query::{CancelToken, DocumentRef, QueryLimits, Value};
use crate::query_modules::{Code, trusted};
use crate::resources::Resources;
use crate::slots::Slots;

/// A stylesheet to run, and what to run it on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransformRequest {
    /// The stylesheet: the stored document at this path, or
    /// [`stylesheet_text`](Self::stylesheet_text) as if stored there.
    /// A sent text may leave the database empty: its base URI is then
    /// `urdr:/`, so `/database/path` still names stored documents.
    pub stylesheet: DocumentRef,
    /// The stylesheet's text, when it is sent rather than stored. Its
    /// imports and includes still resolve against
    /// [`stylesheet`](Self::stylesheet).
    pub stylesheet_text: Option<Vec<u8>>,
    /// The source document, which becomes the global context item and the
    /// initial match selection; `None` runs without one, which needs an
    /// initial template.
    pub source: Option<DocumentRef>,
    /// The source document's text, when it is sent rather than stored,
    /// read as if stored at [`source`](Self::source) when that is given.
    pub source_text: Option<Vec<u8>>,
    /// Values of stylesheet parameters (`xsl:param` at the top level):
    /// namespace URI (empty for none), local name and value.
    pub parameters: Vec<(String, String, Vec<Value>)>,
    /// The named template to call instead of applying templates, as
    /// `local` or `Q{uri}local`. Without it, and without
    /// [`initial_mode`](Self::initial_mode), `xsl:initial-template` is
    /// called if the stylesheet has one.
    pub initial_template: Option<String>,
    /// The mode to apply templates in, as `local` or `Q{uri}local`;
    /// `None` is the default mode.
    pub initial_mode: Option<String>,
    /// Time limit in milliseconds; 0 for none. A transformation that runs
    /// longer fails with `urdr:TIME0001`. The engine's
    /// [`crate::QueryLimits::time`] still applies: a request can only
    /// shorten it.
    pub timeout_ms: u32,
    /// Check `xsl:assert` instructions. Off by default, as the
    /// specification asks: a failed assertion then stops the run with
    /// its error code (`err:XTMM9001` unless it names another).
    pub assertions: bool,
}

/// What a transformation produced (decision `transform-request`): its
/// principal result and the secondary results of `xsl:result-document`,
/// each serialized as its output definition says. Nothing is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransformOutput {
    /// The principal result.
    pub principal: OutputDocument,
    /// The secondary results, in the order the stylesheet made them.
    pub result_documents: Vec<OutputDocument>,
}

/// One serialized result of a transformation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputDocument {
    /// The `href` of its `xsl:result-document`, as written; empty for the
    /// principal result.
    pub href: String,
    /// The serialized result.
    pub data: Vec<u8>,
    /// The output method used: `xml`, `html`, `xhtml`, `text`, `json` or
    /// `adaptive`.
    pub method: &'static str,
    /// The media type of the result, from `media-type` or the method's
    /// usual one.
    pub media_type: String,
    /// The character encoding of [`data`](Self::data), from `encoding`:
    /// `UTF-8` unless the output definition names another.
    pub encoding: String,
}

/// Runs `request` for `user`: see [`crate::Session::transform`]. The
/// texts of its `xsl:message` instructions, and of failed `xsl:assert`
/// instructions, are added to `messages` in the order they were made,
/// also when the transformation then fails.
pub(crate) fn transform(
    resources: &Resources,
    user: &str,
    request: &TransformRequest,
    limits: QueryLimits,
    slots: &Slots,
    cancel: &CancelToken,
    messages: &mut Vec<String>,
) -> Result<TransformOutput, EngineError> {
    let started = Instant::now();
    let deadline = limits.deadline(started, request.timeout_ms);
    // Held while the stylesheet runs (see `crate::slots`).
    let _slot = slots.take(deadline, cancel)?;
    let base = stylesheet_base(request);
    let loader = StoredLoader { resources, user };
    let packages = DatabasePackages::for_base(resources, user, &base);
    let text = match &request.stylesheet_text {
        Some(t) => t.clone(),
        None => {
            let text = read_stored(resources, user, &request.stylesheet)?;
            trusted_stylesheet(resources, user, &request.stylesheet)
                .map_err(|why| EngineError::new(ErrorCode::PERM0001, why))?;
            text
        }
    };
    // Compiled once and kept: each run still reads the stylesheet and its
    // modules with the user's permissions, and the kept form is used only
    // when every text is unchanged (decision `stylesheet-cache`).
    let compiled = resources
        .stylesheets
        .compile(
            &text,
            &base,
            &CompileOptions {
                loader: Some(&loader),
                packages: packages
                    .as_ref()
                    .map(|p| p as &dyn urdr_xslt::PackageLoader),
                ..CompileOptions::default()
            },
        )
        .map_err(xslt_error)?;
    let stylesheet = &*compiled.stylesheet;
    let entry = entry(request)?;
    let prepared = compiled.prepare(entry.as_ref()).map_err(xslt_error)?;
    // A source the initial mode can stream is read as the transformation
    // goes, never built into a tree (X-05, decision
    // `xslt-streaming-executor`).
    let has_source = request.source.is_some() || request.source_text.is_some();
    let streamer = match &entry {
        None if has_source => urdr_xslt::stream::Streamer::new(stylesheet, None),
        Some(Entry::Mode(m)) if has_source => {
            urdr_xslt::stream::Streamer::new(stylesheet, m.as_ref())
        }
        _ => Ok(None),
    }
    .map_err(xslt_error)?;

    // Read what the stylesheet names, and the stored source document. The
    // plan `prepare` would rewrite for index scans is not used: the
    // documents are read whole, as the stylesheet's own plan needs them.
    let stored_source = request
        .source
        .as_ref()
        .filter(|_| request.source_text.is_none() && streamer.is_none());
    let (_, available) = resources.prepare(
        user,
        stored_source,
        prepared.plan.clone(),
        HashMap::new(),
        limits.memory,
        false,
        Some(&base),
        None,
    )?;
    let params: HashMap<_, _> = crate::vars::convert(&request.parameters)?
        .into_iter()
        .map(|(name, value)| ((name.namespace.to_string(), name.local.to_string()), value))
        .collect();
    if let Some(streamer) = &streamer {
        let sink = Arc::new(Messages::default());
        let interrupt = Interrupt::with_memory_limit(deadline, Some(cancel.flag()), limits.memory);
        available.count_memory_in(&interrupt);
        let options = TransformOptions {
            params,
            documents: Some(Arc::new(available) as Arc<dyn AvailableDocuments>),
            interrupt,
            messages: Some(Arc::clone(&sink)),
            assertions: request.assertions,
            ..TransformOptions::default()
        };
        let mut out = Limited {
            data: Vec::new(),
            max: limits.result_size,
            exceeded: false,
        };
        let streamed = stream_source(
            resources, user, request, streamer, stylesheet, &options, &mut out, cancel,
        );
        let returned = take_messages(&sink, limits, messages);
        if out.exceeded {
            return Err(too_large(limits));
        }
        streamed?;
        if limits
            .result_size
            .is_some_and(|max| returned.saturating_add(out.data.len() as u64) > max)
        {
            return Err(too_large(limits));
        }
        let params = urdr_xslt::output::output_settings(stylesheet, None)
            .and_then(|o| o.params(&Sequence::default()))
            .map_err(xslt_error)?;
        return Ok(TransformOutput {
            principal: output(String::new(), out.data, &params),
            result_documents: Vec::new(),
        });
    }
    let space = SpaceRules::of(stylesheet);
    let context_item = match (&request.source, &request.source_text) {
        (source, Some(text)) => Some(parse_source(
            text,
            source.as_ref().map(stored_uri).as_deref(),
            &space,
        )?),
        (Some(doc), None) => {
            let stored = available
                .databases
                .get(&doc.database)
                .and_then(|got| got.docs.get(&doc.path))
                .ok_or_else(|| {
                    EngineError::new(
                        ErrorCode::RES0001,
                        format!("no document {:?} in database {}", doc.path, doc.database),
                    )
                })?;
            if space.is_empty() {
                let source: Arc<dyn TreeSource> = Arc::clone(stored) as Arc<dyn TreeSource>;
                Some(Item::Node(NodeHandle::new(source, stored.root())))
            } else {
                // `xsl:strip-space` applies as the source is built, so the
                // stored document is read again with the stylesheet's rules.
                let text = urdr_xml_serialize::write_events(&stored.events());
                Some(parse_source(
                    text.as_bytes(),
                    Some(&stored_uri(doc)),
                    &space,
                )?)
            }
        }
        (None, None) => None,
    };
    if cancel.is_cancelled() {
        return Err(EngineError::new(
            ErrorCode::CANC0001,
            "request cancelled by the client",
        ));
    }
    let sink = Arc::new(Messages::default());
    let interrupt = Interrupt::with_memory_limit(deadline, Some(cancel.flag()), limits.memory);
    available.count_memory_in(&interrupt);
    let result = urdr_xslt::run(
        stylesheet,
        &prepared,
        TransformOptions {
            context_item,
            params,
            documents: Some(Arc::new(available) as Arc<dyn AvailableDocuments>),
            interrupt,
            messages: Some(Arc::clone(&sink)),
            assertions: request.assertions,
            ..TransformOptions::default()
        },
    );
    let mut returned = take_messages(&sink, limits, messages);
    let result = result.map_err(xslt_error)?;
    let mut write = |href: String,
                     value: &Sequence,
                     params: Result<Params, XsltError>|
     -> Result<OutputDocument, EngineError> {
        let params = params.map_err(xslt_error)?;
        let data = urdr_xml_serialize::serialize_to_bytes(value, &params).map_err(|e| {
            let mut e = EngineError::query(W3C_ERRORS, e.code(), e.message(), (0, 0));
            e.span = None;
            e
        })?;
        returned = returned.saturating_add(data.len() as u64);
        if let Some(max) = limits.result_size
            && returned > max
        {
            return Err(EngineError::new(
                ErrorCode::LIMT0002,
                format!("the transformation's results exceed the limit of {max} bytes"),
            ));
        }
        Ok(output(href, data, &params))
    };
    let principal = write(String::new(), &result.principal, result.output)?;
    let result_documents = result
        .result_documents
        .into_iter()
        .map(|d| write(d.href, &d.value, d.output))
        .collect::<Result<_, _>>()?;
    Ok(TransformOutput {
        principal,
        result_documents,
    })
}

/// Adds the texts of the messages in `sink` to `messages`, and gives
/// their size. A warning of the stylesheet's modes is a message too, its
/// text starting with `warning: `. Messages count toward the result size
/// limit; those past it are left out.
fn take_messages(sink: &Messages, limits: QueryLimits, messages: &mut Vec<String>) -> u64 {
    let mut returned: u64 = 0;
    for note in sink.take_all() {
        let text = match note {
            Note::Message(m) => message_text(&m),
            Note::Warning(w) => format!("{WARNING_PREFIX}{w}"),
        };
        let size = returned.saturating_add(text.len() as u64);
        if limits.result_size.is_some_and(|max| size > max) {
            break;
        }
        returned = size;
        messages.push(text);
    }
    returned
}

/// The start of a message that is a warning of the stylesheet's modes
/// (`warning-on-no-match`, `warning-on-multiple-match`).
const WARNING_PREFIX: &str = "warning: ";

fn too_large(limits: QueryLimits) -> EngineError {
    EngineError::new(
        ErrorCode::LIMT0002,
        format!(
            "the transformation's results exceed the limit of {} bytes",
            limits.result_size.unwrap_or_default()
        ),
    )
}

/// The principal output of a streamed transformation, which stops
/// taking bytes past the result size limit.
struct Limited {
    data: Vec<u8>,
    max: Option<u64>,
    exceeded: bool,
}

impl std::io::Write for Limited {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self
            .max
            .is_some_and(|max| (self.data.len() + buf.len()) as u64 > max)
        {
            self.exceeded = true;
            return Err(std::io::Error::other("the result size limit is reached"));
        }
        self.data.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Streams the request's source through `streamer` into `out`: a sent
/// text as it is parsed, a stored document a few chunks at a time.
#[allow(clippy::too_many_arguments)]
fn stream_source(
    resources: &Resources,
    user: &str,
    request: &TransformRequest,
    streamer: &urdr_xslt::stream::Streamer,
    stylesheet: &urdr_xslt::Stylesheet,
    options: &TransformOptions,
    out: &mut Limited,
    cancel: &CancelToken,
) -> Result<(), EngineError> {
    let cancelled = || EngineError::new(ErrorCode::CANC0001, "request cancelled by the client");
    match (&request.source, &request.source_text) {
        (source, Some(text)) => {
            let uri = source.as_ref().map(stored_uri);
            let parse = ParseOptions {
                base_uri: uri.as_deref(),
                ..ParseOptions::default()
            };
            streamer
                .run(stylesheet, &mut text.as_slice(), parse, out, options)
                .map_err(|e| match e.code() {
                    // As for a source built into a tree.
                    "FODC0002" => EngineError::new(
                        ErrorCode::DOC0001,
                        format!("the source document is not well-formed: {}", e.message()),
                    ),
                    _ => xslt_error(e),
                })?;
        }
        (Some(doc), None) => {
            let mut reader = crate::stored_stream::StoredReader::open(
                resources,
                user,
                &doc.database,
                &doc.path,
            )?;
            let uri = stored_uri(doc);
            let mut run = streamer.start(stylesheet, Some(&uri), out, options);
            let mut events = Vec::new();
            loop {
                if cancel.is_cancelled() {
                    return Err(cancelled());
                }
                let more = reader.next(&mut events)?;
                for e in events.drain(..) {
                    run.event(e).map_err(xslt_error)?;
                }
                if !more {
                    break;
                }
            }
            run.finish().map_err(xslt_error)?;
        }
        (None, None) => {}
    }
    Ok(())
}

/// The text of one message: its document serialized as XML without a
/// declaration, or with the adaptive method if it cannot be (a message
/// of attribute nodes, for example).
fn message_text(message: &Sequence) -> String {
    let xml = Params {
        omit_xml_declaration: true,
        ..Params::default()
    };
    let adaptive = Params {
        method: Method::Adaptive,
        ..xml.clone()
    };
    urdr_xml_serialize::serialize_to_bytes(message, &xml)
        .or_else(|_| urdr_xml_serialize::serialize_to_bytes(message, &adaptive))
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

/// A result with its method and media type.
pub(crate) fn output(href: String, data: Vec<u8>, params: &Params) -> OutputDocument {
    let (method, usual) = match params.method {
        Method::Xml => ("xml", "application/xml"),
        Method::Html => ("html", "text/html"),
        Method::Xhtml => ("xhtml", "application/xhtml+xml"),
        Method::Text => ("text", "text/plain"),
        Method::Json => ("json", "application/json"),
        Method::Adaptive => ("adaptive", "text/plain"),
    };
    OutputDocument {
        href,
        data,
        method,
        media_type: params
            .media_type
            .clone()
            .unwrap_or_else(|| usual.to_owned()),
        encoding: params.encoding.clone(),
    }
}

/// Where the transformation starts.
fn entry(request: &TransformRequest) -> Result<Option<Entry>, EngineError> {
    match (&request.initial_template, &request.initial_mode) {
        (Some(_), Some(_)) => Err(EngineError::new(
            ErrorCode::RES0003,
            "give an initial template or an initial mode, not both",
        )),
        (Some(t), None) => Ok(Some(Entry::Template(eqname(t)?))),
        (None, Some(m)) => Ok(Some(Entry::Mode(Some(eqname(m)?)))),
        (None, None) => Ok(None),
    }
}

/// Reads `local` or `Q{uri}local`.
fn eqname(text: &str) -> Result<(String, String), EngineError> {
    let bad = || {
        EngineError::new(
            ErrorCode::RES0003,
            format!("{text:?} is not a name such as 'main' or 'Q{{urn:example}}main'"),
        )
    };
    let (uri, local) = match text.strip_prefix("Q{") {
        Some(rest) => rest.split_once('}').ok_or_else(bad)?,
        None => ("", text),
    };
    let ok = !local.is_empty()
        && !local.contains(':')
        && local
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !local.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.');
    if ok {
        Ok((uri.to_owned(), local.to_owned()))
    } else {
        Err(bad())
    }
}

/// `urdr:/database/path`, the absolute URI of a stored document.
fn stored_uri(doc: &DocumentRef) -> String {
    format!(
        "{STORED_SCHEME}/{}/{}",
        doc.database,
        doc.path.trim_start_matches('/')
    )
}

/// The stylesheet's base URI: `urdr:/database/path`, or `urdr:/` for a
/// sent text that names no database, against which `/database/path`
/// still names a stored document (as for `fn:transform`).
fn stylesheet_base(request: &TransformRequest) -> String {
    if request.stylesheet_text.is_some() && request.stylesheet.database.is_empty() {
        ROOT_URI.to_owned()
    } else {
        stored_uri(&request.stylesheet)
    }
}

/// `Ok` if the stored stylesheet `doc` may run for `user`: everyone who
/// may change it holds every privilege of `user` (decision
/// `module-imports`, package MOD-04). Otherwise why not.
fn trusted_stylesheet(resources: &Resources, user: &str, doc: &DocumentRef) -> Result<(), String> {
    let path = format!("/{}/{}", doc.database, doc.path.trim_start_matches('/'));
    trusted(resources, user, &path, Code::Stylesheet)
}

/// A stored XML document's text, as the user may read it.
fn read_stored(
    resources: &Resources,
    user: &str,
    doc: &DocumentRef,
) -> Result<Vec<u8>, EngineError> {
    let stored = resources.document(user, &doc.database, &doc.path)?;
    Ok(urdr_xml_serialize::write_events(&stored.events()).into_bytes())
}

/// Builds the source tree, leaving out the whitespace the stylesheet
/// strips.
fn parse_source(text: &[u8], base: Option<&str>, space: &SpaceRules) -> Result<Item, EngineError> {
    let tree = urdr_xslt::parse_source(
        text,
        ParseOptions {
            base_uri: base,
            ..ParseOptions::default()
        },
        space,
    )
    .map_err(|e| {
        EngineError::new(
            ErrorCode::DOC0001,
            format!(
                "the source document is not well-formed: {} (at byte {})",
                e.message(),
                e.offset()
            ),
        )
    })?;
    Ok(Item::Node(tree.root_handle()))
}

/// Reads imported and included stylesheet modules from the databases.
struct StoredLoader<'a> {
    resources: &'a Resources,
    user: &'a str,
}

impl ModuleLoader for StoredLoader<'_> {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        let not_stored = || {
            format!(
                "{uri} is not a stored document; stylesheet modules are read from the \
                 server's databases, named like /database/path"
            )
        };
        let path = uri.strip_prefix(STORED_SCHEME).ok_or_else(not_stored)?;
        let (database, path) = path
            .trim_start_matches('/')
            .split_once('/')
            .filter(|(d, p)| !d.is_empty() && !p.is_empty())
            .ok_or_else(not_stored)?;
        let doc = DocumentRef {
            database: database.to_owned(),
            path: path.to_owned(),
        };
        let text = read_stored(self.resources, self.user, &doc).map_err(|e| e.to_string())?;
        trusted_stylesheet(self.resources, self.user, &doc)?;
        Ok(text)
    }
}

/// The collection, in each database, where `xsl:use-package` finds
/// packages (decision `stylesheet-packages`).
pub const PACKAGES_COLLECTION: &str = "packages";

/// Finds the packages `xsl:use-package` names among the documents in
/// `packages/` of the stylesheet's database, and its sub-collections,
/// that the user may read (decision `stylesheet-packages`). A document
/// counts when its element is `xsl:package` with a `name`; its version is
/// its `package-version`, `1` without one. The folder is looked through
/// once, the first time a stylesheet asks.
struct DatabasePackages<'a> {
    resources: &'a Resources,
    user: &'a str,
    database: String,
    /// Package name to versions and paths, once looked up.
    found: std::sync::OnceLock<HashMap<String, Vec<(String, String)>>>,
}

impl<'a> DatabasePackages<'a> {
    /// The package loader for a stylesheet whose base URI is `base`:
    /// `None` when it is not stored in a database.
    fn for_base(resources: &'a Resources, user: &'a str, base: &str) -> Option<Self> {
        let rest = base.strip_prefix(STORED_SCHEME)?.trim_start_matches('/');
        let (database, _) = rest.split_once('/')?;
        (!database.is_empty()).then(|| Self {
            resources,
            user,
            database: database.to_owned(),
            found: std::sync::OnceLock::new(),
        })
    }

    fn found(&self) -> &HashMap<String, Vec<(String, String)>> {
        self.found.get_or_init(|| {
            let mut found: HashMap<String, Vec<(String, String)>> = HashMap::new();
            // Collections the user cannot read are left out by the
            // listing; a database without the folder has no packages.
            let collections = self
                .resources
                .collections(self.user, &self.database)
                .unwrap_or_default();
            let prefix = format!("{PACKAGES_COLLECTION}/");
            for c in collections
                .iter()
                .filter(|c| *c == PACKAGES_COLLECTION || c.starts_with(&prefix))
            {
                let Ok(contents) = self.resources.contents(self.user, &self.database, c) else {
                    continue;
                };
                for d in contents
                    .into_iter()
                    .filter(|d| d.kind == crate::ResourceKind::Xml)
                {
                    let path = format!("{c}/{}", d.name);
                    if let Some((name, version)) = self.package_of(&path) {
                        found.entry(name).or_default().push((version, path));
                    }
                }
            }
            found
        })
    }

    /// The name and version of the package stored at `path`, if it is one.
    fn package_of(&self, path: &str) -> Option<(String, String)> {
        let stored = self
            .resources
            .document(self.user, &self.database, path)
            .ok()?;
        let events = stored.events();
        let root = events.iter().find_map(|e| match e {
            urdr_xml_parse::Event::StartElement(s) => Some(s),
            _ => None,
        })?;
        if root.name.local != "package"
            || root.name.uri.as_deref() != Some(urdr_xslt::names::XSLT_NS)
        {
            return None;
        }
        let attr = |n: &str| {
            root.attributes
                .iter()
                .find(|a| a.name.uri.is_none() && a.name.local == n)
                .map(|a| a.value.trim().to_owned())
        };
        let name = attr("name").filter(|n| !n.is_empty())?;
        Some((name, attr("package-version").unwrap_or_else(|| "1".into())))
    }
}

impl urdr_xslt::PackageLoader for DatabasePackages<'_> {
    fn versions(&self, name: &str) -> Vec<String> {
        self.found()
            .get(name)
            .map(|all| all.iter().map(|(v, _)| v.clone()).collect())
            .unwrap_or_default()
    }

    fn load(&self, name: &str, version: &str) -> Result<(String, Vec<u8>), String> {
        let (_, path) = self
            .found()
            .get(name)
            .and_then(|all| all.iter().find(|(v, _)| v == version))
            .ok_or_else(|| format!("no package {name} {version} in {PACKAGES_COLLECTION}/"))?;
        let doc = DocumentRef {
            database: self.database.clone(),
            path: path.clone(),
        };
        let text = read_stored(self.resources, self.user, &doc).map_err(|e| e.to_string())?;
        trusted_stylesheet(self.resources, self.user, &doc)?;
        Ok((stored_uri(&doc), text))
    }
}

/// Runs `fn:transform` inside a query for its user (decision
/// `fn-transform`): the stylesheet, its modules and the documents it
/// names are read when the call runs, with the user's permissions, and
/// the transformation shares the query's limits.
#[derive(Debug)]
pub(crate) struct QueryTransformer {
    pub(crate) resources: Arc<Resources>,
    pub(crate) user: String,
    pub(crate) memory: Option<usize>,
}

impl ModuleLoader for QueryTransformer {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        StoredLoader {
            resources: &self.resources,
            user: &self.user,
        }
        .load(uri)
    }
}

impl urdr_xslt::TransformHost for QueryTransformer {
    fn stylesheets(&self) -> Option<&urdr_xslt::StylesheetCache> {
        Some(&self.resources.stylesheets)
    }

    fn packages(&self, base: &str) -> Option<Box<dyn urdr_xslt::PackageLoader + '_>> {
        DatabasePackages::for_base(&self.resources, &self.user, base)
            .map(|p| Box::new(p) as Box<dyn urdr_xslt::PackageLoader + '_>)
    }

    fn documents(
        &self,
        prepared: &urdr_xslt::Prepared,
        base: &str,
    ) -> Result<Option<Arc<dyn AvailableDocuments>>, DynamicError> {
        let (_, available) = self
            .resources
            .prepare(
                &self.user,
                None,
                prepared.plan.clone(),
                HashMap::new(),
                self.memory,
                false,
                Some(base),
                None,
            )
            .map_err(|e| {
                let mut d = DynamicError::w3c(e.code.local_name, e.message, Span::default());
                d.namespace = e.code.namespace_uri;
                d
            })?;
        Ok(Some(Arc::new(available) as Arc<dyn AvailableDocuments>))
    }
}

impl Transformer for QueryTransformer {
    fn transform(
        &self,
        options: &urdr_xdm::XdmMap,
        base_uri: Option<&str>,
        interrupt: &Interrupt,
    ) -> Result<urdr_xdm::XdmMap, DynamicError> {
        // A query has no base URI of its own: `/database/path` names a
        // stored stylesheet.
        let base = base_uri.unwrap_or(ROOT_URI);
        urdr_xslt::call_transform(options, Some(base), self, interrupt)
    }
}

/// The base URI against which `/database/path` names a stored document.
const ROOT_URI: &str = "urdr:/";

/// The engine error for an XSLT error, with its place in the stylesheet
/// in the message.
fn xslt_error(e: XsltError) -> EngineError {
    let code = urdr_xq_exec::static_code(e.code());
    let namespace = if URDR_CODES.contains(&code) {
        URDR_ERRORS
    } else {
        W3C_ERRORS
    };
    let mut message = e.message().to_owned();
    if code != e.code() {
        message = format!("{}: {message}", e.code());
    }
    if let Some(l) = e.location() {
        message = format!("{message} (at {l})");
    }
    let mut out = EngineError::query(namespace, code, message, (0, 0));
    out.span = None;
    out
}

/// Codes the evaluator raises in Urdr's own namespace.
const URDR_CODES: &[&str] = &["TIME0001", "CANC0001", "LIMT0001", "LIMT0002", "NIMP0001"];

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn reads_names() {
        assert_eq!(eqname("main").unwrap(), (String::new(), "main".into()));
        assert_eq!(
            eqname("Q{urn:x}main").unwrap(),
            ("urn:x".into(), "main".into())
        );
        assert!(eqname("p:main").is_err());
        assert!(eqname("").is_err());
        assert!(eqname("Q{urn:x").is_err());
    }

    #[test]
    fn names_stored_documents() {
        let doc = DocumentRef {
            database: "db".into(),
            path: "xsl/a.xsl".into(),
        };
        assert_eq!(stored_uri(&doc), "urdr:/db/xsl/a.xsl");
    }
}
