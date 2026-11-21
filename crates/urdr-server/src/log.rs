//! The server's request log (spec/protocol §4d, decision `server-log`):
//! an entry for every login attempt and every request of a Ratatoskr
//! session, kept in memory, the newest [`KEEP`] of them.
//!
//! The HTTP API's requests reach the same log through its
//! [`urdr_http_api::log::RequestLog`], as the Ratatoskr request that does
//! the same, with their method, route and status.
//!
//! A connection opens a [`Journal`] once its user has logged in. The
//! journal holds the requests still running; it writes each one to the
//! log when the request's last frame is queued, so the log needs no help
//! from the code that runs requests.
//!
//! When the server is configured with a log file, each entry is also
//! appended to it, one JSON object per line in the protocol's JSON
//! mapping, by a thread of its own so that no request waits on the disk.

use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write as _};
use std::net::IpAddr;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use urdr_http_api::log::{Record, RequestLog};

use urdr_protocol::Message;
use urdr_protocol::v1::{self, FrameType, ServerLogEntry, ServerLogOutcome};

/// Entries the log keeps; older ones are dropped.
pub const KEEP: usize = 10_000;

/// Bytes of a query's text the log keeps.
pub const QUERY_BYTES: usize = 4096;

/// The log itself, shared by every connection.
#[derive(Debug)]
pub struct ServerLog {
    keep: usize,
    inner: Mutex<Inner>,
    /// Entries on their way to the log file, if there is one.
    file: Option<Sender<ServerLogEntry>>,
}

#[derive(Debug, Default)]
struct Inner {
    entries: VecDeque<ServerLogEntry>,
    last_id: u64,
}

impl Default for ServerLog {
    fn default() -> Self {
        Self::new(KEEP)
    }
}

impl ServerLog {
    /// A log that keeps the newest `keep` entries.
    pub fn new(keep: usize) -> Self {
        Self {
            keep: keep.max(1),
            inner: Mutex::default(),
            file: None,
        }
    }

