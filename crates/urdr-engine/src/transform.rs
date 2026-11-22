//! Running an XSLT stylesheet over a stored document (work package X-03,
//! decision `transform-request`).
//!
//! The stylesheet is a stored document, or a text sent with the request
//! as if it were stored at a path. Its base URI is `urdr:/database/path`,
//! so `xsl:import`, `xsl:include` and relative `fn:doc` URIs resolve
//! against its place in the database, as schema locations do (decision
//! `schema-sources`). Imported modules are read with the caller's
//! permissions.
//!
//! As for queries, the evaluator never waits for storage: the documents
//! the stylesheet names with `fn:doc`, `fn:collection` and
//! `fn:uri-collection` (literal arguments) are read before it runs, in one
//! snapshot per database.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use urdr_xdm::{Item, NodeHandle, Sequence, TreeSource};
use urdr_xml_parse::ParseOptions;
use urdr_xml_serialize::{Method, Params};
use urdr_xq_exec::{AvailableDocuments, DynamicError, Interrupt, Span, Transformer};
use urdr_xslt::{CompileOptions, Entry, ModuleLoader, SpaceRules, TransformOptions, XsltError};

use crate::available::STORED_SCHEME;
use crate::error::{EngineError, ErrorCode, URDR_ERRORS, W3C_ERRORS};
use crate::query::{CancelToken, DocumentRef, QueryLimits, Value};
use crate::resources::Resources;

/// A stylesheet to run, and what to run it on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransformRequest {
    /// The stylesheet: the stored document at this path, or
    /// [`stylesheet_text`](Self::stylesheet_text) as if stored there.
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
    /// longer fails with `urdr:TIME0001`.
    pub timeout_ms: u32,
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

/// Runs `request` for `user`: see [`crate::Session::transform`].
pub(crate) fn transform(
    resources: &Resources,
    user: &str,
    request: &TransformRequest,
    limits: QueryLimits,
    cancel: &CancelToken,
) -> Result<TransformOutput, EngineError> {
    let started = Instant::now();
    let deadline = (request.timeout_ms > 0)
        .then(|| started + Duration::from_millis(u64::from(request.timeout_ms)));
    let base = stored_uri(&request.stylesheet);
    let loader = StoredLoader { resources, user };
    let text = match &request.stylesheet_text {
        Some(t) => t.clone(),
        None => read_stored(resources, user, &request.stylesheet)?,
    };
    let stylesheet = urdr_xslt::read_stylesheet(
        &text,
        &base,
        &CompileOptions {
            loader: Some(&loader),
            ..CompileOptions::default()
        },
    )
    .map_err(xslt_error)?;
    let entry = entry(request)?;
    let prepared = urdr_xslt::prepare(&stylesheet, entry.as_ref()).map_err(xslt_error)?;

    // Read what the stylesheet names, and the stored source document. The
    // plan `prepare` would rewrite for index scans is not used: the
    // documents are read whole, as the stylesheet's own plan needs them.
    let stored_source = request
        .source
        .as_ref()
        .filter(|_| request.source_text.is_none());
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
    let space = SpaceRules::of(&stylesheet);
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
    let params = crate::vars::convert(&request.parameters)?
        .into_iter()
        .map(|(name, value)| ((name.namespace.to_string(), name.local.to_string()), value))
        .collect();
    if cancel.is_cancelled() {
        return Err(EngineError::new(
            ErrorCode::CANC0001,
            "request cancelled by the client",
        ));
    }
    let result = urdr_xslt::run(
        &stylesheet,
        &prepared,
        TransformOptions {
            context_item,
            params,
            documents: Some(Arc::new(available) as Arc<dyn AvailableDocuments>),
            interrupt: Interrupt::with_memory_limit(deadline, Some(cancel.flag()), limits.memory),
            ..TransformOptions::default()
        },
    )
    .map_err(xslt_error)?;
    let mut returned: u64 = 0;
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

/// A result with its method and media type.
fn output(href: String, data: Vec<u8>, params: &Params) -> OutputDocument {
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
        read_stored(
            self.resources,
            self.user,
            &DocumentRef {
                database: database.to_owned(),
                path: path.to_owned(),
            },
        )
        .map_err(|e| e.to_string())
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
    let code = intern(e.code());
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

/// The most distinct error codes [`intern`] keeps.
const MAX_CODES: usize = 1024;

/// Codes the evaluator raises in Urdr's own namespace.
const URDR_CODES: &[&str] = &["TIME0001", "CANC0001", "LIMT0001", "LIMT0002", "NIMP0001"];

/// Error codes as `'static` strings, as [`ErrorCode`] holds them. XSLT
/// error codes are a small fixed set, so each is kept once. `fn:error`
/// and `xsl:message terminate="yes"` may raise any code; past
/// [`MAX_CODES`] distinct ones, such a code is reported as `FOER0000`,
/// with the real one still in the message, so that a stylesheet cannot
/// make the server keep ever more of them.
fn intern(code: &str) -> &'static str {
    static CODES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut codes = CODES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(c) = codes.get(code) {
        return c;
    }
    if codes.len() >= MAX_CODES {
        return "FOER0000";
    }
    let leaked: &'static str = Box::leak(code.to_owned().into_boxed_str());
    codes.insert(leaked);
    leaked
}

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
