//! What the server's request log needs of each API request (decision
//! `http-scope`): who asked, from where, what the request named, how it
//! was answered and how long it took.
//!
//! [`HttpService::serve`](crate::HttpService::serve) puts a [`Note`] in
//! each request; the login and the handlers write in it what only they
//! know (the user, a query and its context, the items returned), and an
//! [`ApiError`](crate::error::ApiError) leaves its code on the response.
//! The rest comes from the method and path.

use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use axum::http::Extensions;
use urdr_protocol::v1::FrameType;

/// Bytes of a query's text a record keeps, as the server log keeps of a
/// Ratatoskr query.
pub const QUERY_BYTES: usize = 4096;

/// One API request as it was answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// When it arrived.
    pub started: SystemTime,
    /// How long it took until its answer's head was ready.
    pub elapsed: Duration,
    /// The client's address, when known.
    pub peer: Option<IpAddr>,
    /// The method, such as `POST`.
    pub method: String,
    /// The path, without the query string.
    pub path: String,
    /// The status code it was answered with.
    pub status: u16,
    /// The Ratatoskr request that does the same, such as
    /// [`FrameType::Execute`] for `POST /v1/query`; `Unspecified` for a
    /// path that is no route.
    pub request: FrameType,
    /// The user it logged in as, or the name a failed Basic login gave;
    /// empty without a login.
    pub user: String,
    /// The database it named, or that of a query's context document.
    pub database: String,
    /// The collection or document path it named, or that of a query's
    /// context document.
    pub resource: String,
    /// What else it named, for people: a stylesheet, a transaction.
    pub detail: String,
    /// A query's text, at most its first [`QUERY_BYTES`].
    pub query: String,
    /// The items a query returned.
    pub items: u64,
    /// The error it was answered with, as a prefixed code such as
    /// `urdr:RES0001` and a message.
    pub error: Option<(String, String)>,
}

/// What the login and the handlers learn of a request, for its [`Record`].
#[derive(Clone, Debug, Default)]
pub(crate) struct Note(Arc<Mutex<Noted>>);

#[derive(Debug, Default)]
struct Noted {
    user: String,
    target: Option<(String, String)>,
    detail: String,
    query: String,
    items: u64,
}

impl Note {
    fn lock(&self) -> MutexGuard<'_, Noted> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The request's note, if the request is being recorded.
    pub(crate) fn of(extensions: &Extensions) -> Option<&Self> {
        extensions.get::<Self>()
    }

    pub(crate) fn user(&self, user: &str) {
        user.clone_into(&mut self.lock().user);
    }

    /// The database and path the request named, where the URL does not
    /// say them.
    pub(crate) fn target(&self, database: &str, path: &str) {
        self.lock().target = Some((database.to_owned(), path.to_owned()));
    }

    pub(crate) fn detail(&self, detail: String) {
        self.lock().detail = detail;
    }

    pub(crate) fn query(&self, query: &str) {
        let mut end = query.len().min(QUERY_BYTES);
        while !query.is_char_boundary(end) {
            end -= 1;
        }
        self.lock().query = query[..end].to_owned();
    }

    pub(crate) fn items(&self, items: u64) {
        self.lock().items = items;
    }
}

/// The error an answer carries, left on the response for its record.
#[derive(Clone, Debug)]
pub(crate) struct Answered {
    pub(crate) code: String,
    pub(crate) message: String,
}

/// What a request was, before it is answered.
pub(crate) struct Started {
    pub(crate) at: SystemTime,
    pub(crate) clock: std::time::Instant,
    pub(crate) peer: Option<IpAddr>,
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) note: Note,
}

impl Started {
    /// The record of the request, answered with `status` and `error`.
    pub(crate) fn finish(self, status: u16, error: Option<Answered>) -> Record {
        let (request, mut database, mut resource, mut detail) = route(&self.method, &self.path);
        let noted = std::mem::take(&mut *self.note.lock());
        if let Some((d, p)) = noted.target {
            database = d;
            resource = p;
        }
        if !noted.detail.is_empty() {
            detail = noted.detail;
        }
        Record {
            started: self.at,
            elapsed: self.clock.elapsed(),
            peer: self.peer,
            method: self.method,
            path: self.path,
            status,
            request,
            user: noted.user,
            database,
            resource,
            detail,
            query: noted.query,
            items: noted.items,
            error: error.map(|e| (e.code, e.message)),
        }
    }
}

