//! `POST /v1/query`: run a query, answer in JSON or XML, or with the
//! query's own serialization (`?output=raw`).

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use serde::Deserialize;
use serde_json::Value as JsonValue;
use urdr_engine::{
    CancelToken, DocumentRef, ItemKind, OutputMethod, QueryLanguage, QueryRequest, SerializedItem,
    Value,
};

use crate::auth::Caller;
use crate::error::ApiError;
use crate::format::{Format, escape};
use crate::{Api, WholeBody, answer, blocking};

/// The response header that says how many stored documents a query
/// created, changed, renamed or deleted (U-06).
pub const DOCUMENTS_CHANGED: &str = "urdr-documents-changed";

/// Namespace of the elements wrapping XML query results.
pub const RESULTS_NAMESPACE: &str = "urn:urdr:results";

/// The request body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Body {
    query: String,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    context: Option<Context>,
    #[serde(default)]
    variables: serde_json::Map<String, JsonValue>,
    #[serde(default)]
    timeout_ms: u32,
    #[serde(default)]
    timezone: Option<String>,
    /// Most threads the query may use; 0 for the server's number.
    #[serde(default)]
    cores: u32,
}

/// The query string: how JSON results write nodes (decision `xml-to-json`).
#[derive(Deserialize)]
pub(crate) struct Options {
    /// `direct` (the default) or `w3c`.
    json: Option<String>,
    /// Element names that are always arrays, separated by commas.
    arrays: Option<String>,
    /// `raw`: the whole result serialized as the query declares, with its
    /// media type, instead of a JSON array or wrapped XML (decision
    /// `http-scope`).
    output: Option<String>,
}

/// Urdr's serialization parameter `local`, by its expanded name.
fn extension(local: &str, value: &str) -> (String, String) {
    (
        format!("Q{{{}}}{local}", urdr_engine::URDR_SERIALIZATION_NAMESPACE),
        value.to_owned(),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Context {
    database: String,
    path: String,
}

pub(crate) async fn run(
    State(api): State<Arc<Api>>,
    caller: Caller,
    headers: HeaderMap,
    Query(options): Query<Options>,
    WholeBody(body): WholeBody,
) -> Result<Response, ApiError> {
    // Only JSON: a browser asks the server before sending that from
    // another site (a CORS preflight), which the server never allows, so
    // no other site can run a query with a user's cached Basic login.
    if !is_json(&headers) {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "urdr:HTTP0004",
            "send the query as application/json",
        ));
    }
    let raw = match options.output.as_deref() {
        None => false,
        Some("raw") => true,
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "unknown output {other:?}; use raw, or leave it out for JSON or XML"
            )));
        }
    };
    // A raw answer has the query's own media type, whatever `Accept` says.
    let format = if raw {
        Format::Json
    } else {
        Format::from_headers(&headers)?
    };
    let body: Body = serde_json::from_slice(&body)
        .map_err(|e| ApiError::bad_request(format!("the request body: {e}")))?;
    if let Some(note) = caller.note() {
        note.query(&body.query);
        if let Some(c) = &body.context {
            note.target(&c.database, &c.path);
        }
    }
    let language = match body.language.as_deref() {
        None | Some("xquery") => QueryLanguage::XQuery,
        Some("xpath") => QueryLanguage::XPath,
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "unknown language {other:?}; use xquery or xpath"
            )));
        }
    };
    let mut variables = Vec::new();
    for (name, value) in body.variables {
        let (namespace, local) = split_name(&name)?;
        variables.push((namespace, local, values(&name, value)?));
    }
    let implicit_timezone = body
        .timezone
        .as_deref()
        .map(urdr_engine::parse_timezone)
        .transpose()
        .map_err(|e| ApiError::bad_request(format!("timezone: {e}")))?;
    let request = QueryRequest {
        query: body.query,
        language,
        variables,
        // JSON for both formats: unlike the XML method, it can write any
        // item on its own (a lone attribute is SENR0001 with XML), and
        // [`xml`] unpacks it again. A raw answer keeps the query's method.
        output_method: (!raw).then_some(OutputMethod::Json),
        output_parameters: output_parameters(format, &options)?,
        timeout_ms: body.timeout_ms,
        cores: body.cores,
        implicit_timezone,
        context: body.context.map(|c| DocumentRef {
            database: c.database,
            path: c.path,
        }),
        ..QueryRequest::default()
    };
    let step = api.txns.step(&caller.user, &headers, None)?;
    let session = api.engine.session(&caller.user);
    if raw {
        let (document, changed) = blocking(move || {
            let cancel = CancelToken::new();
            match step {
                Some((id, open)) => open.run(&id, |txn| txn.execute_document(&request, &cancel)),
                None => session.execute_document(&request, &cancel),
            }
        })
        .await?;
        if let Some(note) = caller.note() {
            note.items(1);
        }
        return Ok(raw_answer(document, changed));
    }
    let (items, changed) = blocking(move || {
        let cancel = CancelToken::new();
        let executed = match step {
            Some((id, open)) => open.run(&id, |txn| txn.execute(&request, &cancel))?,
            None => session.execute_update(&request, &cancel)?,
        };
        let items = executed.items.collect::<Result<Vec<_>, _>>()?;
        Ok((items, executed.documents_changed))
    })
    .await?;
    if let Some(note) = caller.note() {
        note.items(items.len() as u64);
    }
    let mut response = answer(format, json(&items), xml(&items));
    response
        .headers_mut()
        .insert(DOCUMENTS_CHANGED, HeaderValue::from(changed));
    Ok(response)
}

