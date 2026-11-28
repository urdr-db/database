//! Errors as HTTP responses: a status and a JSON body with the error code
//! (`docs/http-api.md`, "Errors").

use std::time::Duration;

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use urdr_engine::{EngineError, URDR_ERRORS};

/// An error answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    /// The HTTP status.
    pub status: StatusCode,
    /// The error code as a prefixed name, such as `urdr:RES0001` or
    /// `err:XPST0003`.
    pub code: String,
    /// What went wrong.
    pub message: String,
    /// For `429`: how long to wait before trying again (`Retry-After`).
    pub retry_after: Option<Duration>,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, code: &str, message: impl Into<String>) -> Self {
        Self {
            status,
            code: code.to_owned(),
            message: message.into(),
            retry_after: None,
        }
    }

    pub(crate) fn too_many_requests(code: &str, message: &str, wait: Duration) -> Self {
        Self {
            retry_after: Some(wait),
            ..Self::new(StatusCode::TOO_MANY_REQUESTS, code, message)
        }
    }

    pub(crate) fn unauthorized(message: &str) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "urdr:AUTH0001", message)
    }

    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "urdr:HTTP0001", message)
    }

    pub(crate) fn internal(message: &str) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "urdr:STOR0001", message)
    }
}

impl From<EngineError> for ApiError {
    fn from(e: EngineError) -> Self {
        let code = e.code.to_string();
        let status = if e.code.namespace_uri == URDR_ERRORS {
            match e.code.local_name {
                "RES0001" => StatusCode::NOT_FOUND,
                "RES0002" => StatusCode::CONFLICT,
                "RES0004" => StatusCode::PRECONDITION_FAILED,
                "TXN0001" => StatusCode::CONFLICT,
                "TXN0003" => StatusCode::NOT_FOUND,
                "PERM0001" => StatusCode::FORBIDDEN,
                "NIMP0001" => StatusCode::NOT_IMPLEMENTED,
                "STOR0001" => StatusCode::INTERNAL_SERVER_ERROR,
                "TIME0001" => StatusCode::GATEWAY_TIMEOUT,
                "CANC0001" => StatusCode::SERVICE_UNAVAILABLE,
                "LIMT0001" | "LIMT0002" => StatusCode::UNPROCESSABLE_ENTITY,
                // Busy now, not too large: the request may be sent again.
                "LIMT0005" => StatusCode::SERVICE_UNAVAILABLE,
                // RES0003, DOC0001, INDX0001 and the rest: the request.
                _ => StatusCode::BAD_REQUEST,
            }
        } else {
            // A W3C error: static, type or dynamic errors of the query.
            StatusCode::BAD_REQUEST
        };
        Self {
            status,
            code,
            message: e.message,
            retry_after: None,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = serde_json::json!({ "code": &self.code, "message": &self.message });
        let mut response = (
            self.status,
            [(header::CONTENT_TYPE, "application/json")],
            body.to_string(),
        )
            .into_response();
        if self.status == StatusCode::UNAUTHORIZED {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Basic realm=\"urdr\", charset=\"UTF-8\""),
            );
        }
        response.extensions_mut().insert(crate::log::Answered {
            code: self.code.clone(),
            message: self.message.clone(),
        });
        if let Some(wait) = self.retry_after {
            // Whole seconds, rounded up, so a client never retries early.
            let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(secs.max(1)));
        }
        response
    }
}
