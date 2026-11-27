//! Running an XSLT stylesheet in the browser, with no server (decision
//! `offline-transform`).
//!
//! Urðr Studio runs a project's stylesheet tab offline through this module.
//! It uses the engine's own XSLT 3.0 processor (`urdr_xslt`), the one the
//! server's `Transform` request runs, so a stylesheet gives the same
//! outputs, messages and errors in both.
//!
//! As for validation, the browser finds files asynchronously but the
//! processor reads them synchronously, so a run is a conversation: the
//! caller passes the stylesheet, the source and every file it has so far
//! ([`TransformRequest::files`]); a run that needed a module
//! (`xsl:include`, `xsl:import`) or a document (`fn:doc`) it was not given
//! fails, and lists it in [`TransformFailure::needed`]; the caller fetches
//! what it can and runs again. A run is cheap to repeat: nothing is kept
//! between runs, and nothing is written.
//!
//! What differs from the server: there are no databases, so `fn:doc` reads
//! only the files the caller gives and `fn:collection` finds nothing;
//! `xsl:use-package` finds no packages; the source is never streamed; and
//! the caller gives the current date and time, since WebAssembly without
//! an operating system has no clock. The caller stops a run that takes too
//! long by ending the worker it runs in.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::Files;
use serde_json::{Value, json};
use urdr_xdm::{AtomicValue, Item, NodeHandle, Sequence};
use urdr_xml_parse::ParseOptions;
use urdr_xml_serialize::Params;
use urdr_xq_exec::{AvailableDocuments, DynamicError};
use urdr_xslt::{CompileOptions, Messages, SpaceRules, TransformOptions, XsltError};

/// What to run.
#[derive(Debug, Clone, Default)]
pub struct TransformRequest {
    /// The stylesheet's text.
    pub stylesheet: String,
    /// The stylesheet's absolute URI, against which its includes, imports
    /// and relative `fn:doc` URIs resolve, such as
    /// `project:/xslt/letters.xsl`.
    pub base: String,
    /// The source document's text, which becomes the global context item
    /// and the initial match selection; `None` runs without one, which
    /// needs an initial template.
    pub source: Option<String>,
    /// The source document's absolute URI, for its base URI and
    /// `fn:document-uri`. Empty for none: the source then has the
    /// stylesheet's base URI and no document URI.
    pub source_base: String,
    /// Modules and documents by absolute URI: every one the caller has
    /// found so far.
    pub files: HashMap<String, String>,
    /// Values of stylesheet parameters, by name (`local` or
    /// `Q{uri}local`), each an `xs:string`, as the server's `Transform`
    /// takes them from Studio.
    pub parameters: Vec<(String, String)>,
    /// The named template to call, as `local` or `Q{uri}local`.
    pub initial_template: Option<String>,
    /// The mode to apply templates in, as `local` or `Q{uri}local`.
    pub initial_mode: Option<String>,
    /// Check `xsl:assert` instructions.
    pub assertions: bool,
    /// The current date and time, as milliseconds since 1970-01-01 UTC,
    /// and the caller's offset from UTC in minutes (east positive). Needed
    /// by `fn:current-dateTime` and its kin; without it they fail.
    pub now: Option<(f64, i16)>,
}

/// One serialized result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformedDocument {
    /// The `href` of its `xsl:result-document`; empty for the principal
    /// result.
    pub href: String,
    /// The output method: `xml`, `html`, `xhtml`, `text`, `json` or
    /// `adaptive`.
    pub method: &'static str,
    /// Its media type.
    pub media_type: String,
    /// The encoding the output definition names. The text is always
    /// given as a string: bytes in another encoding are read as UTF-8,
    /// with any that are not replaced.
    pub encoding: String,
    /// The serialized result.
    pub text: String,
}

/// What a run produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformReport {
    /// The principal result, then those of `xsl:result-document` in the
    /// order made, as the server gives them.
    pub outputs: Vec<TransformedDocument>,
    /// The texts of `xsl:message` and failed `xsl:assert`, and the modes'
    /// warnings (starting `warning: `), in order.
    pub messages: Vec<String>,
}

/// Why a run failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformFailure {
    /// The error code: a W3C code such as `XTSE0010` or `FODC0002`, Urdr's
    /// `DOC0001` for a source that is not well-formed, or `REQUEST` for a
    /// request that cannot be used.
    pub code: String,
    /// What went wrong, for people, with the place in the stylesheet when
    /// known.
    pub message: String,
    /// The messages made before the failure.
    pub messages: Vec<String>,
    /// Absolute URIs the run needed and was not given. When the caller
    /// can give any of them, it runs again.
    pub needed: Vec<String>,
}