/// The whole result as the query serialized it. A result is the query's
/// to shape, so it may be HTML: `nosniff` and a sandbox keep a browser
/// from running scripts in it with the server's origin.
fn raw_answer(document: urdr_engine::OutputDocument, changed: u64) -> Response {
    let content_type = if document.media_type.starts_with("text/")
        || document.media_type.ends_with("+xml")
        || document.media_type.ends_with("/xml")
        || document.media_type.ends_with("/json")
    {
        format!("{}; charset={}", document.media_type, document.encoding)
    } else {
        document.media_type
    };
    let mut response = Response::new(axum::body::Body::from(document.data));
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&content_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox"),
    );
    headers.insert(DOCUMENTS_CHANGED, HeaderValue::from(changed));
    response
}

/// Urdr's JSON parameters for the request. The XML format unpacks nodes
/// from their XML in a JSON string, so it always asks for that form.
fn output_parameters(format: Format, options: &Options) -> Result<Vec<(String, String)>, ApiError> {
    if format == Format::Xml {
        return Ok(vec![extension("json-nodes", "w3c")]);
    }
    let mut parameters = Vec::new();
    match options.json.as_deref() {
        None | Some("direct") => {}
        Some("w3c") => parameters.push(extension("json-nodes", "w3c")),
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "unknown json {other:?}; use direct or w3c"
            )));
        }
    }
    if let Some(arrays) = &options.arrays {
        parameters.push(extension("json-arrays", arrays));
    }
    Ok(parameters)
}

/// `name` or `Q{uri}local` as namespace URI and local name.
pub(crate) fn split_name(name: &str) -> Result<(String, String), ApiError> {
    let (namespace, local) = match name.strip_prefix("Q{") {
        Some(rest) => rest
            .split_once('}')
            .ok_or_else(|| ApiError::bad_request(format!("bad variable name {name:?}")))?,
        None => ("", name),
    };
    if local.is_empty() || local.contains(':') {
        return Err(ApiError::bad_request(format!(
            "bad variable name {name:?}; use a local name or Q{{uri}}local"
        )));
    }
    Ok((namespace.to_owned(), local.to_owned()))
}

/// A variable's JSON value as a sequence: an array is a sequence of its
/// members; `{"type": "xs:date", "value": "…"}` is a typed atomic value;
/// `{"xml": "…"}` a document and `{"json": "…"}` parsed JSON.
pub(crate) fn values(name: &str, value: JsonValue) -> Result<Vec<Value>, ApiError> {
    match value {
        JsonValue::Array(members) => members
            .into_iter()
            .map(|m| match m {
                JsonValue::Array(_) => Err(ApiError::bad_request(format!(
                    "variable {name}: a sequence cannot hold another sequence"
                ))),
                m => one(name, m),
            })
            .collect(),
        JsonValue::Null => Ok(Vec::new()),
        v => Ok(vec![one(name, v)?]),
    }
}

fn one(name: &str, value: JsonValue) -> Result<Value, ApiError> {
    let bad = || {
        ApiError::bad_request(format!(
            "variable {name}: use a string, number, boolean, array, \
             {{\"type\": …, \"value\": …}}, {{\"xml\": …}} or {{\"json\": …}}"
        ))
    };
    Ok(match value {
        JsonValue::String(s) => Value::String(s),
        JsonValue::Bool(b) => Value::Boolean(b),
        JsonValue::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Double(n.as_f64().ok_or_else(bad)?),
        },
        JsonValue::Object(map) => {
            let text = |key: &str| map.get(key).and_then(JsonValue::as_str).map(str::to_owned);
            match (
                map.len(),
                text("type"),
                text("value"),
                text("xml"),
                text("json"),
            ) {
                (2, Some(type_name), Some(lexical), None, None) => {
                    Value::Atomic { type_name, lexical }
                }
                (1, None, None, Some(xml), None) => Value::Xml(xml),
                (1, None, None, None, Some(json)) => Value::Json(json),
                _ => return Err(bad()),
            }
        }
        JsonValue::Null | JsonValue::Array(_) => return Err(bad()),
    })
}

