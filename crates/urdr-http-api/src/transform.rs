//! `POST /v1/transform`: run an XSLT stylesheet (decision
//! `transform-request`).

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::Value as JsonValue;
use urdr_engine::{CancelToken, DocumentRef, OutputDocument, TransformRequest};

use crate::auth::Caller;
use crate::error::ApiError;
use crate::query::{is_json, split_name, values};
use crate::{Api, WholeBody, blocking};

/// The response header that counts the result documents a principal-only
/// answer leaves out.
pub const RESULT_DOCUMENTS_HEADER: &str = "urdr-result-documents";

/// The request body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Body {
    stylesheet: Document,
    #[serde(default)]
    source: Option<Document>,
    #[serde(default)]
    parameters: serde_json::Map<String, JsonValue>,
    #[serde(default)]
    initial_template: Option<String>,
    #[serde(default)]
    initial_mode: Option<String>,
    #[serde(default)]
    timeout_ms: u32,
    /// Check `xsl:assert` instructions.
    #[serde(default)]
    assertions: bool,
    /// Most threads the transformation may use; 0 for the server's
    /// number.
    #[serde(default)]
    cores: u32,
}

/// A stored document, or a text sent as if it were stored at `path`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    #[serde(default)]
    database: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    text: Option<String>,
}

/// The query string.
#[derive(Deserialize)]
pub(crate) struct Options {
    /// `principal` (the default): the principal result as it is, with its
    /// media type. `all`: every result, in a JSON object.
    results: Option<String>,
}

pub(crate) async fn run(
    State(api): State<Arc<Api>>,
    caller: Caller,
    headers: HeaderMap,
    Query(options): Query<Options>,
    WholeBody(body): WholeBody,
) -> Result<Response, ApiError> {
    // Only JSON, as for queries: another site's page cannot send it
    // without a CORS preflight, which the server never allows.
    if !is_json(&headers) {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "urdr:HTTP0004",
            "send the transformation as application/json",
        ));
    }
    let all = match options.results.as_deref() {
        None | Some("principal") => false,
        Some("all") => true,
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "unknown results {other:?}; use principal or all"
            )));
        }
    };
    let body: Body = serde_json::from_slice(&body)
        .map_err(|e| ApiError::bad_request(format!("the request body: {e}")))?;
    let mut parameters = Vec::new();
    for (name, value) in body.parameters {
        let (namespace, local) = split_name(&name)?;
        parameters.push((namespace, local, values(&name, value)?));
    }
    if body.stylesheet.path.is_empty() || body.stylesheet.database.is_empty() {
        return Err(ApiError::bad_request(
            "the stylesheet needs a database and a path, also when its text is sent",
        ));
    }
    let (source, source_text) = match body.source {
        None => (None, None),
        Some(d) => {
            let named = !d.database.is_empty() || !d.path.is_empty();
            (
                named.then_some(DocumentRef {
                    database: d.database,
                    path: d.path,
                }),
                d.text.map(String::into_bytes),
            )
        }
    };
    // As a Ratatoskr Transform is logged: the source, and the stylesheet
    // in words.
    if let Some(note) = caller.note() {
        if let Some(s) = &source {
            note.target(&s.database, &s.path);
        }
        let sent = if body.stylesheet.text.is_some() {
            " (sent)"
        } else {
            ""
        };
        note.detail(format!(
            "stylesheet {}/{}{sent}",
            body.stylesheet.database, body.stylesheet.path
        ));
    }
    let request = TransformRequest {
        stylesheet: DocumentRef {
            database: body.stylesheet.database,
            path: body.stylesheet.path,
        },
        stylesheet_text: body.stylesheet.text.map(String::into_bytes),
        source,
        source_text,
        parameters,
        initial_template: body.initial_template,
        initial_mode: body.initial_mode,
        timeout_ms: body.timeout_ms,
        assertions: body.assertions,
        cores: body.cores,
    };
    let session = api.engine.session(&caller.user);
    let (output, messages) = blocking(move || {
        let mut messages = Vec::new();
        let output = session.transform_with_messages(&request, &CancelToken::new(), &mut messages);
        Ok((output, messages))
    })
    .await?;
    let output = match output {
        Ok(output) => output,
        // With every result asked for, the messages come with the error
        // too: a terminating xsl:message says why the run stopped.
        Err(e) if all && !messages.is_empty() => {
            let e = ApiError::from(e);
            if e.retry_after.is_none() {
                let body = serde_json::json!({
                    "code": e.code,
                    "message": e.message,
                    "messages": messages,
                });
                return Ok((
                    e.status,
                    [(header::CONTENT_TYPE, "application/json")],
                    body.to_string(),
                )
                    .into_response());
            }
            return Err(e);
        }
        Err(e) => return Err(e.into()),
    };
    if all {
        let results: Vec<JsonValue> = std::iter::once(&output.principal)
            .chain(&output.result_documents)
            .map(result_json)
            .collect();
        let body = serde_json::json!({ "results": results, "messages": messages }).to_string();
        return Ok(([(header::CONTENT_TYPE, "application/json")], body).into_response());
    }
    let p = output.principal;
    let mut response = (
        [(
            header::CONTENT_TYPE,
            content_type(&p.media_type, &p.encoding),
        )],
        p.data,
    )
        .into_response();
    if !output.result_documents.is_empty() {
        response.headers_mut().insert(
            RESULT_DOCUMENTS_HEADER,
            HeaderValue::from(output.result_documents.len()),
        );
    }
    Ok(response)
}

/// One result in the `results=all` answer. Results are text in the
/// encoding the output definition names, UTF-8 by default; JSON holds
/// only Unicode text, so they are read as UTF-8 here, and a stylesheet
/// with another encoding should be run with `results=principal`.
fn result_json(r: &OutputDocument) -> JsonValue {
    serde_json::json!({
        "href": r.href,
        "method": r.method,
        "media_type": r.media_type,
        "encoding": r.encoding,
        "data": String::from_utf8_lossy(&r.data),
    })
}

/// The `Content-Type` of a result: its media type, with its encoding as
/// `charset` for text types. A media type that is not a valid header
/// value falls back to `application/octet-stream`.
fn content_type(media_type: &str, encoding: &str) -> HeaderValue {
    let text = media_type.starts_with("text/")
        || media_type.ends_with("+xml")
        || matches!(media_type, "application/xml" | "application/json");
    let value = if text && !media_type.contains(';') && !encoding.is_empty() {
        format!("{media_type}; charset={}", encoding.to_ascii_lowercase())
    } else {
        media_type.to_owned()
    };
    HeaderValue::from_str(&value)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn content_types() {
        assert_eq!(
            content_type("text/html", "UTF-8"),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            content_type("application/xhtml+xml", "ISO-8859-1"),
            "application/xhtml+xml; charset=iso-8859-1"
        );
        assert_eq!(
            content_type("text/plain; charset=iso-8859-1", "UTF-8"),
            "text/plain; charset=iso-8859-1"
        );
        assert_eq!(content_type("image/svg", "UTF-8"), "image/svg");
        assert_eq!(
            content_type("bad\nvalue", "UTF-8"),
            "application/octet-stream"
        );
    }
}
