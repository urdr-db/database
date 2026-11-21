//! Versioned HTTP API (`/v1`) handlers (P1-23, decision 75).
//!
//! Layer: 7. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! The server answers these on its TLS port, beside the WebSocket path
//! (`urdr-server`): databases, collections, XML documents, binary
//! resources and queries, with answers in JSON or XML as `Accept` asks.
//! Callers log in with HTTP Basic or a bearer token ([`auth`]). The routes
//! are listed in [`ROUTES`] and described in `docs/http-api.openapi.json`;
//! `docs/http-api.md` explains them.
#![forbid(unsafe_code)]

pub mod auth;
pub mod error;
pub mod format;
mod query;

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use http_body_util::BodyExt as _;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tower::ServiceExt as _;
use urdr_engine::{AccessControl, Engine, EngineError, Resource, ResourceKind, StoreMode};

use crate::auth::{Caller, Logins, Peer, TOKEN_LIFETIME, Tokens, stored_key};
use crate::error::ApiError;
use crate::format::{Format, escape, timestamp};

/// Every route: method and path, with `{name}` for a path parameter. A
/// parameter named `path` may contain `/`.
pub const ROUTES: &[(&str, &str)] = &[
    ("POST", "/v1/tokens"),
    ("DELETE", "/v1/tokens/current"),
    ("GET", "/v1/databases"),
    ("PUT", "/v1/databases/{database}"),
    ("DELETE", "/v1/databases/{database}"),
    ("GET", "/v1/databases/{database}/collections"),
    ("GET", "/v1/databases/{database}/collections/{path}"),
    ("PUT", "/v1/databases/{database}/collections/{path}"),
    ("DELETE", "/v1/databases/{database}/collections/{path}"),
    ("GET", "/v1/databases/{database}/documents/{path}"),
    ("PUT", "/v1/databases/{database}/documents/{path}"),
    ("DELETE", "/v1/databases/{database}/documents/{path}"),
    ("POST", "/v1/query"),
];

/// The API's state: the engine, the users and the tokens handed out.
pub struct Api {
    engine: Engine,
    access: Arc<AccessControl>,
    fake_key: Arc<[u8]>,
    tokens: Tokens,
    logins: Logins,
    max_body: usize,
}

impl std::fmt::Debug for Api {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Api").finish_non_exhaustive()
    }
}

impl Api {
    /// The API over `engine`, logging users in against `access`.
    /// `fake_key` is the server secret that keeps unknown users' fake
    /// credentials stable, as for SCRAM logins; `max_body` is the largest
    /// request body accepted, in bytes.
    pub fn new(
        engine: Engine,
        access: Arc<AccessControl>,
        fake_key: Vec<u8>,
        max_body: usize,
    ) -> Arc<Self> {
        Arc::new(Self {
            engine,
            access,
            fake_key: fake_key.into(),
            tokens: Tokens::default(),
            logins: Logins::default(),
            max_body,
        })
    }

    /// The routes as an axum router.
    pub fn router(self: &Arc<Self>) -> Router {
        let wild = |p: &str| p.replace("{path}", "{*path}");
        let r = |i: usize| wild(ROUTES[i].1);
        Router::new()
            .route(&r(0), post(create_token))
            .route(&r(1), axum::routing::delete(delete_token))
            .route(&r(2), get(list_databases))
            .route(&r(3), put(create_database).delete(drop_database))
            .route(&r(5), get(list_collections))
            .route(
                &r(6),
                get(list_collection)
                    .put(create_collection)
                    .delete(drop_collection),
            )
            .route(&r(9), get(retrieve).put(store).delete(delete_document))
            .route(&r(12), post(query::run))
            .fallback(not_found)
            .with_state(Arc::clone(self))
    }

    /// The API as a service that serves connections.
    pub fn service(self: &Arc<Self>) -> HttpService {
        HttpService(self.router())
    }
}

/// How long a client has to send a request's head, counted from when the
/// server is ready for it. This also closes connections that stay idle
/// between requests for longer.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(30);

/// Longest pause allowed while a request body arrives.
pub const BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Serves HTTP/1.1 connections with the API's routes.
#[derive(Clone, Debug)]
pub struct HttpService(Router);

/// Pages that the server serves on the same port as the API, such as
/// Urðr Studio. A browser sends any request on a connection it keeps
/// open, so a connection the API serves answers requests for these pages
/// too, not with the API's `urdr:HTTP0003`.
pub trait Pages: Send + Sync {
    /// The answer to a `method` request for `path`, or `None` if `path`
    /// is not one of these pages.
    fn page(&self, method: &str, path: &str) -> Option<Page>;
}

/// The answer to a request for one of the [`Pages`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// The status code, such as 200.
    pub status: u16,
    /// Header names and values, without `Content-Length` and `Connection`.
    pub headers: Vec<(&'static str, String)>,
    /// The body, or nothing for a `HEAD` request.
    pub body: Vec<u8>,
    /// The value of `Content-Length`: the body's length, or for a `HEAD`
    /// request the length a `GET` would have had.
    pub length: usize,
}