/// The items as one JSON array; each item was serialized as JSON.
fn json(items: &[SerializedItem]) -> String {
    let mut out = String::from("[");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&String::from_utf8_lossy(&item.data));
    }
    out.push(']');
    out
}

fn kind_name(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Document => "document",
        ItemKind::Element => "element",
        ItemKind::Attribute => "attribute",
        ItemKind::Text => "text",
        ItemKind::Comment => "comment",
        ItemKind::ProcessingInstruction => "processing-instruction",
        ItemKind::Namespace => "namespace",
        ItemKind::Atomic => "atomic",
        ItemKind::Map => "map",
        ItemKind::Array => "array",
        ItemKind::Function => "function",
    }
}

/// The items wrapped in one XML document (decision 75):
/// `<r:results xmlns:r="urn:urdr:results"><r:item kind="…">…</r:item>…`.
///
/// Each item comes serialized as JSON. Nodes that can stand in element
/// content are a JSON string of their XML, written as it is; attributes
/// give their value, and other items (atomic values, maps, arrays) their
/// JSON text if not a string, all as escaped text.
fn xml(items: &[SerializedItem]) -> String {
    let mut out = format!("<r:results xmlns:r=\"{RESULTS_NAMESPACE}\">");
    for item in items {
        let raw = String::from_utf8_lossy(&item.data);
        let data = match serde_json::from_str::<JsonValue>(&raw) {
            Ok(JsonValue::String(s)) => s,
            _ => raw.into_owned(),
        };
        out.push_str("<r:item kind=\"");
        out.push_str(kind_name(item.kind));
        out.push('"');
        if let Some(t) = &item.type_name {
            out.push_str(&format!(" type=\"{}\"", escape(t)));
        }
        out.push('>');
        match item.kind {
            ItemKind::Document => out.push_str(strip_declaration(&data)),
            ItemKind::Element
            | ItemKind::Text
            | ItemKind::Comment
            | ItemKind::ProcessingInstruction => out.push_str(&data),
            _ => out.push_str(&escape(&data)),
        }
        out.push_str("</r:item>");
    }
    out.push_str("</r:results>");
    out
}

/// A document without its XML declaration, which may not appear inside
/// another element.
fn strip_declaration(text: &str) -> &str {
    if let Some(rest) = text.strip_prefix("<?xml ")
        && let Some(end) = rest.find("?>")
    {
        return rest[end + 2..].trim_start();
    }
    text
}

/// Whether `Content-Type` is `application/json`, with or without
/// parameters.
pub(crate) fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn variable_values() {
        let v = |j: &str| values("v", serde_json::from_str(j).unwrap());
        assert_eq!(v("\"a\"").unwrap(), [Value::String("a".into())]);
        assert_eq!(v("3").unwrap(), [Value::Integer(3)]);
        assert_eq!(v("2.5").unwrap(), [Value::Double(2.5)]);
        assert_eq!(v("true").unwrap(), [Value::Boolean(true)]);
        assert_eq!(v("null").unwrap(), []);
        assert_eq!(
            v("[1, \"x\"]").unwrap(),
            [Value::Integer(1), Value::String("x".into())]
        );
        assert_eq!(
            v(r#"{"type": "xs:date", "value": "2026-11-19"}"#).unwrap(),
            [Value::Atomic {
                type_name: "xs:date".into(),
                lexical: "2026-11-19".into()
            }]
        );
        assert_eq!(
            v(r#"{"xml": "<a/>"}"#).unwrap(),
            [Value::Xml("<a/>".into())]
        );
        assert!(v("[[1]]").is_err());
        assert!(v(r#"{"type": "xs:date"}"#).is_err());
        assert!(v(r#"{"xml": "<a/>", "json": "1"}"#).is_err());
    }

    #[test]
    fn variable_names() {
        assert_eq!(split_name("word").unwrap(), (String::new(), "word".into()));
        assert_eq!(
            split_name("Q{urn:x}word").unwrap(),
            ("urn:x".into(), "word".into())
        );
        assert!(split_name("p:word").is_err());
        assert!(split_name("Q{urn:x").is_err());
        assert!(split_name("").is_err());
    }

    #[test]
    fn declarations() {
        assert_eq!(strip_declaration("<?xml version=\"1.0\"?>\n<a/>"), "<a/>");
        assert_eq!(strip_declaration("<a/>"), "<a/>");
    }
}
