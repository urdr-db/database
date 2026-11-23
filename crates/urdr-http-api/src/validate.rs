//! `POST /v1/validate`: check a document against its schemas: XML Schema,
//! RELAX NG, Schematron and DTD (decision
//! `validate-request`).

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use urdr_engine::{IssueSeverity, ValidationReport, ValidationStatus};

use crate::auth::Caller;
use crate::error::ApiError;
use crate::query::is_json;
use crate::{Api, WholeBody, blocking};

/// The request body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Body {
    database: String,
    path: String,
    /// The document's text, checked as if stored at `path`; without it,
    /// the stored document is checked.
    #[serde(default)]
    text: Option<String>,
    /// The schema, as `/database/path` or a path relative to `path`;
    /// without it, the one the document's location hints name.
    #[serde(default)]
    schema: Option<String>,
    /// Download schemas on plain `http:` from listed sites: only after the
    /// user agreed, told the dangers (decision `schema-sources`).
    #[serde(default)]
    allow_http: bool,
}

pub(crate) async fn run(
    State(api): State<Arc<Api>>,
    caller: Caller,
    headers: HeaderMap,
    WholeBody(body): WholeBody,
) -> Result<Response, ApiError> {
    // Only JSON, as for queries: another site's page cannot send it
    // without a CORS preflight, which the server never allows.
    if !is_json(&headers) {
        return Err(ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "urdr:HTTP0004",
            "send the check as application/json",
        ));
    }
    let body: Body = serde_json::from_slice(&body)
        .map_err(|e| ApiError::bad_request(format!("the request body: {e}")))?;
    if let Some(note) = caller.note() {
        note.target(&body.database, &body.path);
    }
    let session = api.engine.session(&caller.user);
    let report = blocking(move || {
        let data = match body.text {
            Some(t) => t.into_bytes(),
            None => session
                .retrieve_document(&body.database, &body.path)?
                .to_vec(),
        };
        session.validate_with(
            &body.database,
            &body.path,
            &data,
            body.schema.as_deref().unwrap_or(""),
            body.allow_http,
        )
    })
    .await?;
    Ok((
        [(header::CONTENT_TYPE, "application/json")],
        report_json(&report).to_string(),
    )
        .into_response())
}

/// The report as JSON: `status` is `valid`, `invalid` or `no-schema`.
fn report_json(r: &ValidationReport) -> serde_json::Value {
    let status = match r.status {
        ValidationStatus::Valid => "valid",
        ValidationStatus::Invalid => "invalid",
        ValidationStatus::NoSchema => "no-schema",
    };
    let issues: Vec<serde_json::Value> = r
        .issues
        .iter()
        .map(|i| {
            serde_json::json!({
                "constraint": i.constraint,
                "path": i.path,
                "message": i.message,
                "language": i.language.name(),
                "severity": match i.severity {
                    IssueSeverity::Error => "error",
                    IssueSeverity::Warning => "warning",
                    IssueSeverity::Info => "info",
                },
            })
        })
        .collect();
    serde_json::json!({
        "status": status,
        "schemas": r.schemas,
        "issues": issues,
        "note": r.note,
        "languages": r.languages.iter().map(|l| l.name()).collect::<Vec<_>>(),
        "http_schemas": r.http_schemas,
    })
}