impl Page {
    /// The status line's reason phrase, such as `OK`.
    pub fn reason(&self) -> &'static str {
        StatusCode::from_u16(self.status)
            .ok()
            .and_then(|s| s.canonical_reason())
            .unwrap_or("")
    }

    fn into_response(self) -> Response {
        let mut response = Response::new(axum::body::Body::from(self.body));
        *response.status_mut() =
            StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let headers = response.headers_mut();
        for (name, value) in self.headers {
            if let Ok(value) = header::HeaderValue::from_str(&value) {
                headers.append(name, value);
            }
        }
        headers.insert(header::CONTENT_LENGTH, self.length.into());
        response
    }
}

impl HttpService {
    /// Serves one HTTP/1.1 connection until it closes; `io` is usually
    /// the TLS stream and `peer` the client's address, which counts its
    /// failed logins. Requests for `pages` get their answers rather than
    /// the API's.
    pub async fn serve<I>(&self, io: I, peer: Option<IpAddr>, pages: Option<Arc<dyn Pages>>)
    where
        I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let router = self.0.clone();
        let service = hyper::service::service_fn(move |mut request: Request<_>| {
            let page = pages
                .as_deref()
                .and_then(|p| p.page(request.method().as_str(), request.uri().path()));
            if let Some(ip) = peer {
                request.extensions_mut().insert(Peer(ip));
            }
            let router = router.clone();
            async move {
                match page {
                    Some(page) => Ok(page.into_response()),
                    None => router.oneshot(request).await,
                }
            }
        });
        let _ = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(HEADER_TIMEOUT)
            .serve_connection(TokioIo::new(io), service)
            .await;
    }
}

/// A request body read whole: no larger than the API's limit, and with no
/// pause longer than [`BODY_IDLE_TIMEOUT`], so a slow client cannot hold
/// a request open.
pub(crate) struct WholeBody(pub(crate) Bytes);

impl FromRequest<Arc<Api>> for WholeBody {
    type Rejection = ApiError;

    async fn from_request(request: Request, api: &Arc<Api>) -> Result<Self, ApiError> {
        let too_large = || {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "urdr:HTTP0009",
                format!("the request body is larger than {} bytes", api.max_body),
            )
        };
        let declared = request
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        if declared.is_some_and(|n| n > api.max_body as u64) {
            return Err(too_large());
        }
        let mut body = request.into_body();
        let mut data = Vec::new();
        loop {
            let frame = tokio::time::timeout(BODY_IDLE_TIMEOUT, body.frame())
                .await
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::REQUEST_TIMEOUT,
                        "urdr:HTTP0008",
                        "the request body stopped arriving",
                    )
                })?;
            let Some(frame) = frame else { break };
            let frame =
                frame.map_err(|e| ApiError::bad_request(format!("the request body: {e}")))?;
            if let Ok(chunk) = frame.into_data() {
                if data.len() + chunk.len() > api.max_body {
                    return Err(too_large());
                }
                data.extend_from_slice(&chunk);
            }
        }
        Ok(Self(data.into()))
    }
}

/// Runs an engine call off the async threads.
async fn blocking<T, F>(f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, EngineError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ApiError::internal("the request failed"))?
        .map_err(ApiError::from)
}

fn answer(format: Format, json: String, xml: String) -> Response {
    let body = match format {
        Format::Json => json,
        Format::Xml => xml,
    };
    ([(header::CONTENT_TYPE, format.content_type())], body).into_response()
}

fn json_list(items: &[String]) -> String {
    serde_json::Value::from(items.to_vec()).to_string()
}

async fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "urdr:HTTP0003", "no such route")
}