/// Runs a stylesheet (see the module's documentation).
///
/// # Errors
/// [`TransformFailure`] when the stylesheet is not usable, the source is
/// not well-formed, or the run fails.
pub fn transform(request: &TransformRequest) -> Result<TransformReport, TransformFailure> {
    // The modules are read as the validators read schemas.
    let files = Files {
        texts: &request.files,
        used: RefCell::default(),
        needed: RefCell::default(),
    };
    let fail =
        |code: &str, message: String, messages: Vec<String>, files: &Files<'_>| TransformFailure {
            code: code.to_owned(),
            message,
            messages,
            needed: files.needed.borrow().clone(),
        };
    let entry = urdr_xslt::host::entry(
        request.initial_template.as_deref(),
        request.initial_mode.as_deref(),
    )
    .map_err(|m| fail("REQUEST", m, Vec::new(), &files))?;
    let stylesheet = urdr_xslt::read_stylesheet(
        request.stylesheet.as_bytes(),
        &request.base,
        &CompileOptions {
            loader: Some(&files),
            ..CompileOptions::default()
        },
    )
    .map_err(|e| {
        let (code, message) = xslt_error(&e);
        fail(&code, message, Vec::new(), &files)
    })?;
    let prepared = urdr_xslt::prepare(&stylesheet, entry.as_ref()).map_err(|e| {
        let (code, message) = xslt_error(&e);
        fail(&code, message, Vec::new(), &files)
    })?;
    let space = SpaceRules::of(&stylesheet);
    let context_item = match &request.source {
        Some(text) => {
            // A source without an address has the stylesheet's as its base
            // URI, as on the server (decision `sent-source-base-uri`).
            let own = !request.source_base.is_empty();
            let base = if own {
                &request.source_base
            } else {
                &request.base
            };
            let tree = urdr_xslt::parse_source(
                text.as_bytes(),
                ParseOptions {
                    base_uri: (!base.is_empty()).then_some(base.as_str()),
                    unnamed: !own,
                    ..ParseOptions::default()
                },
                &space,
            )
            .map_err(|e| {
                fail(
                    "DOC0001",
                    format!(
                        "the source document is not well-formed: {} (at byte {})",
                        e.message(),
                        e.offset()
                    ),
                    Vec::new(),
                    &files,
                )
            })?;
            Some(Item::Node(tree.root_handle()))
        }
        None => None,
    };
    let params = request
        .parameters
        .iter()
        .map(|(name, value)| {
            let name = urdr_xslt::host::eqname(name)?;
            Ok((
                name,
                Sequence::one(Item::Atomic(AtomicValue::string(value.as_str()))),
            ))
        })
        .collect::<Result<HashMap<_, _>, String>>()
        .map_err(|m| fail("REQUEST", m, Vec::new(), &files))?;
    let current_datetime = match request.now {
        Some((millis, offset)) => {
            // Whole milliseconds; a clock before 1970 or past i128 is not one.
            #[allow(clippy::cast_possible_truncation)]
            let nanos = (millis.trunc() as i128).saturating_mul(1_000_000);
            urdr_xq_functions::builtins::datetime_from_unix_nanos(nanos, offset).ok()
        }
        None => None,
    };
    let sink = Arc::new(Messages::default());
    let documents = Arc::new(Documents {
        files: request.files.clone(),
        needed: Mutex::default(),
        parsed: Mutex::default(),
        space,
    });
    let result = urdr_xslt::run(
        &stylesheet,
        &prepared,
        TransformOptions {
            context_item,
            params,
            documents: Some(Arc::clone(&documents) as Arc<dyn AvailableDocuments>),
            messages: Some(Arc::clone(&sink)),
            assertions: request.assertions,
            current_datetime,
            ..TransformOptions::default()
        },
    );
    let messages = urdr_xslt::host::message_texts(&sink);
    for u in documents.needed() {
        if !files.needed.borrow().contains(&u) {
            files.needed.borrow_mut().push(u);
        }
    }
    let result = result.map_err(|e| {
        let (code, message) = xslt_error(&e);
        fail(&code, message, messages.clone(), &files)
    })?;
    let mut outputs = Vec::new();
    let mut write = |href: String,
                     value: &Sequence,
                     params: Result<Params, XsltError>|
     -> Result<(), TransformFailure> {
        let params = params.map_err(|e| {
            let (code, message) = xslt_error(&e);
            fail(&code, message, messages.clone(), &files)
        })?;
        let data = urdr_xml_serialize::serialize_to_bytes(value, &params)
            .map_err(|e| fail(e.code(), e.message().to_owned(), messages.clone(), &files))?;
        outputs.push(output(href, &data, &params));
        Ok(())
    };
    write(String::new(), &result.principal, result.output)?;
    for d in result.result_documents {
        write(d.href, &d.value, d.output)?;
    }
    Ok(TransformReport { outputs, messages })
}

