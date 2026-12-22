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
pub mod log;
mod query;
pub mod transform;
pub mod txn;
mod validate;

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use http_body_util::BodyExt as _;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tower::ServiceExt as _;
use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, ErrorCode, Resource, ResourceKind, StoreMode,
    Transaction, Version,
};

use crate::auth::{Caller, Peer, stored_key};
pub use crate::auth::{
    FREE_FAILURES, Logins, MAX_TOKENS_PER_USER, TOKEN_LIFETIME, Tokens, address_key,
};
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
    ("POST", "/v1/transform"),
    ("POST", "/v1/validate"),
    ("POST", "/v1/databases/{database}/transactions"),
    ("POST", "/v1/transactions/{id}/commit"),
    ("DELETE", "/v1/transactions/{id}"),
    ("GET", "/v1/health"),
];

/// The health check's path: it needs no login, and is neither logged nor
/// counted, since load balancers ask for it every few seconds.
pub const HEALTH_PATH: &str = "/v1/health";

/// The API's state: the engine, the users and the tokens handed out.
pub struct Api {
    engine: Engine,
    access: Arc<AccessControl>,
    fake_key: Arc<[u8]>,
    tokens: Arc<Tokens>,
    logins: Arc<Logins>,
    txns: txn::Txns,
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
    /// request body accepted, in bytes. `tokens` are the bearer tokens,
    /// shared with Ratatoskr's `TOKEN` login (decision `login-tokens`).
    pub fn new(
        engine: Engine,
        access: Arc<AccessControl>,
        fake_key: Vec<u8>,
        max_body: usize,
        tokens: Arc<Tokens>,
    ) -> Arc<Self> {
        Self::with_logins(engine, access, fake_key, max_body, tokens, Arc::default())
    }

