//! What the API tells the server's request log about each request
//! (spec/protocol §4d, decision `server-log`).
//!
//! The API does not keep a log itself. It hands one [`Record`] per request
//! to the [`RequestLog`] it was given; the server writes it to the same log
//! as its Ratatoskr requests. A request is recorded when its answer is
//! ready, or, if the client closes the connection first, when the request
//! is dropped. Requests for no route (`404`) or with the wrong method
//! (`405`) are not recorded.
//!
//! A record holds names, paths and a query's text, never a request or
//! answer body, a credential, a token or a variable's value.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use axum::extract::{FromRequestParts as _, MatchedPath, RawPathParams, Request, State};
use axum::middleware::Next;
use axum::response::Response;

use crate::Api;
use crate::auth::Peer;
use crate::error::ApiError;

/// One request to the API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// When it arrived.
    pub started: SystemTime,
    /// How long it took to answer.
    pub elapsed: Duration,
    /// The client's address, if known.
    pub address: Option<IpAddr>,
    /// The user it ran as; for a failed HTTP Basic login, the name given;
    /// empty when no name is known.
    pub user: String,
    /// The method, such as `GET`.
    pub method: String,
    /// The route as [`crate::ROUTES`] lists it, such as
    /// `/v1/databases/{database}/documents/{path}`.
    pub route: String,
    /// The `{database}` it named, or the database of a query's context
    /// document.
    pub database: String,
    /// The `{path}` it named, or the path of a query's context document.
    pub path: String,
    /// A query's whole text; the log keeps only its start.
    pub query: String,
    /// Items a query returned.
    pub items: u64,
    /// The answer's status; `None` if the connection closed first.
    pub status: Option<u16>,
    /// The error the answer carried: its code, such as `urdr:PERM0001`,
    /// and its message.
    pub error: Option<(String, String)>,
}

/// Where the API sends its records.
pub trait RequestLog: Send + Sync {
    /// Writes `record` to the log.
    fn record(&self, record: Record);
}

/// What the handlers learn about a request while it runs, for its record.
#[derive(Clone, Default)]
pub(crate) struct Note(Arc<Mutex<Noted>>);

#[derive(Default)]
struct Noted {
    user: String,
    context: Option<(String, String)>,
    query: String,
    items: u64,
}

impl Note {
    fn lock(&self) -> MutexGuard<'_, Noted> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The user the request runs as, or the name a login gave.
    pub(crate) fn user(&self, user: &str) {
        user.clone_into(&mut self.lock().user);
    }

    /// A query's text and context document.
    pub(crate) fn query(&self, query: &str, context: Option<(&str, &str)>) {
        let mut n = self.lock();
        query.clone_into(&mut n.query);
        n.context = context.map(|(d, p)| (d.to_owned(), p.to_owned()));
    }

    /// Items a query returned.
    pub(crate) fn items(&self, items: usize) {
        self.lock().items = items as u64;
    }
}

/// A request being answered: recorded when it is dropped, answered or not.
struct Pending {
    log: Arc<dyn RequestLog>,
    note: Note,
    clock: Instant,
    record: Option<Record>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        let noted = std::mem::take(&mut *self.note.lock());
        let Some(mut record) = self.record.take() else {
            return;
        };
        record.elapsed = self.clock.elapsed();
        record.user = noted.user;
        record.query = noted.query;
        record.items = noted.items;
        if let Some((database, path)) = noted.context {
            record.database = database;
            record.path = path;
        }
        self.log.record(record);
    }
}

/// Middleware on every route: records the request in the API's log.
pub(crate) async fn record(State(api): State<Arc<Api>>, request: Request, next: Next) -> Response {
    let Some(log) = api.log.clone() else {
        return next.run(request).await;
    };
    let (mut parts, body) = request.into_parts();
    let route = parts
        .extensions
        .get::<MatchedPath>()
        .map(|m| m.as_str().replace("{*path}", "{path}"))
        .unwrap_or_default();
    let (mut database, mut path) = (String::new(), String::new());
    if let Ok(params) = RawPathParams::from_request_parts(&mut parts, &()).await {
        for (name, value) in &params {
            match name {
                "database" => value.clone_into(&mut database),
                "path" => value.clone_into(&mut path),
                _ => {}
            }
        }
    }
    let note = Note::default();
    parts.extensions.insert(note.clone());
    let mut pending = Pending {
        log,
        note,
        clock: Instant::now(),
        record: Some(Record {
            started: SystemTime::now(),
            elapsed: Duration::ZERO,
            address: parts.extensions.get::<Peer>().map(|p| p.0),
            user: String::new(),
            method: parts.method.to_string(),
            route,
            database,
            path,
            query: String::new(),
            items: 0,
            status: None,
            error: None,
        }),
    };
    let response = next.run(Request::from_parts(parts, body)).await;
    if let Some(record) = &mut pending.record {
        record.status = Some(response.status().as_u16());
        record.error = response
            .extensions()
            .get::<ApiError>()
            .map(|e| (e.code.clone(), e.message.clone()));
    }
    drop(pending);
    response
}