/// The documents `fn:doc` reads: the caller's files, each parsed once,
/// with the stylesheet's `xsl:strip-space` rules as the source is
/// (decision `strip-space-read-documents`).
#[derive(Debug)]
struct Documents {
    files: HashMap<String, String>,
    needed: Mutex<Vec<String>>,
    parsed: Mutex<HashMap<String, urdr_xdm::SentNode>>,
    space: SpaceRules,
}

impl Documents {
    fn needed(&self) -> Vec<String> {
        self.needed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl AvailableDocuments for Documents {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        let unavailable =
            |message: String| DynamicError::w3c("FODC0002", message, urdr_xq_plan::Span::default());
        let mut parsed = self
            .parsed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(n) = parsed.get(uri) {
            return Ok(n.to_local());
        }
        let Some(text) = self.files.get(uri) else {
            let mut needed = self
                .needed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !needed.iter().any(|u| u == uri) {
                needed.push(uri.to_owned());
            }
            return Err(unavailable(format!("{uri} was not found")));
        };
        let tree = urdr_xslt::parse_source(
            text.as_bytes(),
            ParseOptions {
                base_uri: Some(uri),
                ..ParseOptions::default()
            },
            &self.space,
        )
        .map_err(|e| unavailable(format!("{uri} is not well-formed: {}", e.message())))?;
        let node = tree.root_handle();
        parsed.insert(uri.to_owned(), node.to_sent());
        Ok(node)
    }

    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        Err(DynamicError::w3c(
            "FODC0002",
            match uri {
                Some(u) => format!("no collection {u}: offline, only single documents are read"),
                None => "there is no default collection offline".to_owned(),
            },
            urdr_xq_plan::Span::default(),
        ))
    }

    fn uri_collection(&self, uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        self.collection(uri).map(|_| Vec::new())
    }
}

/// The code and message the server gives for `e`.
fn xslt_error(e: &XsltError) -> (String, String) {
    let (code, message) = urdr_xslt::host::error_report(e);
    (code.to_owned(), message)
}

fn output(href: String, data: &[u8], params: &Params) -> TransformedDocument {
    let (method, media_type) = urdr_xslt::host::output_kind(params);
    TransformedDocument {
        href,
        method,
        media_type,
        encoding: if params.encoding.is_empty() {
            "UTF-8".to_owned()
        } else {
            params.encoding.clone()
        },
        text: String::from_utf8_lossy(data).into_owned(),
    }
}

/// Reads a request from JSON: `stylesheet`, `base`, `source`,
/// `sourceBase`, `files` (URI to text), `parameters` (name to string),
/// `initialTemplate`, `initialMode`, `assertions`, and `now` as
/// `{"millis", "offset"}`.
///
/// # Errors
/// Why the JSON is not a request.
pub fn transform_request_from_json(text: &str) -> Result<TransformRequest, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let string = |name: &str| v.get(name).and_then(Value::as_str).map(str::to_owned);
    let Some(stylesheet) = string("stylesheet") else {
        return Err("the request has no stylesheet".to_owned());
    };
    let map = |name: &str| -> Vec<(String, String)> {
        v.get(name)
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, t)| t.as_str().map(|t| (k.clone(), t.to_owned())))
                    .collect()
            })
            .unwrap_or_default()
    };
    let now = v.get("now").and_then(|n| {
        let millis = n.get("millis")?.as_f64()?;
        let offset = i16::try_from(n.get("offset")?.as_i64()?).ok()?;
        Some((millis, offset))
    });
    Ok(TransformRequest {
        stylesheet,
        base: string("base").unwrap_or_default(),
        source: string("source"),
        source_base: string("sourceBase").unwrap_or_default(),
        files: map("files").into_iter().collect(),
        parameters: map("parameters"),
        initial_template: string("initialTemplate").filter(|s| !s.is_empty()),
        initial_mode: string("initialMode").filter(|s| !s.is_empty()),
        assertions: v
            .get("assertions")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        now,
    })
}

/// A result as JSON: `{"outputs": [{"href", "method", "mediaType",
/// "encoding", "text"}], "messages"}`, or `{"error": {"code", "message"},
/// "messages", "needed"}`.
#[must_use]
pub fn transform_result_to_json(result: &Result<TransformReport, TransformFailure>) -> String {
    let value = match result {
        Ok(r) => json!({
            "outputs": r.outputs.iter().map(|o| json!({
                "href": o.href,
                "method": o.method,
                "mediaType": o.media_type,
                "encoding": o.encoding,
                "text": o.text,
            })).collect::<Vec<_>>(),
            "messages": r.messages,
        }),
        Err(f) => json!({
            "error": { "code": f.code, "message": f.message },
            "messages": f.messages,
            "needed": f.needed,
        }),
    };
    value.to_string()
}