    /// Like [`Api::new`], counting failed logins in `logins`, which the
    /// server shares with Ratatoskr's SCRAM logins, so that an address
    /// cannot go on guessing on the other port (security report M3).
    pub fn with_logins(
        engine: Engine,
        access: Arc<AccessControl>,
        fake_key: Vec<u8>,
        max_body: usize,
        tokens: Arc<Tokens>,
        logins: Arc<Logins>,
    ) -> Arc<Self> {
        Arc::new(Self {
            engine,
            access,
            fake_key: fake_key.into(),
            tokens,
            logins,
            txns: txn::Txns::default(),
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
            .route(&r(13), post(transform::run))
            .route(&r(14), post(validate::run))
            .route(&r(15), post(txn::begin))
            .route(&r(16), post(txn::commit))
            .route(&r(17), axum::routing::delete(txn::rollback))
            .route(&r(18), get(health))
            .fallback(not_found)
            .layer(axum::middleware::map_response(inert))
            .with_state(Arc::clone(self))
    }

    /// The API as a service that serves connections.
    pub fn service(self: &Arc<Self>) -> HttpService {
        HttpService(self.router(), None)
    }
}

/// How long a client has to send a request's head, counted from when the
/// server is ready for it. This also closes connections that stay idle
/// between requests for longer.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(30);

/// Longest pause allowed while a request body arrives.
pub const BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// Serves HTTP/1.1 connections with the API's routes.
#[derive(Clone)]
pub struct HttpService(Router, Option<Observer>);

/// Called once for every API request answered, with its [`log::Record`],
/// so the server can count it (decision `server-metrics`) and write it to
/// its request log (decision `http-scope`). Requests for [`Pages`] and
/// the health check are not passed on.
pub type Observer = Arc<dyn Fn(&log::Record) + Send + Sync>;

impl std::fmt::Debug for HttpService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("HttpService")
            .field(&self.0)
            .finish_non_exhaustive()
    }
}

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
    /// The service, calling `observer` as each API request is answered.
    #[must_use]
    pub fn observed(mut self, observer: Observer) -> Self {
        self.1 = Some(observer);
        self
    }

    /// Serves one HTTP/1.1 connection until it closes; `io` is usually
    /// the TLS stream and `peer` the client's address, which counts its
    /// failed logins. Requests for `pages` get their answers rather than
    /// the API's.
    pub async fn serve<I>(&self, io: I, peer: Option<IpAddr>, pages: Option<Arc<dyn Pages>>)
    where
        I: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let router = self.0.clone();
        let observer = self.1.clone();
        let service = hyper::service::service_fn(move |mut request: Request<_>| {
            let page = pages
                .as_deref()
                .and_then(|p| p.page(request.method().as_str(), request.uri().path()));
            if let Some(ip) = peer {
                request.extensions_mut().insert(Peer(ip));
            }
            let router = router.clone();
            let observer = observer.clone();
            async move {
                match page {
                    Some(page) => Ok(page.into_response()),
                    None => {
                        let path = request.uri().path().to_owned();
                        let started = (observer.is_some() && path != HEALTH_PATH).then(|| {
                            let note = log::Note::default();
                            request.extensions_mut().insert(note.clone());
                            log::Started {
                                at: std::time::SystemTime::now(),
                                clock: std::time::Instant::now(),
                                peer,
                                method: request.method().as_str().to_owned(),
                                path,
                                note,
                            }
                        });
                        let answer = router.oneshot(request).await;
                        if let (Some(observe), Some(started), Ok(response)) =
                            (&observer, started, &answer)
                        {
                            let error = response.extensions().get::<log::Answered>().cloned();
                            observe(&started.finish(response.status().as_u16(), error));
                        }
                        answer
                    }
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

/// Keeps a browser from running anything in an API answer. The API
/// shares its origin with Urðr Studio (`urdr serve --studio`), and stored
/// XML, a stylesheet's result or a query's raw output can hold XHTML with
/// scripts: opened in a tab that has Basic credentials cached, such a
/// script could act as that user. `nosniff` and a `sandbox` policy on every
/// answer stop that; an answer that already sets either keeps its own.
async fn inert(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers
        .entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(HeaderValue::from_static("nosniff"));
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static("sandbox"));
    response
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

/// Cancels its request when dropped. After the request's end that changes
/// nothing.
struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// [`blocking`] for a query or transformation: `f` gets a token that is
/// cancelled when nobody waits for the answer any more, because the
/// client closed the connection or the server stops. It would otherwise
/// run on until its time limit, and hold a stopping server up.
async fn cancellable<T, F>(f: F) -> Result<T, ApiError>
where
    T: Send + 'static,
    F: FnOnce(&CancelToken) -> Result<T, EngineError> + Send + 'static,
{
    let cancel = CancelOnDrop(CancelToken::new());
    let token = cancel.0.clone();
    blocking(move || f(&token)).await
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

/// `GET /v1/health`: the server is up and answering (decision
/// `http-scope`). It needs no login and says nothing else, not even the
/// server's version, so it tells someone who reaches the port nothing
/// they could use.
async fn health() -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        r#"{"status":"ok"}"#,
    )
        .into_response()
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
    let token = api
        .tokens
        .issue(&caller.user, key)
        .map_err(|_| ApiError::internal("no random token"))?;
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
    let step = api.txns.step(&caller.user, &headers, Some(&database))?;
    let session = api.engine.session(&caller.user);
    let paths = blocking(move || match step {
        // As the transaction sees the database (decision `xml-export`).
        Some((id, open)) => open.run(&id, Transaction::collections),
        None => session.collections(&database),
    })
    .await?;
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
    let step = api.txns.step(&caller.user, &headers, Some(&database))?;
    let session = api.engine.session(&caller.user);
    let at = path.clone();
    let (all, resources) = blocking(move || match step {
        // As the transaction sees the collection (decision `xml-export`).
        Some((id, open)) => open.run(&id, |txn| {
            let resources = txn.list(&at)?;
            Ok((txn.collections()?, resources))
        }),
        None => {
            let resources = session.list(&database, &at)?;
            let all = session.collections(&database)?;
            Ok((all, resources))
        }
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
            "version": r.version.as_str(),
        })).collect::<Vec<_>>(),
    });
    let mut xml = format!("<collection path=\"{}\">", escape(&path));
    for c in &children {
        xml.push_str(&format!("<collection path=\"{}\"/>", escape(c)));
    }
    for r in &resources {
        xml.push_str(&format!(
            "<resource name=\"{}\" kind=\"{}\" size=\"{}\" created=\"{}\" changed=\"{}\" version=\"{}\"/>",
            escape(&r.name),
            kind(r.kind),
            r.size,
            timestamp(r.created),
            timestamp(r.changed),
            escape(r.version.as_str()),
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
    headers: HeaderMap,
    Path((database, path)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let step = api.txns.step(&caller.user, &headers, Some(&database))?;
    let session = api.engine.session(&caller.user);
    let (found, version) = blocking(move || match step {
        Some((id, open)) => open.run(&id, |txn| txn.retrieve_versioned(&path)),
        None => session.retrieve_versioned(&database, &path),
    })
    .await?;
    let etag = etag(&version)?;
    Ok(match found {
        Resource::Xml(xml) => (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/xml; charset=utf-8"),
                ),
                (header::ETAG, etag),
            ],
            Bytes::copy_from_slice(&xml),
        )
            .into_response(),
        Resource::Binary(data) => (
            [
                (
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/octet-stream"),
                ),
                (header::ETAG, etag),
            ],
            Bytes::from(data),
        )
            .into_response(),
    })
}

/// A version as a strong entity tag: the token in double quotes.
fn etag(version: &Version) -> Result<HeaderValue, ApiError> {
    HeaderValue::from_str(&format!("\"{version}\""))
        .map_err(|_| ApiError::internal("a version is not a valid entity tag"))
}

/// What a request's `If-Match` and `If-None-Match` headers ask for
/// (RFC 9110 §13.1; decision `conditional-store`).
#[derive(Debug, PartialEq, Eq)]
enum Precondition {
    /// Neither header.
    None,
    /// `If-Match: "tag"`: only if the resource is at this version.
    Version(Version),
    /// `If-Match: *`: only if the resource exists.
    Exists,
    /// `If-None-Match: *`: only if it does not exist.
    Absent,
}

/// Reads the precondition headers. One entity tag or `*` is accepted;
/// a list, a weak tag (never equal under the strong comparison `If-Match`
/// uses) and `If-None-Match` with a tag are refused with `400` rather than
/// ignored, so a client never believes a save was guarded when it was not.
fn precondition(headers: &HeaderMap) -> Result<Precondition, ApiError> {
    let text = |name: header::HeaderName| -> Result<Option<String>, ApiError> {
        let mut values = headers.get_all(&name).iter();
        let Some(value) = values.next() else {
            return Ok(None);
        };
        if values.next().is_some() {
            return Err(ApiError::bad_request(format!(
                "{name} may be given once, with one entity tag or *"
            )));
        }
        let value = value
            .to_str()
            .map_err(|_| ApiError::bad_request(format!("{name} is not ASCII")))?;
        Ok(Some(value.trim().to_owned()))
    };
    let if_match = text(header::IF_MATCH)?;
    let if_none_match = text(header::IF_NONE_MATCH)?;
    match (if_match, if_none_match) {
        (None, None) => Ok(Precondition::None),
        (Some(_), Some(_)) => Err(ApiError::bad_request(
            "give If-Match or If-None-Match, not both",
        )),
        (None, Some(v)) if v == "*" => Ok(Precondition::Absent),
        (None, Some(_)) => Err(ApiError::bad_request(
            "If-None-Match takes only * here: store only if the resource does not exist",
        )),
        (Some(v), None) if v == "*" => Ok(Precondition::Exists),
        (Some(v), None) => {
            let tag = v
                .strip_prefix('"')
                .and_then(|t| t.strip_suffix('"'))
                .filter(|t| !t.is_empty() && !t.contains('"') && !t.contains(','))
                .ok_or_else(|| {
                    ApiError::bad_request(format!(
                        "If-Match must be one strong entity tag, as ETag gave it, or *; got {v:?}"
                    ))
                })?;
            Ok(Precondition::Version(Version::new(tag)))
        }
    }
}

/// A failed `*` precondition: `412` with `urdr:RES0004`, as for a tag.
fn failed_precondition(e: EngineError, code: ErrorCode) -> EngineError {
    if e.code == code {
        EngineError::new(ErrorCode::RES0004, e.message)
    } else {
        e
    }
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
) -> Result<Response, ApiError> {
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
    let precondition = precondition(&headers)?;
    // `*` preconditions are store modes; the error they fail with becomes
    // the `412` a precondition fails with. They cannot be combined with a
    // mode that asks the opposite.
    let (mode, star) = match (&precondition, mode) {
        (Precondition::Exists, StoreMode::Create) | (Precondition::Absent, StoreMode::Replace) => {
            return Err(ApiError::bad_request(
                "this precondition contradicts the mode: nothing could be stored",
            ));
        }
        (Precondition::Exists, _) => (StoreMode::Replace, Some(ErrorCode::RES0001)),
        (Precondition::Absent, _) => (StoreMode::Create, Some(ErrorCode::RES0002)),
        (_, mode) => (mode, None),
    };
    let expected = match precondition {
        Precondition::Version(v) => Some(v),
        _ => None,
    };
    let xml = is_xml(&headers);
    let step = api.txns.step(&caller.user, &headers, Some(&database))?;
    let session = api.engine.session(&caller.user);
    let data = body.to_vec();
    let version = blocking(move || {
        let stored = match step {
            Some((id, open)) if xml => open.run(&id, |txn| {
                txn.store_document_if(&path, mode, data, expected.as_ref())
            }),
            Some((id, open)) => open.run(&id, |txn| {
                txn.store_binary_if(&path, mode, data, expected.as_ref())
            }),
            None if xml => {
                session.store_document_if(&database, &path, mode, data, expected.as_ref())
            }
            None => session.store_binary_if(&database, &path, mode, data, expected.as_ref()),
        };
        stored.map_err(|e| match star {
            Some(code) => failed_precondition(e, code),
            None => e,
        })
    })
    .await?;
    Ok((StatusCode::NO_CONTENT, [(header::ETAG, etag(&version)?)]).into_response())
}

async fn delete_document(
    State(api): State<Arc<Api>>,
    caller: Caller,
    headers: HeaderMap,
    Path((database, path)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let expected = match precondition(&headers)? {
        Precondition::None | Precondition::Exists => None,
        Precondition::Version(v) => Some(v),
        Precondition::Absent => {
            return Err(ApiError::bad_request(
                "If-None-Match: * cannot hold for a delete: there would be nothing to delete",
            ));
        }
    };
    let step = api.txns.step(&caller.user, &headers, Some(&database))?;
    let session = api.engine.session(&caller.user);
    blocking(move || match step {
        Some((id, open)) => open.run(&id, |txn| txn.delete_document_if(&path, expected.as_ref())),
        None => session.delete_document_if(&database, &path, expected.as_ref()),
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