    /// A log that keeps the newest `keep` entries and also appends every
    /// entry to the file `path`, created if missing. The file is only
    /// appended to, so it can be rotated by copying and truncating it.
    ///
    /// # Errors
    /// The file cannot be opened for appending.
    pub fn with_file(keep: usize, path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let (tx, rx) = mpsc::channel();
        let shown = path.display().to_string();
        std::thread::Builder::new()
            .name("urdr-server-log".into())
            .spawn(move || write_lines(file, &rx, &shown))?;
        Ok(Self {
            file: Some(tx),
            ..Self::new(keep)
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // Every step leaves the log consistent, so a poisoned lock is
        // still usable.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds an entry, giving it the next id; returns the id.
    pub fn push(&self, mut entry: ServerLogEntry) -> u64 {
        let mut inner = self.lock();
        inner.last_id += 1;
        entry.id = inner.last_id;
        if let Some(file) = &self.file {
            // Sent under the lock, so the file keeps the log's order. If
            // the writer thread is gone, the entry stays in memory only.
            let _ = file.send(entry.clone());
        }
        inner.entries.push_back(entry);
        while inner.entries.len() > self.keep {
            inner.entries.pop_front();
        }
        inner.last_id
    }

    /// The entries newer than `after`: at most `limit` of them (0: no
    /// limit), the newest, in id order; and the newest entry's id.
    pub fn read(&self, after: u64, limit: u32) -> (Vec<ServerLogEntry>, u64) {
        let inner = self.lock();
        let newer = inner.entries.iter().filter(|e| e.id > after);
        let count = newer.clone().count();
        let skip = match limit {
            0 => 0,
            n => count.saturating_sub(n as usize),
        };
        (newer.skip(skip).cloned().collect(), inner.last_id)
    }
}

/// Appends the entries that arrive on `rx` to `file`, one JSON object per
/// line, until the log is dropped. A failure to write is reported once on
/// standard error, and again only after a write has succeeded.
fn write_lines(file: File, rx: &Receiver<ServerLogEntry>, path: &str) {
    let mut out = BufWriter::new(file);
    let mut failing = false;
    while let Ok(first) = rx.recv() {
        let mut result = line(&mut out, &first);
        // Write whatever else is waiting, then flush once.
        while let Ok(entry) = rx.try_recv() {
            result = result.and_then(|()| line(&mut out, &entry));
        }
        match result.and_then(|()| out.flush()) {
            Ok(()) => failing = false,
            Err(e) if !failing => {
                eprintln!("server log: cannot write {path}: {e}");
                failing = true;
            }
            Err(_) => {}
        }
    }
}

fn line(out: &mut impl io::Write, entry: &ServerLogEntry) -> io::Result<()> {
    serde_json::to_writer(&mut *out, entry)?;
    out.write_all(b"\n")
}

/// Milliseconds since the Unix epoch, now.
fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn micros(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The error as an entry keeps it: without its span or `fatal`.
fn without_span(e: &v1::Error) -> v1::Error {
    v1::Error {
        namespace_uri: e.namespace_uri.clone(),
        prefix: e.prefix.clone(),
        local_name: e.local_name.clone(),
        message: e.message.clone(),
        span: None,
        fatal: false,
    }
}

fn is_cancel(e: &v1::Error) -> bool {
    e.namespace_uri == "urn:urdr:errors" && e.local_name == "CANC0001"
}

/// The first `QUERY_BYTES` of a query, cut at a character boundary.
fn shorten(query: &str) -> String {
    if query.len() <= QUERY_BYTES {
        return query.to_owned();
    }
    let mut end = QUERY_BYTES;
    while !query.is_char_boundary(end) {
        end -= 1;
    }
    query[..end].to_owned()
}

/// A login attempt, written to the log as it ends.
#[derive(Debug)]
pub struct Login {
    log: Arc<ServerLog>,
    started: Instant,
    entry: ServerLogEntry,
}

impl Login {
    /// A login that starts now, from `address`, with `mechanism`.
    pub fn start(log: &Arc<ServerLog>, address: Option<IpAddr>, mechanism: &str) -> Self {
        Self {
            log: Arc::clone(log),
            started: Instant::now(),
            entry: ServerLogEntry {
                started_unix_millis: now_millis(),
                address: address.map(|a| a.to_string()).unwrap_or_default(),
                request: FrameType::AuthStart as i32,
                detail: mechanism.to_owned(),
                ..ServerLogEntry::default()
            },
        }
    }

    /// The name the client gave, once it is known.
    pub fn user(&mut self, user: &str) {
        user.clone_into(&mut self.entry.user);
    }

    /// The user logged in, with session `session`.
    pub fn succeeded(mut self, session: &str) {
        session.clone_into(&mut self.entry.session);
        self.entry.outcome = ServerLogOutcome::Ok as i32;
        self.write();
    }

    /// The login failed with `error`.
    pub fn failed(mut self, error: &v1::Error) {
        self.entry.outcome = ServerLogOutcome::Error as i32;
        self.entry.error = Some(without_span(error));
        self.write();
    }

    fn write(mut self) {
        self.entry.elapsed_micros = micros(self.started);
        self.log.push(self.entry);
    }
}

/// The requests of one logged-in session that are still running.
pub struct Journal {
    log: Arc<ServerLog>,
    session: String,
    user: String,
    address: String,
    running: Mutex<HashMap<u32, (Instant, ServerLogEntry)>>,
}

impl std::fmt::Debug for Journal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Journal")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl Journal {
    /// The journal of `user`'s session `session`, from `address`.
    pub fn new(log: &Arc<ServerLog>, session: &str, user: &str, address: Option<IpAddr>) -> Self {
        Self {
            log: Arc::clone(log),
            session: session.to_owned(),
            user: user.to_owned(),
            address: address.map(|a| a.to_string()).unwrap_or_default(),
            running: Mutex::default(),
        }
    }

    fn running(&self) -> MutexGuard<'_, HashMap<u32, (Instant, ServerLogEntry)>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes that request `rid` arrived with `message`.
    pub fn begin(&self, rid: u32, message: &Message) {
        let request = message.frame_type();
        let mut entry = ServerLogEntry {
            started_unix_millis: now_millis(),
            session: self.session.clone(),
            user: self.user.clone(),
            address: self.address.clone(),
            request: request as i32,
            ..ServerLogEntry::default()
        };
        describe(message, &mut entry);
        self.running().insert(rid, (Instant::now(), entry));
    }

    /// Writes request `rid` to the log if `message` is its last frame.
    pub fn sent(&self, rid: u32, message: &Message) {
        let (outcome, error, items) = match message {
            Message::ResultEnd(r) => (ServerLogOutcome::Ok, None, r.item_count),
            Message::ResourceDone(_)
            | Message::DatabaseCompacted(_)
            | Message::DatabaseBackedUp(_) => (ServerLogOutcome::Ok, None, 0),
            Message::Error(e) if is_cancel(e) => (ServerLogOutcome::Cancelled, None, 0),
            Message::Error(e) => (ServerLogOutcome::Error, Some(without_span(e)), 0),
            _ => return,
        };
        let Some((started, mut entry)) = self.running().remove(&rid) else {
            return;
        };
        // A ReadServerLog that succeeds is not logged, so a client that
        // polls does not fill the log; a refused one is.
        if entry.request == FrameType::ReadServerLog as i32 && outcome == ServerLogOutcome::Ok {
            return;
        }
        entry.outcome = outcome as i32;
        entry.error = error;
        entry.items = items;
        entry.elapsed_micros = micros(started);
        self.log.push(entry);
    }

    /// The connection closed: logs the requests still running.
    pub fn close(&self) {
        let mut running: Vec<_> = self.running().drain().collect();
        running.sort_by_key(|(rid, _)| *rid);
        for (_, (started, mut entry)) in running {
            entry.outcome = ServerLogOutcome::Disconnected as i32;
            entry.elapsed_micros = micros(started);
            self.log.push(entry);
        }
    }
}

/// The Ratatoskr request an HTTP API route does the same as.
fn http_request(method: &str, route: &str) -> FrameType {
    let collection = "/v1/databases/{database}/collections/{path}";
    let document = "/v1/databases/{database}/documents/{path}";
    match (method, route) {
        ("POST", "/v1/tokens") => FrameType::AuthStart,
        ("GET", "/v1/databases") => FrameType::ListDatabases,
        ("PUT", "/v1/databases/{database}") => FrameType::CreateDatabase,
        ("DELETE", "/v1/databases/{database}") => FrameType::DropDatabase,
        ("GET", "/v1/databases/{database}/collections") => FrameType::ListCollection,
        ("GET", r) if r == collection => FrameType::ListCollection,
        ("PUT", r) if r == collection => FrameType::CreateCollection,
        ("DELETE", r) if r == collection => FrameType::DropCollection,
        ("GET", r) if r == document => FrameType::RetrieveDocument,
        ("PUT", r) if r == document => FrameType::StoreDocument,
        ("DELETE", r) if r == document => FrameType::DeleteDocument,
        ("POST", "/v1/query") => FrameType::Execute,
        _ => FrameType::Unspecified,
    }
}

/// An HTTP API error code, such as `urdr:PERM0001`, as an error.
fn http_error(code: &str, message: &str) -> v1::Error {
    let (prefix, local_name) = code.split_once(':').unwrap_or(("", code));
    let namespace_uri = match prefix {
        "urdr" => urdr_engine::URDR_ERRORS,
        "err" => urdr_engine::W3C_ERRORS,
        _ => "",
    };
    v1::Error {
        namespace_uri: namespace_uri.to_owned(),
        prefix: prefix.to_owned(),
        local_name: local_name.to_owned(),
        message: message.to_owned(),
        span: None,
        fatal: false,
    }
}

impl RequestLog for ServerLog {
    fn record(&self, r: Record) {
        let request = http_request(&r.method, &r.route);
        let started = r
            .started
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        let outcome = match r.status {
            None => ServerLogOutcome::Disconnected,
            Some(200..=299) => ServerLogOutcome::Ok,
            Some(_) => ServerLogOutcome::Error,
        };
        let error = match (&r.error, r.status) {
            (Some((code, message)), Some(s)) if !(200..=299).contains(&s) => {
                Some(http_error(code, message))
            }
            _ => None,
        };
        let error = error.or_else(|| match (outcome, r.status) {
            // An answer axum made itself, such as a malformed path.
            (ServerLogOutcome::Error, Some(s)) => Some(http_error(
                "urdr:HTTP0001",
                &format!("the API answered with status {s}"),
            )),
            _ => None,
        });
        let detail = match request {
            FrameType::AuthStart => "HTTP Basic".to_owned(),
            _ => String::new(),
        };
        self.push(ServerLogEntry {
            started_unix_millis: started,
            user: r.user,
            address: r.address.map(|a| a.to_string()).unwrap_or_default(),
            request: request as i32,
            database: r.database,
            path: r.path,
            detail,
            query: shorten(&r.query),
            outcome: outcome as i32,
            elapsed_micros: u64::try_from(r.elapsed.as_micros()).unwrap_or(u64::MAX),
            items: r.items,
            error,
            http_route: format!("{} {}", r.method, r.route),
            http_status: r.status.map_or(0, u32::from),
            ..ServerLogEntry::default()
        });
    }
}

/// Fills in what `message` names: its database, path and, in words, the
/// rest.
fn describe(message: &Message, e: &mut ServerLogEntry) {
    let mut at = |database: &str, path: &str| {
        database.clone_into(&mut e.database);
        path.clone_into(&mut e.path);
    };
    let detail = match message {
        Message::Execute(m) => {
            at(&m.context_database, &m.context_path);
            e.query = shorten(&m.query);
            e.explain = m.explain;
            return;
        }
        Message::CreateDatabase(m) => return at(&m.name, ""),
        Message::DropDatabase(m) => return at(&m.name, ""),
        Message::CompactDatabase(m) => return at(&m.name, ""),
        Message::BackupDatabase(m) => return at(&m.name, ""),
        Message::CreateCollection(m) => return at(&m.database, &m.path),
        Message::DropCollection(m) => return at(&m.database, &m.path),
        Message::StoreDocument(m) => return at(&m.database, &m.path),
        Message::RetrieveDocument(m) => return at(&m.database, &m.path),
        Message::DeleteDocument(m) => return at(&m.database, &m.path),
        Message::ListCollection(m) => return at(&m.database, &m.path),
        Message::DeferValueIndex(m) => return at(&m.database, &m.collection),
        Message::BuildValueIndexes(m) => return at(&m.database, &m.collection),
        Message::ListIndexes(m) => return at(&m.database, &m.collection),
        Message::ListBackups(m) => return at(&m.database, ""),
        Message::CreateFullTextIndex(m) => {
            at(&m.database, &m.collection);
            m.name.clone()
        }
        Message::DropFullTextIndex(m) => {
            at(&m.database, &m.collection);
            m.name.clone()
        }
        Message::RestoreDatabase(m) => {
            at(&m.database, "");
            format!("{} as {}", m.id, m.name)
        }
        Message::DeleteBackup(m) => {
            at(&m.database, "");
            m.id.clone()
        }
        Message::Grant(m) => grant(&mut at, m.grant.as_ref(), holder(m.holder.as_ref()), "to"),
        Message::Revoke(m) => grant(
            &mut at,
            m.grant.as_ref(),
            match &m.holder {
                Some(v1::revoke::Holder::Role(r)) => format!("role {r}"),
                Some(v1::revoke::Holder::User(u)) => format!("user {u}"),
                None => String::new(),
            },
            "from",
        ),
        Message::CreateUser(m) => format!("user {}", m.name),
        Message::DropUser(m) => format!("user {}", m.name),
        Message::SetCredential(m) => format!("user {}", m.name),
        Message::CreateRole(m) => format!("role {}", m.name),
        Message::DropRole(m) => format!("role {}", m.name),
        Message::AddRole(m) => format!("role {} to user {}", m.role, m.user),
        Message::RemoveRole(m) => format!("role {} from user {}", m.role, m.user),
        _ => return,
    };
    e.detail = detail;
}

fn holder(h: Option<&v1::grant::Holder>) -> String {
    match h {
        Some(v1::grant::Holder::Role(r)) => format!("role {r}"),
        Some(v1::grant::Holder::User(u)) => format!("user {u}"),
        None => String::new(),
    }
}

fn grant(
    at: &mut impl FnMut(&str, &str),
    grant: Option<&v1::PermissionGrant>,
    holder: String,
    word: &str,
) -> String {
    let Some(g) = grant else {
        return holder;
    };
    at(&g.database, &g.collection);
    let privilege = v1::Privilege::try_from(g.privilege)
        .map(|p| {
            p.as_str_name()
                .trim_start_matches("PRIVILEGE_")
                .to_ascii_lowercase()
                .replace('_', "-")
        })
        .unwrap_or_default();
    format!("{privilege} {word} {holder}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(user: &str) -> ServerLogEntry {
        ServerLogEntry {
            user: user.into(),
            ..ServerLogEntry::default()
        }
    }

    #[test]
    fn keeps_the_newest_entries_in_id_order() {
        let log = ServerLog::new(3);
        for u in ["a", "b", "c", "d"] {
            log.push(entry(u));
        }
        let (all, last) = log.read(0, 0);
        assert_eq!(last, 4);
        let users: Vec<_> = all.iter().map(|e| (e.id, e.user.as_str())).collect();
        assert_eq!(users, [(2, "b"), (3, "c"), (4, "d")]);
        let (newest, _) = log.read(0, 2);
        assert_eq!(newest.iter().map(|e| e.id).collect::<Vec<_>>(), [3, 4]);
        let (after, _) = log.read(3, 0);
        assert_eq!(after.iter().map(|e| e.id).collect::<Vec<_>>(), [4]);
        assert!(log.read(9, 0).0.is_empty());
    }

    #[test]
    fn a_request_is_logged_when_its_last_frame_goes_out() {
        let log = Arc::new(ServerLog::default());
        let journal = Journal::new(&log, "s1", "editor", "192.0.2.7".parse().ok());
        let exec = Message::Execute(v1::Execute {
            query: "count(//book)".into(),
            context_database: "library".into(),
            context_path: "books/catalog.xml".into(),
            ..v1::Execute::default()
        });
        journal.begin(1, &exec);
        journal.begin(2, &Message::ReadServerLog(v1::ReadServerLog::default()));
        journal.begin(
            3,
            &Message::AddRole(v1::AddRole {
                user: "ada".into(),
                role: "editors".into(),
            }),
        );
        assert!(log.read(0, 0).0.is_empty());
        journal.sent(1, &Message::ResultChunk(v1::ResultChunk::default()));
        journal.sent(
            1,
            &Message::ResultEnd(v1::ResultEnd {
                item_count: 1,
                elapsed_micros: 5,
            }),
        );
        journal.sent(2, &Message::ResourceDone(v1::ResourceDone::default()));
        journal.close();
        // The ReadServerLog that succeeded is left out.
        let (all, _) = log.read(0, 0);
        assert_eq!(all.len(), 2);
        let q = &all[0];
        assert_eq!(q.request, FrameType::Execute as i32);
        assert_eq!(
            (q.database.as_str(), q.path.as_str()),
            ("library", "books/catalog.xml")
        );
        assert_eq!(q.query, "count(//book)");
        assert_eq!(q.items, 1);
        assert_eq!(q.outcome, ServerLogOutcome::Ok as i32);
        assert_eq!(
            (q.user.as_str(), q.address.as_str(), q.session.as_str()),
            ("editor", "192.0.2.7", "s1")
        );
        let r = &all[1];
        assert_eq!(r.detail, "role editors to user ada");
        assert_eq!(r.outcome, ServerLogOutcome::Disconnected as i32);
    }

    #[test]
    fn errors_and_cancels_end_a_request() {
        let log = Arc::new(ServerLog::default());
        let journal = Journal::new(&log, "s", "u", None);
        let drop = Message::DropDatabase(v1::DropDatabase { name: "x".into() });
        journal.begin(1, &drop);
        journal.begin(2, &drop);
        let error = |local: &str| v1::Error {
            namespace_uri: "urn:urdr:errors".into(),
            prefix: "urdr".into(),
            local_name: local.into(),
            message: "no".into(),
            span: Some(v1::SourceSpan::default()),
            fatal: false,
        };
        journal.sent(1, &Message::Error(error("PERM0001")));
        journal.sent(2, &Message::Error(error("CANC0001")));
        let (all, _) = log.read(0, 0);
        assert_eq!(all[0].outcome, ServerLogOutcome::Error as i32);
        let e = all[0].error.as_ref().expect("an error");
        assert_eq!(
            (e.local_name.as_str(), e.span.is_none()),
            ("PERM0001", true)
        );
        assert_eq!(all[1].outcome, ServerLogOutcome::Cancelled as i32);
        assert!(all[1].error.is_none());
    }

    #[test]
    fn every_http_route_but_one_has_a_ratatoskr_request() {
        for (method, route) in urdr_http_api::ROUTES {
            let request = http_request(method, route);
            let none = (*method, *route) == ("DELETE", "/v1/tokens/current");
            assert_eq!(request == FrameType::Unspecified, none, "{method} {route}");
        }
    }

    #[test]
    fn http_requests_are_logged_as_entries() {
        let log = ServerLog::default();
        let record = Record {
            started: UNIX_EPOCH + std::time::Duration::from_millis(7),
            elapsed: std::time::Duration::from_micros(30),
            address: "192.0.2.7".parse().ok(),
            user: "ada".into(),
            method: "POST".into(),
            route: "/v1/query".into(),
            database: String::new(),
            path: String::new(),
            query: "x".repeat(QUERY_BYTES + 10),
            items: 0,
            status: Some(403),
            error: Some(("urdr:PERM0001".into(), "no".into())),
        };
        log.record(record.clone());
        log.record(Record {
            status: None,
            error: None,
            ..record
        });
        let (all, _) = log.read(0, 0);
        let e = &all[0];
        assert_eq!(e.request, FrameType::Execute as i32);
        assert_eq!(
            (e.http_route.as_str(), e.http_status),
            ("POST /v1/query", 403)
        );
        assert_eq!((e.started_unix_millis, e.elapsed_micros), (7, 30));
        assert_eq!(e.query.len(), QUERY_BYTES);
        assert_eq!(e.outcome, ServerLogOutcome::Error as i32);
        let error = e.error.as_ref().expect("an error");
        assert_eq!(error.namespace_uri, "urn:urdr:errors");
        assert_eq!(error.local_name, "PERM0001");
        assert_eq!(all[1].outcome, ServerLogOutcome::Disconnected as i32);
        assert_eq!(all[1].http_status, 0);
    }

    #[test]
    fn entries_are_also_appended_to_the_file() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let path = dir.path().join("requests.jsonl");
        std::fs::write(&path, "an older line\n").expect("written");
        let log = ServerLog::with_file(KEEP, &path).expect("the file opens");
        log.push(entry("ada"));
        log.push(entry("bea"));
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let lines = loop {
            let text = std::fs::read_to_string(&path).expect("readable");
            if text.lines().count() == 3 || Instant::now() > deadline {
                break text;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let lines: Vec<&str> = lines.lines().collect();
        assert_eq!(lines[0], "an older line");
        let second: ServerLogEntry = serde_json::from_str(lines[2]).expect("an entry");
        assert_eq!((second.id, second.user.as_str()), (2, "bea"));
        assert!(lines[1].contains(r#""user":"ada""#), "{}", lines[1]);
    }

    #[test]
    fn long_queries_are_cut_at_a_character() {
        let q = "é".repeat(QUERY_BYTES);
        let s = shorten(&q);
        assert!(s.len() <= QUERY_BYTES && s.len() >= QUERY_BYTES - 1);
        assert!(q.starts_with(&s));
    }
}