async fn create_token(State(api): State<Arc<Api>>, caller: Caller) -> Result<Response, ApiError> {
    if caller.token.is_some() {
        return Err(ApiError::bad_request(
            "a token is made with HTTP Basic, not with another token",
        ));
    }
    // Bound to the credential that logged in: a new password ends it.
    let key = stored_key(&api.access, &caller.user)
        .ok_or_else(|| ApiError::unauthorized("the user no longer exists"))?;
    let token = api.tokens.issue(&caller.user, key)?;
    let body = serde_json::json!({
        "token": token,
        "expires_in": TOKEN_LIFETIME.as_secs(),
    });
    Ok((
        StatusCode::CREATED,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response())
}

async fn delete_token(State(api): State<Arc<Api>>, caller: Caller) -> Result<StatusCode, ApiError> {
    let token = caller
        .token
        .ok_or_else(|| ApiError::bad_request("send the token to end as the bearer token"))?;
    api.tokens.revoke(&token);
    Ok(StatusCode::NO_CONTENT)
}

async fn list_databases(
    State(api): State<Arc<Api>>,
    caller: Caller,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let format = Format::from_headers(&headers)?;
    let session = api.engine.session(&caller.user);
    let names = blocking(move || session.databases()).await?;
    let xml = names
        .iter()
        .map(|n| format!("<database name=\"{}\"/>", escape(n)))
        .collect::<String>();
    Ok(answer(
        format,
        json_list(&names),
        format!("<databases>{xml}</databases>"),
    ))
}

async fn create_database(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path(database): Path<String>,
) -> Result<StatusCode, ApiError> {
    let session = api.engine.session(&caller.user);
    blocking(move || session.create_database(&database)).await?;
    Ok(StatusCode::CREATED)
}

async fn drop_database(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path(database): Path<String>,
) -> Result<StatusCode, ApiError> {
    let session = api.engine.session(&caller.user);
    blocking(move || session.drop_database(&database)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_collections(
    State(api): State<Arc<Api>>,
    caller: Caller,
    headers: HeaderMap,
    Path(database): Path<String>,
) -> Result<Response, ApiError> {
    let format = Format::from_headers(&headers)?;
    let session = api.engine.session(&caller.user);
    let paths = blocking(move || session.collections(&database)).await?;
    let xml = paths
        .iter()
        .map(|p| format!("<collection path=\"{}\"/>", escape(p)))
        .collect::<String>();
    Ok(answer(
        format,
        json_list(&paths),
        format!("<collections>{xml}</collections>"),
    ))
}

async fn list_collection(
    State(api): State<Arc<Api>>,
    caller: Caller,
    headers: HeaderMap,
    Path((database, path)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let format = Format::from_headers(&headers)?;
    let session = api.engine.session(&caller.user);
    let at = path.clone();
    let (all, resources) = blocking(move || {
        let resources = session.list(&database, &at)?;
        let all = session.collections(&database)?;
        Ok((all, resources))
    })
    .await?;
    let prefix = format!("{path}/");
    let children: Vec<String> = all
        .into_iter()
        .filter(|c| {
            c.strip_prefix(&prefix)
                .is_some_and(|rest| !rest.contains('/'))
        })
        .collect();
    let kind = |k: ResourceKind| match k {
        ResourceKind::Xml => "xml",
        ResourceKind::Binary => "binary",
    };
    let json = serde_json::json!({
        "path": path,
        "collections": children,
        "resources": resources.iter().map(|r| serde_json::json!({
            "name": r.name,
            "kind": kind(r.kind),
            "size": r.size,
            "created": timestamp(r.created),
            "changed": timestamp(r.changed),
        })).collect::<Vec<_>>(),
    });
    let mut xml = format!("<collection path=\"{}\">", escape(&path));
    for c in &children {
        xml.push_str(&format!("<collection path=\"{}\"/>", escape(c)));
    }
    for r in &resources {
        xml.push_str(&format!(
            "<resource name=\"{}\" kind=\"{}\" size=\"{}\" created=\"{}\" changed=\"{}\"/>",
            escape(&r.name),
            kind(r.kind),
            r.size,
            timestamp(r.created),
            timestamp(r.changed),
        ));
    }
    xml.push_str("</collection>");
    Ok(answer(format, json.to_string(), xml))
}

async fn create_collection(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path((database, path)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let session = api.engine.session(&caller.user);
    blocking(move || session.create_collection(&database, &path)).await?;
    Ok(StatusCode::CREATED)
}

async fn drop_collection(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path((database, path)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let session = api.engine.session(&caller.user);
    blocking(move || session.drop_collection(&database, &path)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn retrieve(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path((database, path)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let session = api.engine.session(&caller.user);
    let found = blocking(move || session.retrieve(&database, &path)).await?;
    Ok(match found {
        Resource::Xml(xml) => (
            [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
            Bytes::copy_from_slice(&xml),
        )
            .into_response(),
        Resource::Binary(data) => (
            [(header::CONTENT_TYPE, "application/octet-stream")],
            Bytes::from(data),
        )
            .into_response(),
    })
}

#[derive(Deserialize)]
struct StoreParams {
    mode: Option<String>,
}

/// Whether a `Content-Type` names XML: `application/xml`, `text/xml` or
/// any `+xml` type.
fn is_xml(headers: &HeaderMap) -> bool {
    let Some(value) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let media = value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    media == "application/xml" || media == "text/xml" || media.ends_with("+xml")
}

async fn store(
    State(api): State<Arc<Api>>,
    caller: Caller,
    headers: HeaderMap,
    Path((database, path)): Path<(String, String)>,
    Query(params): Query<StoreParams>,
    WholeBody(body): WholeBody,
) -> Result<StatusCode, ApiError> {
    let mode = match params.mode.as_deref() {
        None | Some("upsert") => StoreMode::Upsert,
        Some("create") => StoreMode::Create,
        Some("replace") => StoreMode::Replace,
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "unknown mode {other:?}; use create, replace or upsert"
            )));
        }
    };
    let xml = is_xml(&headers);
    let session = api.engine.session(&caller.user);
    let data = body.to_vec();
    blocking(move || {
        if xml {
            session.store_document(&database, &path, mode, data)
        } else {
            session.store_binary(&database, &path, mode, data)
        }
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_document(
    State(api): State<Arc<Api>>,
    caller: Caller,
    Path((database, path)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let session = api.engine.session(&caller.user);
    blocking(move || session.delete_document(&database, &path)).await?;
    Ok(StatusCode::NO_CONTENT)
}