/// The Ratatoskr request a route does, with the database, path and
/// detail its URL names.
fn route(method: &str, path: &str) -> (FrameType, String, String, String) {
    let segments: Vec<String> = path
        .trim_start_matches('/')
        .split('/')
        .map(percent_decoded)
        .collect();
    let words: Vec<&str> = segments.iter().map(String::as_str).collect();
    let none = String::new;
    let (request, database, resource, detail) = match (method, words.as_slice()) {
        ("POST", ["v1", "tokens"]) => (FrameType::CreateToken, none(), none(), none()),
        ("DELETE", ["v1", "tokens", "current"]) => (FrameType::RevokeToken, none(), none(), none()),
        ("GET", ["v1", "databases"]) => (FrameType::ListDatabases, none(), none(), none()),
        (m, ["v1", "databases", db]) => {
            let request = match m {
                "PUT" => FrameType::CreateDatabase,
                "DELETE" => FrameType::DropDatabase,
                _ => FrameType::Unspecified,
            };
            (request, (*db).to_owned(), none(), none())
        }
        ("POST", ["v1", "databases", db, "transactions"]) => {
            (FrameType::Begin, (*db).to_owned(), none(), none())
        }
        ("GET", ["v1", "databases", db, "collections", rest @ ..]) => (
            FrameType::ListCollection,
            (*db).to_owned(),
            rest.join("/"),
            none(),
        ),
        (m, ["v1", "databases", db, "collections", rest @ ..]) if !rest.is_empty() => {
            let request = match m {
                "PUT" => FrameType::CreateCollection,
                "DELETE" => FrameType::DropCollection,
                _ => FrameType::Unspecified,
            };
            (request, (*db).to_owned(), rest.join("/"), none())
        }
        (m, ["v1", "databases", db, "documents", rest @ ..]) if !rest.is_empty() => {
            let request = match m {
                "GET" | "HEAD" => FrameType::RetrieveDocument,
                "PUT" => FrameType::StoreDocument,
                "DELETE" => FrameType::DeleteDocument,
                _ => FrameType::Unspecified,
            };
            (request, (*db).to_owned(), rest.join("/"), none())
        }
        ("POST", ["v1", "query"]) => (FrameType::Execute, none(), none(), none()),
        ("POST", ["v1", "transform"]) => (FrameType::Transform, none(), none(), none()),
        ("POST", ["v1", "validate"]) => (FrameType::Validate, none(), none(), none()),
        ("POST", ["v1", "transactions", id, "commit"]) => (
            FrameType::Commit,
            none(),
            none(),
            format!("transaction {id}"),
        ),
        ("DELETE", ["v1", "transactions", id]) => (
            FrameType::Rollback,
            none(),
            none(),
            format!("transaction {id}"),
        ),
        _ => (FrameType::Unspecified, none(), none(), none()),
    };
    (request, database, resource, detail)
}

/// `%XX` escapes decoded, as the router decodes path parameters; a
/// malformed escape or bytes that are not UTF-8 stay as they are.
fn percent_decoded(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            // Two hex digits make a byte.
            #[allow(clippy::cast_possible_truncation)]
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| segment.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_are_the_requests_they_match() {
        let r = |m: &str, p: &str| route(m, p);
        assert_eq!(
            r("POST", "/v1/query"),
            (
                FrameType::Execute,
                String::new(),
                String::new(),
                String::new()
            )
        );
        assert_eq!(
            r("PUT", "/v1/databases/dict/documents/haller/1%20a.xml"),
            (
                FrameType::StoreDocument,
                "dict".into(),
                "haller/1 a.xml".into(),
                String::new()
            )
        );
        assert_eq!(
            r("GET", "/v1/databases/dict/collections").0,
            FrameType::ListCollection
        );
        assert_eq!(r("DELETE", "/v1/databases/dict").0, FrameType::DropDatabase);
        assert_eq!(
            r("POST", "/v1/transactions/t1/commit"),
            (
                FrameType::Commit,
                String::new(),
                String::new(),
                "transaction t1".into()
            )
        );
        assert_eq!(r("GET", "/v1/nothing").0, FrameType::Unspecified);
        assert_eq!(r("PATCH", "/v1/databases/dict").0, FrameType::Unspecified);
    }

    #[test]
    fn escapes() {
        assert_eq!(percent_decoded("a%2Fb%C3%A9"), "a/bé");
        assert_eq!(percent_decoded("100%"), "100%");
        assert_eq!(percent_decoded("%zz"), "%zz");
        assert_eq!(percent_decoded("%FF"), "%FF");
    }

    #[test]
    fn queries_are_cut_at_a_character() {
        let note = Note::default();
        note.query(&"é".repeat(QUERY_BYTES));
        assert_eq!(note.lock().query.len(), QUERY_BYTES);
    }
}
