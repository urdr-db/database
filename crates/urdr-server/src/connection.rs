//! One Ratatoskr connection: handshake, SCRAM login, then requests.
//!
//! The reader (this task) decodes frames and dispatches requests; a writer
//! task owns the socket's write half and sends frames from a bounded
//! queue. Each query or resource request runs on its own task, so many
//! requests can be in flight on one connection. Because the queue is
//! bounded, a client that stops reading slows its own result streams down
//! instead of making the server buffer without limit (back-pressure).

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::mpsc;
use urdr_engine::{
    CancelToken, DocumentRef, EngineError, ErrorCode, Executed, FullTextSpec, QueryRequest,
    Resource, StoreMode, TransformRequest, Value, Version,
};
use urdr_protocol::v1::{self, FrameType};
use urdr_protocol::{
    BINARY_STORE_MINOR, DEFAULT_MAX_FRAME_SIZE, Frame, HANDSHAKE_MAX_FRAME_SIZE,
    LIST_IN_TRANSACTION_MINOR, Message, PROTOCOL_VERSION, ProtocolError, TOKENS_MINOR,
    TRANSFORM_MESSAGES_MINOR,
};
use urdr_security::access::{ADMIN_ROLE, AccessControl, Action};
use urdr_security::scram::{self, ChannelBinding, SCRAM_SHA_256, SCRAM_SHA_256_PLUS, ScramServer};

use crate::admin;
use crate::backend::{Backend, TxnHandle};
use crate::log::{Journal, Login, ServerLog};

/// Default of [`Limits::max_connections`].
pub const DEFAULT_MAX_CONNECTIONS: usize = 512;
/// Default of [`Limits::max_connections_per_address`].
pub const DEFAULT_MAX_CONNECTIONS_PER_ADDRESS: usize = 64;
/// Default of [`Limits::max_requests`].
pub const DEFAULT_MAX_REQUESTS: usize = 64;
/// Default of [`Limits::max_upload_buffer`].
pub const DEFAULT_MAX_UPLOAD_BUFFER: usize = 512 << 20;
/// Default of [`Limits::upload_timeout`].
pub const DEFAULT_UPLOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// Server limits that apply to every connection. For the counts and
/// sizes below, 0 means no limit.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Largest frame payload the server accepts (announced in `Welcome`)
    /// once the client has logged in; until then 64 KiB.
    pub max_frame_size: u32,
    /// Largest document accepted by `StoreDocument`, in bytes.
    pub max_document_size: usize,
    /// Time allowed from connect to `Ready`.
    pub handshake_timeout: Duration,
    /// Target payload size of result and document frames.
    pub chunk_size: usize,
    /// Frames queued for the writer before senders wait.
    pub write_queue: usize,
    /// Most connections open at once, on all transports together
    /// (security report M2). One more is closed before its TLS handshake.
    pub max_connections: usize,
    /// Most connections open at once from one address, an IPv6 address
    /// counting by its `/64`.
    pub max_connections_per_address: usize,
    /// Most requests in flight on one connection; one more fails with
    /// `urdr:LIMT0003` and the connection stays open.
    pub max_requests: usize,
    /// Most bytes one connection's unfinished uploads (`StoreDocument`,
    /// `Validate` and `DescribeSchema` sent in pieces) hold together
    /// (security report M1); the piece that would go over fails its
    /// upload with `urdr:LIMT0004`.
    pub max_upload_buffer: usize,
    /// Longest an unfinished upload may wait for its next piece before it
    /// is dropped with `urdr:TIME0002`; zero for no limit.
    pub upload_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_frame_size: DEFAULT_MAX_FRAME_SIZE,
            max_document_size: 512 << 20,
            handshake_timeout: Duration::from_secs(30),
            chunk_size: 256 << 10,
            write_queue: 32,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            max_connections_per_address: DEFAULT_MAX_CONNECTIONS_PER_ADDRESS,
            max_requests: DEFAULT_MAX_REQUESTS,
            max_upload_buffer: DEFAULT_MAX_UPLOAD_BUFFER,
            upload_timeout: DEFAULT_UPLOAD_TIMEOUT,
        }
    }
}

/// State shared by all connections of a server.
pub struct Shared<B> {
    /// The engine.
    pub backend: Arc<B>,
    /// Users, roles and grants; the same one the engine checks.
    pub users: Arc<AccessControl>,
    /// Secret for unknown users' fake SCRAM salts.
    pub login_secret: Vec<u8>,
    /// Limits.
    pub limits: Limits,
    /// The HTTP API, answered on every path but the WebSocket one
    /// (decision 75); `None` answers those with `404`.
    pub http: Option<urdr_http_api::HttpService>,
    /// Login tokens, for `CreateToken`, `RevokeToken` and the `TOKEN`
    /// login; the same store as the HTTP API's bearer tokens (decision
    /// `login-tokens`).
    pub tokens: Arc<urdr_http_api::Tokens>,
    /// Failed password logins by address, and the wait they impose; the
    /// same counts as the HTTP API's (security report M3).
    pub logins: Arc<urdr_http_api::Logins>,
    /// What browsers may do: the origins that may open a WebSocket, and
    /// Studio's files if the server serves them.
    pub web: crate::web::Web,
    /// The request log that `ReadServerLog` reads (spec/protocol §4d).
    pub log: Arc<ServerLog>,
}

impl<B> std::fmt::Debug for Shared<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

const SERVER_NAME: &str = "urdr";
/// The login with a token from `CreateToken` or the HTTP API (spec/protocol
/// §3, decision `login-tokens`).
const TOKEN_MECHANISM: &str = "TOKEN";

/// A user's `StoredKey` now: what a token is bound to.
fn stored_key(users: &AccessControl, user: &str) -> Option<[u8; 32]> {
    users.credential(user).map(|c| *c.stored_key())
}
const LANGUAGES: &[&str] = &["XQ31", "XP31", "XQUF30", "XQFT30"];

/// A fatal problem that ends the connection.
///
/// Boxed: it travels in every `Result` of the read loop, and the error
/// message is large compared with the `Ok` values.
struct Fatal {
    error: Box<v1::Error>,
    reason: v1::GoodbyeReason,
}

fn urdr_error(local_name: &str, message: impl Into<String>, fatal: bool) -> v1::Error {
    v1::Error {
        namespace_uri: urdr_engine::URDR_ERRORS.into(),
        prefix: "urdr".into(),
        local_name: local_name.into(),
        message: message.into(),
        span: None,
        fatal,
    }
}

fn protocol_fatal(local_name: &str, message: impl Into<String>) -> Fatal {
    Fatal {
        error: Box::new(urdr_error(local_name, message, true)),
        reason: v1::GoodbyeReason::ProtocolError,
    }
}

fn auth_fatal(local_name: &str) -> Fatal {
    Fatal {
        error: Box::new(urdr_error(local_name, "authentication failed", true)),
        reason: v1::GoodbyeReason::Normal,
    }
}

fn engine_error(e: &EngineError) -> v1::Error {
    query_error(e, None)
}

/// An engine error for a query, with its span turned into lines and
/// columns of `query` (columns count code points, both start at 1).
fn query_error(e: &EngineError, query: Option<&str>) -> v1::Error {
    let span = match (e.span, query) {
        (Some((start, end)), Some(q)) => {
            let (start_line, start_column) = line_column(q, start as usize);
            let (end_line, end_column) = line_column(q, end as usize);
            Some(v1::SourceSpan {
                module_uri: String::new(),
                start_line,
                start_column,
                end_line,
                end_column,
            })
        }
        _ => None,
    };
    v1::Error {
        namespace_uri: e.code.namespace_uri.into(),
        prefix: e.code.prefix.into(),
        local_name: e.code.local_name.into(),
        message: e.message.clone(),
        span,
        fatal: false,
    }
}

/// Line and column (from 1, columns in code points) of a byte offset.
fn line_column(text: &str, offset: usize) -> (u32, u32) {
    let mut line = 1u32;
    let mut column = 1u32;
    for (i, c) in text.char_indices() {
        if i >= offset {
            break;
        }
        if c == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

impl From<ProtocolError> for Fatal {
    fn from(e: ProtocolError) -> Self {
        protocol_fatal(e.code(), e.to_string())
    }
}

/// Reads whole frames from the read half of the connection.
struct FrameReader<R> {
    inner: R,
    buf: Vec<u8>,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    /// The next frame, or `None` at a clean end of stream.
    async fn next(&mut self, max: u32) -> Result<Option<Frame>, Fatal> {
        loop {
            if let Some((frame, used)) = Frame::decode(&self.buf, max)? {
                self.buf.drain(..used);
                return Ok(Some(frame));
            }
            let mut chunk = [0u8; 16 << 10];
            let n = self
                .inner
                .read(&mut chunk)
                .await
                .map_err(|e| protocol_fatal("PROT0002", format!("read failed: {e}")))?;
            if n == 0 {
                return if self.buf.is_empty() {
                    Ok(None)
                } else {
                    Err(protocol_fatal("PROT0002", "connection closed mid-frame"))
                };
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }
}

/// Sends frames to the writer task, and writes each request to the
/// server log as its last frame goes out.
#[derive(Clone)]
struct Outbox {
    tx: mpsc::Sender<Frame>,
    /// The session's journal, from login on.
    journal: Arc<OnceLock<Journal>>,
}

impl Outbox {
    /// Queues a frame; false if the connection is gone.
    async fn send(&self, request_id: u32, message: Message) -> bool {
        self.note(request_id, &message);
        self.tx.send(Frame::new(request_id, message)).await.is_ok()
    }

    /// Like [`Outbox::send`], from a blocking thread.
    fn blocking_send(&self, request_id: u32, message: Message) -> bool {
        self.note(request_id, &message);
        self.tx
            .blocking_send(Frame::new(request_id, message))
            .is_ok()
    }

    /// Like [`Outbox::send`], for a frame that ends no logged request: the
    /// answer to a request id already in use.
    async fn send_unlogged(&self, request_id: u32, message: Message) -> bool {
        self.tx.send(Frame::new(request_id, message)).await.is_ok()
    }

    fn note(&self, request_id: u32, message: &Message) {
        if request_id != 0
            && let Some(journal) = self.journal.get()
        {
            journal.sent(request_id, message);
        }
    }
}

async fn write_frames<W: AsyncWrite + Unpin>(
    mut writer: W,
    mut rx: mpsc::Receiver<Frame>,
    peer_max: Arc<AtomicU32>,
) -> W {
    let mut buf = Vec::new();
    while let Some(frame) = rx.recv().await {
        buf.clear();
        // Senders size pieces to the peer's limit, so encoding fails only on
        // a bug; dropping the connection is then the safe response.
        if frame
            .encode(&mut buf, peer_max.load(Ordering::Relaxed))
            .is_err()
        {
            break;
        }
        if writer.write_all(&buf).await.is_err() {
            return writer;
        }
        // Flush only when nothing else is queued, so bursts share a write.
        if rx.is_empty() && writer.flush().await.is_err() {
            return writer;
        }
    }
    let _ = writer.shutdown().await;
    writer
}

/// A request in flight.
struct InFlight {
    cancel: CancelToken,
    /// Set while a document upload is still receiving pieces.
    upload: Option<Upload>,
}

struct Upload {
    database: String,
    path: String,
    /// What to do with the document once it is all here.
    then: Then,
    data: Vec<u8>,
    /// The version the document must be at, if any.
    expected: Option<Version>,
    /// The open transaction the store is a step of; 0 for none. A store
    /// sent in pieces joins it when its last piece arrives.
    transaction: u64,
    started: Instant,
    /// When its latest piece arrived.
    last: Instant,
}

/// What an upload is for.
enum Then {
    /// `StoreDocument`, in this mode; `true` for a binary resource
    /// (protocol 1.6).
    Store(StoreMode, bool),
    /// `Validate`, against this schema (empty: the one the document names);
    /// `true` when the user agreed to plain `http:` downloads (1.8).
    Validate(String, bool),
    /// `DescribeSchema`, of this schema (empty: the one the document
    /// names), and the same agreement.
    Describe(String, bool),
}

type Requests = Arc<Mutex<HashMap<u32, InFlight>>>;

fn lock(requests: &Requests) -> std::sync::MutexGuard<'_, HashMap<u32, InFlight>> {
    // Request bookkeeping stays consistent at every step, so a poisoned
    // lock is still usable.
    requests.lock().unwrap_or_else(|e| e.into_inner())
}

/// Cancels the requests in flight on a connection when dropped: when the
/// connection ends, and when the server stops, which drops its task
/// wherever that is. A stopping server waits for the queries that run, so
/// without the latter a long one held it up until its time limit.
struct CancelAll(Requests);

impl Drop for CancelAll {
    fn drop(&mut self) {
        for r in lock(&self.0).values() {
            r.cancel.cancel();
        }
    }
}

/// Serves one connection until it closes.
///
/// `binding` is the TLS channel binding of the connection, or
/// [`ChannelBinding::None`] when there is none (plaintext or WebSocket);
/// `peer` is the client's address, for the server log.
pub async fn serve_connection<S, B>(
    stream: S,
    binding: ChannelBinding,
    peer: Option<IpAddr>,
    shared: Arc<Shared<B>>,
) where
    S: AsyncRead + AsyncWrite + Send + 'static,
    B: Backend,
{
    // Pinned, so the halves can be joined again to linger.
    let (read_half, write_half) = tokio::io::split(Box::pin(stream));
    if let Some((read_half, write_half)) =
        serve_halves(read_half, write_half, binding, peer, shared, None).await
        && read_half.is_pair_of(&write_half)
    {
        linger(&mut read_half.unsplit(write_half)).await;
    }
}

/// Longest the server waits for the client's side to close; see [`linger`].
const LINGER_TIME: Duration = Duration::from_secs(2);

/// Most bytes the server reads and discards while it lingers.
const LINGER_BYTES: usize = 4 << 20;

/// Closes a connection the server has finished with: shuts down the
/// sending side, then reads and discards what the client still sends,
/// until it closes its side, for at most [`LINGER_TIME`] and
/// [`LINGER_BYTES`].
///
/// A socket closed with unread data answers with a reset, which can
/// reach the client before the server's last frames do (Windows does so
/// as soon as the client is still sending). After a fatal error, such as
/// a frame over the size limit, the client would then see a broken
/// connection instead of the error. Reading until the client is done
/// lets the error and `Goodbye` arrive first.
pub(crate) async fn linger<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S) {
    let drain = async {
        let _ = stream.shutdown().await;
        let mut buf = vec![0u8; 16 << 10];
        let mut total = 0;
        while total < LINGER_BYTES {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => total += n,
            }
        }
    };
    let _ = tokio::time::timeout(LINGER_TIME, drain).await;
}

/// Like [`serve_connection`], with the two directions of the connection
/// given separately. The reader yields the client's frames as bytes; a
/// read error is a malformed stream (`urdr:PROT0002`). The writer receives
/// whole frames, one `write_all` each, and is flushed when the queue runs
/// empty. Returns both halves once the session is over, so that the
/// caller can [`linger`]; `None` if the writer task failed. `logged_in`,
/// if given, is set once the client has logged in.
pub(crate) async fn serve_halves<R, W, B>(
    read_half: R,
    write_half: W,
    binding: ChannelBinding,
    peer: Option<IpAddr>,
    shared: Arc<Shared<B>>,
    logged_in: Option<Arc<AtomicBool>>,
) -> Option<(R, W)>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send + 'static,
    B: Backend,
{
    let peer_max = Arc::new(AtomicU32::new(HANDSHAKE_MAX_FRAME_SIZE));
    let (tx, rx) = mpsc::channel(shared.limits.write_queue.max(1));
    let writer = tokio::spawn(write_frames(write_half, rx, Arc::clone(&peer_max)));
    let out = Outbox {
        tx,
        journal: Arc::default(),
    };
    let mut reader = FrameReader {
        inner: read_half,
        buf: Vec::new(),
    };
    let requests: Requests = Arc::default();
    let cancel_all = CancelAll(Arc::clone(&requests));

    let result = run(
        &mut reader,
        &out,
        &binding,
        peer,
        &shared,
        &peer_max,
        &requests,
        logged_in.as_deref(),
    )
    .await;
    if let Err(fatal) = result {
        out.send(0, Message::Error(*fatal.error)).await;
        out.send(
            0,
            Message::Goodbye(v1::Goodbye {
                reason: fatal.reason as i32,
                message: String::new(),
            }),
        )
        .await;
    }
    drop(cancel_all);
    if let Some(journal) = out.journal.get() {
        journal.close();
    }
    drop(out);
    let write_half = writer.await.ok()?;
    Some((reader.inner, write_half))
}

#[allow(clippy::too_many_arguments)]
async fn run<R: AsyncRead + Unpin, B: Backend>(
    reader: &mut FrameReader<R>,
    out: &Outbox,
    binding: &ChannelBinding,
    peer: Option<IpAddr>,
    shared: &Arc<Shared<B>>,
    peer_max: &Arc<AtomicU32>,
    requests: &Requests,
    logged_in: Option<&AtomicBool>,
) -> Result<(), Fatal> {
    let handshake = handshake(reader, out, binding, peer, shared, peer_max);
    let (user, session, minor, login_key) =
        match tokio::time::timeout(shared.limits.handshake_timeout, handshake).await {
            Ok(Ok(Some(login))) => login,
            Ok(Ok(None)) => return Ok(()),
            Ok(Err(fatal)) => return Err(fatal),
            Err(_) => {
                return Err(Fatal {
                    error: Box::new(urdr_error("TIME0001", "handshake took too long", true)),
                    reason: v1::GoodbyeReason::IdleTimeout,
                });
            }
        };
    if let Some(flag) = logged_in {
        flag.store(true, Ordering::Release);
    }
    let _ = out
        .journal
        .set(Journal::new(&shared.log, &session, &user, peer));
    let ctx = RequestContext {
        user: Arc::from(user.as_str()),
        users: Arc::clone(&shared.users),
        log: Arc::clone(&shared.log),
        backend: Arc::clone(&shared.backend),
        out: out.clone(),
        peer_max: Arc::clone(peer_max),
        requests: Arc::clone(requests),
        chunk_size: shared.limits.chunk_size,
        minor,
        tokens: Arc::clone(&shared.tokens),
        login_key,
        dropped: Arc::default(),
    };
    // The connection's open transactions; dropped, and so rolled back,
    // when the connection ends (spec/protocol §4e).
    let txns: Txns = Arc::default();
    // Unfinished uploads are checked for stalls a few times per timeout.
    let mut sweep = (!shared.limits.upload_timeout.is_zero()).then(|| {
        let every = (shared.limits.upload_timeout / 4)
            .clamp(Duration::from_millis(10), Duration::from_secs(5));
        let mut sweep = tokio::time::interval(every);
        sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        sweep
    });
    loop {
        let tick = async {
            match &mut sweep {
                Some(sweep) => {
                    sweep.tick().await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            // Reading a frame can be cancelled between reads without
            // losing bytes: what was read stays in the reader's buffer.
            frame = reader.next(shared.limits.max_frame_size) => {
                let Some(frame) = frame? else { break };
                if !dispatch(frame, &ctx, &shared.limits, &txns).await? {
                    break;
                }
            }
            () = tick => drop_stalled_uploads(&ctx, &shared.limits).await,
        }
    }
    Ok(())
}

/// Runs the handshake and login; returns the user name, the session id,
/// the negotiated minor version and the user's `StoredKey` at login, or
/// `None` if the client said goodbye or closed the connection. Each login
/// attempt, from `AuthStart` on, goes to the server log.
async fn handshake<R: AsyncRead + Unpin, B: Backend>(
    reader: &mut FrameReader<R>,
    out: &Outbox,
    binding: &ChannelBinding,
    peer: Option<IpAddr>,
    shared: &Shared<B>,
    peer_max: &AtomicU32,
) -> Result<Option<(String, String, u32, [u8; 32])>, Fatal> {
    // Hello.
    let Some(frame) = reader.next(HANDSHAKE_MAX_FRAME_SIZE).await? else {
        return Ok(None);
    };
    let hello = match frame.message {
        Message::Hello(h) if frame.request_id == 0 => h,
        Message::Goodbye(_) => return Ok(None),
        _ => return Err(protocol_fatal("PROT0003", "expected Hello")),
    };
    let Some(version) = hello
        .versions
        .iter()
        .find(|v| v.major == PROTOCOL_VERSION.major)
    else {
        return Err(protocol_fatal(
            "PROT0001",
            "no common protocol version; this server speaks 1.1",
        ));
    };
    // The lower of the two minors.
    let minor = version.minor.min(PROTOCOL_VERSION.minor);
    let client_max = match hello.max_frame_size {
        0 => DEFAULT_MAX_FRAME_SIZE,
        n => n.max(HANDSHAKE_MAX_FRAME_SIZE),
    };
    let mut mechanisms = Vec::new();
    if matches!(binding, ChannelBinding::TlsExporter(_)) {
        mechanisms.push(SCRAM_SHA_256_PLUS.to_owned());
    }
    mechanisms.push(SCRAM_SHA_256.to_owned());
    if minor >= TOKENS_MINOR {
        mechanisms.push(TOKEN_MECHANISM.to_owned());
    }
    let welcome = v1::Welcome {
        version: Some(v1::ProtocolVersion {
            major: PROTOCOL_VERSION.major,
            minor,
        }),
        server_name: SERVER_NAME.into(),
        server_version: env!("CARGO_PKG_VERSION").into(),
        languages: LANGUAGES.iter().map(|s| (*s).to_owned()).collect(),
        features: Vec::new(),
        auth_mechanisms: mechanisms.clone(),
        max_frame_size: shared.limits.max_frame_size,
    };
    out.send(0, Message::Welcome(welcome)).await;
    peer_max.store(client_max, Ordering::Relaxed);

    // AuthStart. The frames before `Ready` keep to the handshake limit, so
    // that a client that has not logged in cannot make the server buffer
    // more (security report L1).
    let max = HANDSHAKE_MAX_FRAME_SIZE;
    let Some(frame) = reader.next(max).await? else {
        return Ok(None);
    };
    let start = match frame.message {
        Message::AuthStart(s) if frame.request_id == 0 => s,
        Message::Goodbye(_) => return Ok(None),
        _ => return Err(protocol_fatal("PROT0003", "expected AuthStart")),
    };
    let mut login = Login::start(&shared.log, peer, &start.mechanism);
    let password = start.mechanism != TOKEN_MECHANISM;
    let result = async {
        if !mechanisms.contains(&start.mechanism) {
            return Err(auth_fatal("AUTH0002"));
        }
        // An address that has failed too often waits before its next
        // password login, as on the HTTP API, whose counts it shares
        // (security report M3). Tokens cannot be guessed.
        if password && let Some(wait) = peer.and_then(|ip| shared.logins.blocked(ip)) {
            return Err(Fatal {
                error: Box::new(urdr_error(
                    "AUTH0004",
                    format!(
                        "too many failed logins from this address; try again in {} s",
                        wait.as_secs().max(1)
                    ),
                    true,
                )),
                reason: v1::GoodbyeReason::Normal,
            });
        }
        let (user, final_data) = if start.mechanism == TOKEN_MECHANISM {
            // A token is valid while its user's credential is the one it
            // was made with; there is no challenge and no server proof.
            let user = std::str::from_utf8(&start.initial_response)
                .ok()
                .and_then(|t| shared.tokens.user(t, |u| stored_key(&shared.users, u)))
                .ok_or_else(|| auth_fatal("AUTH0001"))?;
            login.user(&user);
            (user, Vec::new())
        } else {
            let (state, server_first) = ScramServer::start(
                &start.mechanism,
                &start.initial_response,
                binding,
                mechanisms.iter().any(|m| m == SCRAM_SHA_256_PLUS),
                |u| shared.users.login_credential(u, &shared.login_secret),
            )
            .map_err(|e| match e {
                scram::ScramError::Random => {
                    protocol_fatal("PROT0002", "server random source failed")
                }
                _ => auth_fatal("AUTH0001"),
            })?;
            login.user(state.user());
            out.send(
                0,
                Message::AuthChallenge(v1::AuthChallenge { data: server_first }),
            )
            .await;

            // AuthResponse.
            let Some(frame) = reader.next(max).await? else {
                return Ok(None);
            };
            let response = match frame.message {
                Message::AuthResponse(r) if frame.request_id == 0 => r,
                Message::Goodbye(_) => return Ok(None),
                _ => return Err(protocol_fatal("PROT0003", "expected AuthResponse")),
            };
            let user = state.user().to_owned();
            let final_data = state
                .finish(&response.data)
                .map_err(|_| auth_fatal("AUTH0001"))?;
            (user, final_data)
        };
        // What a token made on this connection is bound to; a user dropped
        // in the meantime cannot log in.
        let key = stored_key(&shared.users, &user).ok_or_else(|| auth_fatal("AUTH0001"))?;
        let mut id = [0u8; 8];
        getrandom::fill(&mut id).map_err(|_| protocol_fatal("PROT0002", "random source failed"))?;
        let session_id: String = id.iter().map(|b| format!("{b:02x}")).collect();
        out.send(
            0,
            Message::Ready(v1::Ready {
                final_data,
                user: user.clone(),
                session_id: session_id.clone(),
            }),
        )
        .await;
        Ok(Some((user, session_id, key)))
    }
    .await;
    match &result {
        Ok(Some((_, session, _))) => {
            if password && let Some(ip) = peer {
                shared.logins.succeeded(ip);
            }
            login.succeeded(session);
        }
        Err(fatal) => {
            if password
                && fatal.error.local_name == "AUTH0001"
                && let Some(ip) = peer
                && let Some(wait) = shared.logins.failed(ip)
            {
                // Once when the waiting starts, then quietly: an attack
                // would otherwise fill the log.
                if wait <= Duration::from_secs(1) {
                    tracing::warn!(
                        "{} failed logins from {ip}; it now waits before each further attempt",
                        urdr_http_api::FREE_FAILURES
                    );
                } else {
                    tracing::debug!("failed login from {ip}; it waits {} s", wait.as_secs());
                }
            }
            login.failed(&fatal.error);
        }
        // The client left halfway: there is nothing to report.
        Ok(None) => {}
    }
    result.map(|r| r.map(|(user, session, key)| (user, session, minor, key)))
}

/// What a request task needs.
struct RequestContext<B> {
    user: Arc<str>,
    /// Users, roles and grants, to let only administrators read the log.
    users: Arc<AccessControl>,
    log: Arc<ServerLog>,
    backend: Arc<B>,
    out: Outbox,
    peer_max: Arc<AtomicU32>,
    requests: Requests,
    chunk_size: usize,
    /// The negotiated minor version of protocol 1.
    minor: u32,
    /// Login tokens (decision `login-tokens`).
    tokens: Arc<urdr_http_api::Tokens>,
    /// The user's `StoredKey` when the connection logged in. A token is
    /// made only while it is still the user's, so a password change ends
    /// tokens for good, even on connections that stay open.
    login_key: [u8; 32],
    /// Uploads the server ended before their last piece (too large,
    /// refused, cancelled or stalled), whose remaining pieces may still be
    /// on their way: those are dropped quietly.
    dropped: Arc<Mutex<VecDeque<u32>>>,
}

impl<B> RequestContext<B> {
    /// Payload budget for one piece of a result item or document.
    fn piece_size(&self) -> usize {
        // Leave room for the message's own fields around the bytes.
        let peer = self.peer_max.load(Ordering::Relaxed) as usize;
        self.chunk_size.min(peer.saturating_sub(1024)).max(1024)
    }
}

/// Handles one frame after login; false ends the connection normally.
async fn dispatch<B: Backend>(
    frame: Frame,
    ctx: &RequestContext<B>,
    limits: &Limits,
    txns: &Txns,
) -> Result<bool, Fatal> {
    let rid = frame.request_id;
    let ty = frame.message.frame_type();
    match frame.message {
        Message::Goodbye(_) if rid == 0 => return Ok(false),
        Message::Cancel(_) => {
            cancel(rid, ctx, limits).await;
            return Ok(true);
        }
        Message::DocumentData(piece) => {
            continue_upload(rid, piece, ctx, limits, txns).await?;
            return Ok(true);
        }
        _ => {}
    }
    if !is_request(ty) {
        return Err(protocol_fatal(
            "PROT0003",
            format!("{} is not allowed here", ty.as_str_name()),
        ));
    }
    let cancel_token = CancelToken::new();
    let refused = if rid == 0 {
        Some(urdr_error("PROT0005", "request id 0 is reserved", false))
    } else {
        let mut map = lock(&ctx.requests);
        if map.contains_key(&rid) {
            Some(urdr_error(
                "PROT0005",
                format!("request id {rid} is already in use"),
                false,
            ))
        } else if limits.max_requests > 0 && map.len() >= limits.max_requests {
            Some(urdr_error(
                "LIMT0003",
                format!(
                    "this connection already has {} requests in flight, the most the server allows; wait for one to finish",
                    map.len()
                ),
                false,
            ))
        } else {
            map.insert(
                rid,
                InFlight {
                    cancel: cancel_token.clone(),
                    upload: None,
                },
            );
            None
        }
    };
    if let Some(error) = refused {
        ctx.out.send_unlogged(rid, Message::Error(error)).await;
        return Ok(true);
    }
    // A new request with the id of an upload dropped earlier: its pieces
    // are the new request's.
    forget_dropped(ctx, rid);
    if let Some(journal) = ctx.out.journal.get() {
        journal.begin(rid, &frame.message);
    }
    let started = Instant::now();
    match frame.message {
        Message::Begin(m) => spawn_begin(rid, m.database, ctx, txns),
        Message::Commit(m) => end_transaction(rid, m.transaction, true, started, ctx, txns).await,
        Message::Rollback(m) => {
            end_transaction(rid, m.transaction, false, started, ctx, txns).await;
        }
        Message::Execute(exec) if exec.transaction != 0 => {
            let id = exec.transaction;
            let job = query_job(rid, exec, cancel_token, started, ctx);
            queue_step(rid, id, None, job, ctx, txns);
        }
        Message::Execute(exec) => spawn_query(rid, exec, cancel_token, started, ctx),
        Message::Transform(m) => spawn_transform(rid, m, cancel_token, ctx),
        Message::CreateDatabase(m) => {
            spawn_resource(rid, started, ctx, move |b, u| b.create_database(u, &m.name));
        }
        Message::DropDatabase(m) => {
            spawn_resource(rid, started, ctx, move |b, u| b.drop_database(u, &m.name));
        }
        Message::CreateCollection(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.create_collection(u, &m.database, &m.path)
        }),
        Message::DropCollection(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.drop_collection(u, &m.database, &m.path)
        }),
        Message::DeleteDocument(m) if m.transaction != 0 => {
            let (id, database) = (m.transaction, m.database.clone());
            let job = delete_job(rid, m, started, ctx);
            queue_step(rid, id, Some(&database), job, ctx, txns);
        }
        Message::RetrieveDocument(m) if m.transaction != 0 => {
            let (id, database) = (m.transaction, m.database.clone());
            let job = retrieve_job(rid, m, started, ctx);
            queue_step(rid, id, Some(&database), job, ctx, txns);
        }
        Message::DeleteDocument(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.delete_document(
                u,
                &m.database,
                &m.path,
                expected(m.expected_version).as_ref(),
            )
        }),
        Message::RetrieveDocument(m) => spawn_retrieve(rid, m, started, ctx),
        Message::CompactDatabase(m) => spawn_compact(rid, m.name, started, ctx),
        Message::CheckIndexes(m) => spawn_check(rid, m.name, cancel_token, started, ctx),
        Message::CreateFullTextIndex(m) => spawn_resource(rid, started, ctx, move |b, u| {
            let spec = FullTextSpec {
                units: m.units,
                inline: m.inline,
                replace_inline: m.replace_inline,
                skip: m.skip,
                language: m.language,
                no_latin_rules: m.no_latin_rules,
                lemmas: m.lemmas,
            };
            b.create_fulltext_index(u, &m.database, &m.collection, &m.name, &spec)
        }),
        Message::DropFullTextIndex(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.drop_fulltext_index(u, &m.database, &m.collection, &m.name)
        }),
        Message::CreateRangeIndex(m) => spawn_resource(rid, started, ctx, move |b, u| {
            let fields = admin::range_fields(m.fields)?;
            b.create_range_index(u, &m.database, &m.collection, &m.name, &m.target, fields)
        }),
        Message::DropRangeIndex(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.drop_range_index(u, &m.database, &m.collection, &m.name)
        }),
        Message::SetCollectionSettings(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.set_collection_settings(u, &m.database, &m.collection, m.value_index)
        }),
        Message::DeferValueIndex(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.defer_value_index(u, &m.database, &m.collection)
        }),
        Message::BuildValueIndexes(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.build_value_indexes(u, &m.database, &m.collection)
        }),
        Message::ListIndexes(m) => spawn_list(rid, started, ctx, move |b, u, budget| {
            b.list_indexes(u, &m.database, &m.collection)
                .map(|l| admin::index_lists(&l, budget))
        }),
        Message::ListUsers(_) => spawn_list(rid, started, ctx, |b, u, budget| {
            b.list_users(u).map(|l| admin::user_lists(&l, budget))
        }),
        Message::ListRoles(_) => spawn_list(rid, started, ctx, |b, u, budget| {
            b.list_roles(u).map(|l| admin::role_lists(&l, budget))
        }),
        Message::ShowPrivileges(_) => spawn_list(rid, started, ctx, |b, u, budget| {
            b.privileges(u)
                .map(|(roles, grants)| admin::privilege_lists(u, roles, &grants, budget))
        }),
        Message::BackupDatabase(m) => spawn_backup(rid, m.name, started, ctx),
        Message::ListBackups(m) => spawn_list(rid, started, ctx, move |b, u, budget| {
            let database = (!m.database.is_empty()).then_some(m.database.as_str());
            b.list_backups(u, database)
                .map(|l| admin::backup_lists(&l, budget))
        }),
        Message::RestoreDatabase(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.restore_database(u, &m.database, &m.id, &m.name)
        }),
        Message::DeleteBackup(m) => spawn_resource(rid, started, ctx, move |b, u| {
            b.delete_backup(u, &m.database, &m.id)
        }),
        Message::StoreDocument(m) => {
            let upload = Upload {
                database: m.database,
                path: m.path,
                then: Then::Store(
                    store_mode(m.mode),
                    ctx.minor >= BINARY_STORE_MINOR && m.kind == v1::ResourceKind::Binary as i32,
                ),
                data: m.data,
                expected: expected(m.expected_version),
                transaction: m.transaction,
                started,
                last: started,
            };
            start_upload(rid, upload, m.continued, ctx, limits, txns).await;
        }
        Message::Validate(m) => {
            let upload = Upload {
                database: m.database,
                path: m.path,
                then: Then::Validate(m.schema, m.allow_http),
                data: m.data,
                expected: None,
                transaction: 0,
                started,
                last: started,
            };
            start_upload(rid, upload, m.continued, ctx, limits, txns).await;
        }
        Message::DescribeSchema(m) => {
            let upload = Upload {
                database: m.database,
                path: m.path,
                then: Then::Describe(m.schema, m.allow_http),
                data: m.data,
                expected: None,
                transaction: 0,
                started,
                last: started,
            };
            start_upload(rid, upload, m.continued, ctx, limits, txns).await;
        }
        Message::ListDatabases(_) => spawn_list(rid, started, ctx, |b, u, budget| {
            b.list_databases(u)
                .map(|l| admin::database_lists(l, budget))
        }),
        Message::ReadServerLog(m) => {
            // Only administrators: the log shows every user's queries. A
            // user holds all of the `admin` role's privileges only if they
            // are one.
            if ctx.users.holds_all_of_role(&ctx.user, ADMIN_ROLE) {
                let log = Arc::clone(&ctx.log);
                spawn_list(rid, started, ctx, move |_, _, budget| {
                    let (entries, last_id) = log.read(m.after, m.limit);
                    Ok(admin::server_log_frames(entries, last_id, budget))
                });
            } else {
                let error = EngineError::new(
                    ErrorCode::PERM0001,
                    format!(
                        "user {} may not read the server log: that needs the admin role",
                        ctx.user
                    ),
                );
                finish(rid, ctx, Err(error)).await;
            }
        }
        Message::ReadMetrics(_) => {
            // Only administrators, like the server log (decision
            // `server-metrics`).
            if ctx.users.holds_all_of_role(&ctx.user, ADMIN_ROLE) {
                let log = Arc::clone(&ctx.log);
                spawn_list(rid, started, ctx, move |_, _, _| {
                    Ok(vec![Message::Metrics(log.metrics().snapshot())])
                });
            } else {
                let error = EngineError::new(
                    ErrorCode::PERM0001,
                    format!(
                        "user {} may not read the server's metrics: that needs the admin role",
                        ctx.user
                    ),
                );
                finish(rid, ctx, Err(error)).await;
            }
        }
        Message::CreateToken(_) => {
            let message = if stored_key(&ctx.users, &ctx.user) != Some(ctx.login_key) {
                Message::Error(urdr_error(
                    "AUTH0003",
                    format!(
                        "the credential of user {} changed, or the user was dropped, since this connection logged in; log in again",
                        ctx.user
                    ),
                    false,
                ))
            } else {
                match ctx.tokens.issue(&ctx.user, ctx.login_key) {
                    Ok(token) => Message::Token(v1::Token {
                        token,
                        expires_in_seconds: u32::try_from(urdr_http_api::TOKEN_LIFETIME.as_secs())
                            .unwrap_or(u32::MAX),
                    }),
                    Err(_) => Message::Error(engine_error(&internal())),
                }
            };
            lock(&ctx.requests).remove(&rid);
            ctx.out.send(rid, message).await;
        }
        Message::RevokeToken(m) => {
            // Also when it had ended: logging out always succeeds.
            ctx.tokens.revoke(&m.token);
            finish(rid, ctx, Ok(started)).await;
        }
        Message::ManageSchemas(m) => {
            use crate::backend::SchemaCommand;
            use v1::SchemaAction;
            let command = match SchemaAction::try_from(m.action) {
                Ok(SchemaAction::List) => Some(SchemaCommand::List),
                Ok(SchemaAction::AddSite) => Some(SchemaCommand::AddSite(m.site)),
                Ok(SchemaAction::RemoveSite) => Some(SchemaCommand::RemoveSite(m.site)),
                Ok(SchemaAction::Refresh) => Some(SchemaCommand::Refresh(m.urls)),
                Ok(SchemaAction::Forget) => Some(SchemaCommand::Forget(m.urls)),
                Ok(SchemaAction::Unspecified) | Err(_) => None,
            };
            match command {
                Some(command) => spawn_list(rid, started, ctx, move |b, u, _| {
                    b.manage_schemas(u, command)
                        .map(|(sites, copies)| vec![admin::schema_state(sites, &copies)])
                }),
                None => {
                    let error =
                        EngineError::new(ErrorCode::RES0003, "ManageSchemas needs an action");
                    finish(rid, ctx, Err(error)).await;
                }
            }
        }
        Message::ManageSandbox(m) => {
            use crate::backend::SandboxCommand;
            use v1::SandboxAction;
            let command = match SandboxAction::try_from(m.action) {
                Ok(SandboxAction::List) => Some(SandboxCommand::List),
                Ok(SandboxAction::AddFolder) => {
                    Some(SandboxCommand::AddFolder(m.folder.into(), m.writable))
                }
                Ok(SandboxAction::RemoveFolder) => {
                    Some(SandboxCommand::RemoveFolder(m.folder.into()))
                }
                Ok(SandboxAction::AddHost) => Some(SandboxCommand::AddHost(m.host)),
                Ok(SandboxAction::RemoveHost) => Some(SandboxCommand::RemoveHost(m.host)),
                Ok(SandboxAction::Unspecified) | Err(_) => None,
            };
            match command {
                Some(command) => spawn_list(rid, started, ctx, move |b, u, _| {
                    b.manage_sandbox(u, command)
                        .map(|list| vec![admin::sandbox_state(list)])
                }),
                None => {
                    let error =
                        EngineError::new(ErrorCode::RES0003, "ManageSandbox needs an action");
                    finish(rid, ctx, Err(error)).await;
                }
            }
        }
        Message::ManageLimits(m) => {
            use crate::backend::LimitsCommand;
            use v1::LimitsAction;
            let cores = usize::try_from(m.query_cores).unwrap_or(usize::MAX);
            let command = match LimitsAction::try_from(m.action) {
                Ok(LimitsAction::List) => Ok(LimitsCommand::List),
                Ok(LimitsAction::SetQueryCores) => std::num::NonZeroUsize::new(cores)
                    .map(LimitsCommand::SetQueryCores)
                    .ok_or("a query uses at least one thread: query_cores cannot be 0"),
                Ok(LimitsAction::ForgetQueryCores) => Ok(LimitsCommand::ForgetQueryCores),
                Ok(LimitsAction::Unspecified) | Err(_) => Err("ManageLimits needs an action"),
            };
            match command {
                Ok(command) => spawn_list(rid, started, ctx, move |b, u, _| {
                    b.manage_limits(u, command)
                        .map(|state| vec![admin::limits_state(state)])
                }),
                Err(why) => {
                    finish(rid, ctx, Err(EngineError::new(ErrorCode::RES0003, why))).await;
                }
            }
        }
        Message::TransferBackup(m) => match admin::backup_transfer_command(m, ctx.piece_size()) {
            Ok(command) => spawn_list(rid, started, ctx, move |b, u, _| {
                b.transfer_backup(u, command)
                    .map(|answer| vec![admin::backup_transfer(answer)])
            }),
            Err(e) => finish(rid, ctx, Err(e)).await,
        },
        Message::ListCollection(m)
            if m.transaction != 0 && ctx.minor >= LIST_IN_TRANSACTION_MINOR =>
        {
            let (id, database) = (m.transaction, m.database.clone());
            let job = list_job(rid, m, started, ctx);
            queue_step(rid, id, Some(&database), job, ctx, txns);
        }
        Message::ListCollection(m) => spawn_list(rid, started, ctx, move |b, u, budget| {
            b.list_collection(u, &m.database, &m.path)
                .map(|(c, r)| admin::collection_lists(c, &r, budget))
        }),
        other => match admin::command(other) {
            Some(Ok(command)) => {
                spawn_resource(rid, started, ctx, move |b, u| b.manage_users(u, command));
            }
            Some(Err(e)) => finish(rid, ctx, Err(e)).await,
            None => {}
        },
    }
    Ok(true)
}

fn is_request(ty: FrameType) -> bool {
    matches!(
        ty,
        FrameType::Execute
            | FrameType::Begin
            | FrameType::Commit
            | FrameType::Rollback
            | FrameType::Transform
            | FrameType::CreateDatabase
            | FrameType::DropDatabase
            | FrameType::CreateCollection
            | FrameType::DropCollection
            | FrameType::StoreDocument
            | FrameType::Validate
            | FrameType::DescribeSchema
            | FrameType::RetrieveDocument
            | FrameType::DeleteDocument
            | FrameType::CompactDatabase
            | FrameType::CheckIndexes
            | FrameType::CreateFullTextIndex
            | FrameType::DropFullTextIndex
            | FrameType::CreateRangeIndex
            | FrameType::DropRangeIndex
            | FrameType::SetCollectionSettings
            | FrameType::DeferValueIndex
            | FrameType::BuildValueIndexes
            | FrameType::ListIndexes
            | FrameType::BackupDatabase
            | FrameType::ListBackups
            | FrameType::RestoreDatabase
            | FrameType::DeleteBackup
            | FrameType::CreateUser
            | FrameType::DropUser
            | FrameType::SetCredential
            | FrameType::CreateRole
            | FrameType::DropRole
            | FrameType::AddRole
            | FrameType::RemoveRole
            | FrameType::Grant
            | FrameType::Revoke
            | FrameType::ListDatabases
            | FrameType::ListCollection
            | FrameType::ListUsers
            | FrameType::ListRoles
            | FrameType::ShowPrivileges
            | FrameType::ReadServerLog
            | FrameType::ReadMetrics
            | FrameType::ManageSchemas
            | FrameType::ManageSandbox
            | FrameType::ManageLimits
            | FrameType::TransferBackup
            | FrameType::CreateToken
            | FrameType::RevokeToken
    )
}

fn store_mode(mode: i32) -> StoreMode {
    match v1::StoreMode::try_from(mode) {
        Ok(v1::StoreMode::Create) => StoreMode::Create,
        Ok(v1::StoreMode::Replace) => StoreMode::Replace,
        _ => StoreMode::Upsert,
    }
}

fn too_large(limits: &Limits) -> EngineError {
    EngineError::new(
        ErrorCode::DOC0001,
        format!(
            "document exceeds the server limit of {} bytes",
            limits.max_document_size
        ),
    )
}

fn cancelled() -> EngineError {
    EngineError::new(ErrorCode::CANC0001, "request cancelled by the client")
}

async fn cancel<B>(rid: u32, ctx: &RequestContext<B>, limits: &Limits) {
    let upload_cancelled = {
        let mut map = lock(&ctx.requests);
        match map.get(&rid) {
            Some(r) if r.upload.is_some() => {
                map.remove(&rid);
                remember_dropped(ctx, rid, limits.max_requests);
                true
            }
            Some(r) => {
                r.cancel.cancel();
                false
            }
            None => false,
        }
    };
    if upload_cancelled {
        let error = engine_error(&cancelled());
        ctx.out.send(rid, Message::Error(error)).await;
    }
}

async fn continue_upload<B: Backend>(
    rid: u32,
    piece: v1::DocumentData,
    ctx: &RequestContext<B>,
    limits: &Limits,
    txns: &Txns,
) -> Result<(), Fatal> {
    enum Next {
        Wait,
        Store(Upload),
        Fail(EngineError),
    }
    let next = {
        let mut map = lock(&ctx.requests);
        let buffered = buffered(&map);
        let Some(upload) = map.get_mut(&rid).and_then(|r| r.upload.as_mut()) else {
            drop(map);
            // A piece of an upload the server already ended: dropped.
            if was_dropped(ctx, rid, piece.continued) {
                return Ok(());
            }
            return Err(protocol_fatal(
                "PROT0003",
                format!("DocumentData for request {rid}, which is not storing a document"),
            ));
        };
        if upload.data.len() + piece.data.len() > limits.max_document_size {
            map.remove(&rid);
            Next::Fail(too_large(limits))
        } else if limits.max_upload_buffer > 0
            && buffered + piece.data.len() > limits.max_upload_buffer
        {
            map.remove(&rid);
            Next::Fail(upload_buffer_full(limits))
        } else {
            upload.data.extend_from_slice(&piece.data);
            upload.last = Instant::now();
            if piece.continued {
                Next::Wait
            } else {
                map.get_mut(&rid)
                    .and_then(|r| r.upload.take())
                    .map_or(Next::Wait, Next::Store)
            }
        }
    };
    match next {
        Next::Wait => {}
        Next::Store(upload) => spawn_store(rid, upload, ctx, txns),
        Next::Fail(error) => {
            if piece.continued {
                remember_dropped(ctx, rid, limits.max_requests);
            }
            ctx.out
                .send(rid, Message::Error(engine_error(&error)))
                .await;
        }
    }
    Ok(())
}

/// Bytes the connection's unfinished uploads hold.
fn buffered(map: &HashMap<u32, InFlight>) -> usize {
    map.values()
        .filter_map(|r| r.upload.as_ref())
        .map(|u| u.data.len())
        .sum()
}

fn upload_buffer_full(limits: &Limits) -> EngineError {
    EngineError::new(
        ErrorCode::LIMT0004,
        format!(
            "this connection's unfinished uploads would hold more than {} bytes, the most the server allows; send fewer at once",
            limits.max_upload_buffer
        ),
    )
}

fn lock_dropped<B>(ctx: &RequestContext<B>) -> std::sync::MutexGuard<'_, VecDeque<u32>> {
    // A list of numbers, each change one step.
    ctx.dropped.lock().unwrap_or_else(|e| e.into_inner())
}

/// Notes that the server ended upload `rid` before its last piece, so its
/// remaining pieces are dropped quietly rather than ending the
/// connection. Only the latest are kept: as many as requests may be in
/// flight, and at least 64.
fn remember_dropped<B>(ctx: &RequestContext<B>, rid: u32, max_requests: usize) {
    let mut dropped = lock_dropped(ctx);
    while dropped.len() >= max_requests.max(DEFAULT_MAX_REQUESTS) {
        dropped.pop_front();
    }
    dropped.push_back(rid);
}

/// Whether `rid` is a dropped upload; forgets it at its last piece.
fn was_dropped<B>(ctx: &RequestContext<B>, rid: u32, continued: bool) -> bool {
    let mut dropped = lock_dropped(ctx);
    let Some(i) = dropped.iter().position(|&r| r == rid) else {
        return false;
    };
    if !continued {
        dropped.remove(i);
    }
    true
}

fn forget_dropped<B>(ctx: &RequestContext<B>, rid: u32) {
    lock_dropped(ctx).retain(|&r| r != rid);
}

/// Ends the uploads whose next piece is overdue, with `urdr:TIME0002`.
async fn drop_stalled_uploads<B>(ctx: &RequestContext<B>, limits: &Limits) {
    let stalled: Vec<u32> = {
        let mut map = lock(&ctx.requests);
        let stalled: Vec<u32> = map
            .iter()
            .filter(|(_, r)| {
                r.upload
                    .as_ref()
                    .is_some_and(|u| u.last.elapsed() > limits.upload_timeout)
            })
            .map(|(rid, _)| *rid)
            .collect();
        for rid in &stalled {
            map.remove(rid);
        }
        stalled
    };
    for rid in stalled {
        remember_dropped(ctx, rid, limits.max_requests);
        let error = EngineError::new(
            ErrorCode::TIME0002,
            format!(
                "the upload was dropped: its next piece did not arrive within {} s",
                limits.upload_timeout.as_secs_f64()
            ),
        );
        ctx.out
            .send(rid, Message::Error(engine_error(&error)))
            .await;
    }
}

/// The version a request expects; none if its field is empty.
fn expected(token: String) -> Option<Version> {
    (!token.is_empty()).then(|| Version::new(token))
}

/// Ends a resource request with `ResourceDone` or `Error`.
async fn finish<B>(rid: u32, ctx: &RequestContext<B>, result: Result<Instant, EngineError>) {
    finish_versioned(rid, ctx, result.map(|started| (started, None))).await;
}

/// Like [`finish`], with the version `ResourceDone` reports.
async fn finish_versioned<B>(
    rid: u32,
    ctx: &RequestContext<B>,
    result: Result<(Instant, Option<Version>), EngineError>,
) {
    lock(&ctx.requests).remove(&rid);
    let message = match result {
        Ok((started, version)) => Message::ResourceDone(v1::ResourceDone {
            elapsed_micros: micros(started),
            version: version.map(|v| v.as_str().to_owned()).unwrap_or_default(),
            kind: 0,
        }),
        Err(e) => Message::Error(engine_error(&e)),
    };
    ctx.out.send(rid, message).await;
}

fn micros(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

fn spawn_resource<B: Backend>(
    rid: u32,
    started: Instant,
    ctx: &RequestContext<B>,
    op: impl FnOnce(&B, &str) -> Result<(), EngineError> + Send + 'static,
) {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let ctx = ctx.detach();
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || op(&backend, &user))
            .await
            .unwrap_or_else(|_| Err(internal()));
        finish(rid, &ctx, result.map(|()| started)).await;
    });
}

/// Compacts a database on a blocking thread, then answers with
/// `DatabaseCompacted`.
fn spawn_compact<B: Backend>(rid: u32, name: String, started: Instant, ctx: &RequestContext<B>) {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let ctx = ctx.detach();
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || backend.compact_database(&user, &name))
            .await
            .unwrap_or_else(|_| Err(internal()));
        let report = match result {
            Ok(r) => r,
            Err(e) => return finish(rid, &ctx, Err(e)).await,
        };
        lock(&ctx.requests).remove(&rid);
        let done = Message::DatabaseCompacted(v1::DatabaseCompacted {
            records: report.records,
            bytes_before: report.bytes_before,
            bytes_after: report.bytes_after,
            elapsed_micros: micros(started),
        });
        ctx.out.send(rid, done).await;
    });
}

/// Checks a database's indexes on a blocking thread, then answers with
/// `IndexesChecked`.
fn spawn_check<B: Backend>(
    rid: u32,
    name: String,
    cancel: CancelToken,
    started: Instant,
    ctx: &RequestContext<B>,
) {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let budget = ctx.piece_size();
    let ctx = ctx.detach();
    tokio::spawn(async move {
        let result =
            tokio::task::spawn_blocking(move || backend.check_indexes(&user, &name, &cancel))
                .await
                .unwrap_or_else(|_| Err(internal()));
        let report = match result {
            Ok(r) => r,
            Err(e) => return finish(rid, &ctx, Err(e)).await,
        };
        lock(&ctx.requests).remove(&rid);
        let done = admin::indexes_checked(report, micros(started), budget);
        ctx.out.send(rid, Message::IndexesChecked(done)).await;
    });
}

/// Backs up a database on a blocking thread and answers with
/// `DatabaseBackedUp` (spec/protocol §4c). Like a compaction, it runs to
/// the end once started.
fn spawn_backup<B: Backend>(rid: u32, name: String, started: Instant, ctx: &RequestContext<B>) {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let ctx = ctx.detach();
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || backend.backup_database(&user, &name))
            .await
            .unwrap_or_else(|_| Err(internal()));
        let info = match result {
            Ok(info) => info,
            Err(e) => return finish(rid, &ctx, Err(e)).await,
        };
        lock(&ctx.requests).remove(&rid);
        let done = Message::DatabaseBackedUp(v1::DatabaseBackedUp {
            backup: Some(admin::backup_to_wire(&info)),
            elapsed_micros: micros(started),
        });
        ctx.out.send(rid, done).await;
    });
}

/// Runs a listing on a blocking thread, sends the frames it returns, then
/// `ResourceDone`.
fn spawn_list<B: Backend>(
    rid: u32,
    started: Instant,
    ctx: &RequestContext<B>,
    op: impl FnOnce(&B, &str, usize) -> Result<Vec<Message>, EngineError> + Send + 'static,
) {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let budget = ctx.piece_size();
    let ctx = ctx.detach();
    tokio::spawn(async move {
        let listed = tokio::task::spawn_blocking(move || op(&backend, &user, budget))
            .await
            .unwrap_or_else(|_| Err(internal()));
        let frames = match listed {
            Ok(f) => f,
            Err(e) => return finish(rid, &ctx, Err(e)).await,
        };
        for frame in frames {
            if !ctx.out.send(rid, frame).await {
                return;
            }
        }
        finish(rid, &ctx, Ok(started)).await;
    });
}

/// Stores or checks an uploaded document once all of it is here. A store
/// answers with `ResourceDone` carrying the document's new version.
fn spawn_store<B: Backend>(rid: u32, upload: Upload, ctx: &RequestContext<B>, txns: &Txns) {
    let started = upload.started;
    match upload.then {
        Then::Store(mode, binary) if upload.transaction != 0 => {
            let (id, database) = (upload.transaction, upload.database.clone());
            let ctx2 = ctx.detach();
            let job: Job = Box::new(move |slot| {
                let result = open_slot(slot, id).and_then(|txn| {
                    let expected = upload.expected.as_ref();
                    if binary {
                        txn.store_binary(&upload.path, mode, upload.data, expected)
                    } else {
                        txn.store_document(&upload.path, mode, upload.data, expected)
                    }
                });
                Box::pin(async move {
                    finish_versioned(rid, &ctx2, result.map(|v| (started, Some(v)))).await;
                })
            });
            queue_step(rid, id, Some(&database), job, ctx, txns);
        }
        Then::Store(mode, binary) => {
            let backend = Arc::clone(&ctx.backend);
            let user = Arc::clone(&ctx.user);
            let ctx = ctx.detach();
            tokio::spawn(async move {
                let result = tokio::task::spawn_blocking(move || {
                    let (database, path) = (&upload.database, &upload.path);
                    let expected = upload.expected.as_ref();
                    if binary {
                        backend.store_binary(&user, database, path, mode, upload.data, expected)
                    } else {
                        backend.store_document(&user, database, path, mode, upload.data, expected)
                    }
                })
                .await
                .unwrap_or_else(|_| Err(internal()));
                finish_versioned(rid, &ctx, result.map(|v| (started, Some(v)))).await;
            });
        }
        Then::Validate(schema, http) => spawn_list(rid, started, ctx, move |b, u, budget| {
            b.validate(
                u,
                &upload.database,
                &upload.path,
                &upload.data,
                &schema,
                http,
            )
            .map(|r| admin::validation_reports(&r, budget))
        }),
        Then::Describe(schema, http) => spawn_list(rid, started, ctx, move |b, u, budget| {
            b.describe_schema(
                u,
                &upload.database,
                &upload.path,
                &upload.data,
                &schema,
                http,
            )
            .map(|d| admin::schema_outlines(&d, budget))
        }),
    }
}

/// The first piece of a `StoreDocument`, `Validate` or `DescribeSchema`:
/// the whole document,
/// or the start of one whose other pieces follow as `DocumentData`.
///
/// An upload in pieces is held in memory until its last piece, so it is
/// refused up front when its user may not store (or read, to validate)
/// there, or when the connection's unfinished uploads would hold more
/// than [`Limits::max_upload_buffer`] (security report M1).
async fn start_upload<B: Backend>(
    rid: u32,
    upload: Upload,
    continued: bool,
    ctx: &RequestContext<B>,
    limits: &Limits,
    txns: &Txns,
) {
    let refused = if upload.data.len() > limits.max_document_size {
        Some(too_large(limits))
    } else if continued {
        upload_refused(&upload, ctx).or_else(|| {
            let mut map = lock(&ctx.requests);
            if limits.max_upload_buffer > 0
                && buffered(&map) + upload.data.len() > limits.max_upload_buffer
            {
                return Some(upload_buffer_full(limits));
            }
            if let Some(r) = map.get_mut(&rid) {
                r.upload = Some(upload);
            }
            None
        })
    } else {
        spawn_store(rid, upload, ctx, txns);
        return;
    };
    if let Some(error) = refused {
        if continued {
            remember_dropped(ctx, rid, limits.max_requests);
        }
        finish(rid, ctx, Err(error)).await;
    }
}

/// `urdr:PERM0001` if the user may not do what `upload` asks in its
/// collection: checked before its pieces are buffered, and again when it
/// runs. `None` also when the path names no collection, which the engine
/// then reports.
fn upload_refused<B>(upload: &Upload, ctx: &RequestContext<B>) -> Option<EngineError> {
    let (collection, _) = upload.path.rsplit_once('/')?;
    let database = upload.database.as_str();
    let action = match upload.then {
        Then::Store(..) => Action::Write {
            database,
            collection,
        },
        Then::Validate(..) | Then::Describe(..) => Action::Read {
            database,
            collection,
        },
    };
    ctx.users
        .check(&ctx.user, &action)
        .err()
        .map(|e| EngineError::new(ErrorCode::PERM0001, e.to_string()))
}

fn spawn_retrieve<B: Backend>(
    rid: u32,
    m: v1::RetrieveDocument,
    started: Instant,
    ctx: &RequestContext<B>,
) {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let piece_size = ctx.piece_size();
    let ctx = ctx.detach();
    tokio::spawn(async move {
        let fetched =
            tokio::task::spawn_blocking(move || backend.retrieve(&user, &m.database, &m.path))
                .await
                .unwrap_or_else(|_| Err(internal()));
        send_document(rid, fetched, started, piece_size, &ctx).await;
    });
}

/// Answers a `RetrieveDocument` with the document in `DocumentData`
/// pieces, then `ResourceDone` saying which kind it sent; or with `Error`.
/// Before protocol 1.6 a binary resource is not sent (`urdr:RES0001`).
async fn send_document<B>(
    rid: u32,
    fetched: Result<(Resource, Version), EngineError>,
    started: Instant,
    piece_size: usize,
    ctx: &RequestContext<B>,
) {
    let (data, kind, version): (&[u8], _, _) = match &fetched {
        Ok((Resource::Xml(d), v)) => (d, v1::ResourceKind::Xml, v),
        Ok((Resource::Binary(d), v)) if ctx.minor >= BINARY_STORE_MINOR => {
            (d, v1::ResourceKind::Binary, v)
        }
        Ok((Resource::Binary(_), _)) => {
            let e = EngineError::new(
                ErrorCode::RES0001,
                "this is a binary resource, not an XML document; protocol 1.6 retrieves it",
            );
            return finish(rid, ctx, Err(e)).await;
        }
        Err(e) => return finish(rid, ctx, Err(e.clone())).await,
    };
    let cancel = lock(&ctx.requests).get(&rid).map(|r| r.cancel.clone());
    let mut pieces = data.chunks(piece_size).peekable();
    if pieces.peek().is_none() {
        ctx.out
            .send(rid, Message::DocumentData(v1::DocumentData::default()))
            .await;
    }
    while let Some(piece) = pieces.next() {
        if cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return finish(rid, ctx, Err(cancelled())).await;
        }
        let message = Message::DocumentData(v1::DocumentData {
            data: piece.to_vec(),
            continued: pieces.peek().is_some(),
        });
        if !ctx.out.send(rid, message).await {
            return;
        }
    }
    let kind = if ctx.minor >= BINARY_STORE_MINOR {
        kind
    } else {
        v1::ResourceKind::Unspecified
    };
    lock(&ctx.requests).remove(&rid);
    let done = Message::ResourceDone(v1::ResourceDone {
        elapsed_micros: micros(started),
        version: version.as_str().to_owned(),
        kind: kind as i32,
    });
    ctx.out.send(rid, done).await;
}

fn internal() -> EngineError {
    EngineError::new(
        ErrorCode::NIMP0001,
        "internal error: the request task failed",
    )
}

impl<B> RequestContext<B> {
    fn detach(&self) -> RequestContext<B> {
        RequestContext {
            user: Arc::clone(&self.user),
            users: Arc::clone(&self.users),
            log: Arc::clone(&self.log),
            backend: Arc::clone(&self.backend),
            out: self.out.clone(),
            peer_max: Arc::clone(&self.peer_max),
            requests: Arc::clone(&self.requests),
            chunk_size: self.chunk_size,
            minor: self.minor,
            tokens: Arc::clone(&self.tokens),
            login_key: self.login_key,
            dropped: Arc::clone(&self.dropped),
        }
    }
}

fn query_request(exec: v1::Execute) -> Result<QueryRequest, EngineError> {
    use urdr_engine::{OutputMethod, QueryLanguage};
    let language = match exec.language() {
        v1::QueryLanguage::Unspecified | v1::QueryLanguage::Xquery => QueryLanguage::XQuery,
        v1::QueryLanguage::Xpath => QueryLanguage::XPath,
        v1::QueryLanguage::Xslt => {
            return Err(EngineError::new(
                ErrorCode::NIMP0001,
                "XSLT is not available in this build",
            ));
        }
    };
    let output = exec.output.unwrap_or_default();
    // An unspecified method keeps the query's own `output:method`
    // declaration, or XML (decision `output-precedence`).
    let output_method = match output.method() {
        v1::OutputMethod::Unspecified => None,
        v1::OutputMethod::Xml => Some(OutputMethod::Xml),
        v1::OutputMethod::Json => Some(OutputMethod::Json),
        v1::OutputMethod::Adaptive => Some(OutputMethod::Adaptive),
        v1::OutputMethod::Text => Some(OutputMethod::Text),
        v1::OutputMethod::Html => Some(OutputMethod::Html),
        v1::OutputMethod::Xhtml => Some(OutputMethod::Xhtml),
    };
    let variables = variables(exec.variables);
    Ok(QueryRequest {
        query: exec.query,
        language,
        language_version: exec.language_version,
        variables,
        output_method,
        output_parameters: output
            .parameters
            .into_iter()
            .map(|p| (p.name, p.value))
            .collect(),
        timeout_ms: exec.timeout_ms,
        context: (!exec.context_database.is_empty() || !exec.context_path.is_empty()).then_some({
            urdr_engine::DocumentRef {
                database: exec.context_database,
                path: exec.context_path,
            }
        }),
        // The protocol has no field for it yet: the server's setting holds.
        implicit_timezone: None,
        cores: exec.cores,
    })
}

/// External variables or stylesheet parameters, as the engine takes them.
fn variables(variables: Vec<v1::ExternalVariable>) -> Vec<(String, String, Vec<Value>)> {
    variables
        .into_iter()
        .map(|v| {
            let items = v
                .value
                .unwrap_or_default()
                .items
                .into_iter()
                .filter_map(|item| {
                    use v1::value_item::Kind;
                    Some(match item.kind? {
                        Kind::String(s) => Value::String(s),
                        Kind::Integer(i) => Value::Integer(i),
                        Kind::Double(d) => Value::Double(d),
                        Kind::Boolean(b) => Value::Boolean(b),
                        Kind::Atomic(a) => Value::Atomic {
                            type_name: a.type_name,
                            lexical: a.lexical,
                        },
                        Kind::Xml(x) => Value::Xml(x),
                        Kind::Json(j) => Value::Json(j),
                    })
                })
                .collect();
            (v.namespace_uri, v.local_name, items)
        })
        .collect()
}

/// A `Transform` as the engine takes it (decision `transform-request`).
fn transform_request(m: v1::Transform) -> TransformRequest {
    let doc = |database: String, path: String| {
        (!database.is_empty() || !path.is_empty()).then_some(DocumentRef { database, path })
    };
    let text = |t: Vec<u8>| (!t.is_empty()).then_some(t);
    let name = |n: String| (!n.is_empty()).then_some(n);
    TransformRequest {
        stylesheet: DocumentRef {
            database: m.stylesheet_database,
            path: m.stylesheet_path,
        },
        stylesheet_text: text(m.stylesheet_text),
        source: doc(m.source_database, m.source_path),
        source_text: text(m.source_text),
        parameters: variables(m.parameters),
        initial_template: name(m.initial_template),
        initial_mode: name(m.initial_mode),
        timeout_ms: m.timeout_ms,
        assertions: m.assertions,
        cores: m.cores,
    }
}

/// `text` cut to at most `max` bytes, at a character boundary.
fn cut_to(mut text: String, max: usize) -> String {
    if text.len() > max {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

/// Runs a stylesheet on a blocking thread and answers with its messages as
/// `TransformMessage` frames (from protocol 1.12), then its results as
/// `TransformOutput` frames and `ResultEnd`, or `Error`.
fn spawn_transform<B: Backend>(
    rid: u32,
    m: v1::Transform,
    cancel: CancelToken,
    ctx: &RequestContext<B>,
) {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let piece_size = ctx.piece_size();
    let send_messages = ctx.minor >= TRANSFORM_MESSAGES_MINOR;
    let out = ctx.out.clone();
    let ctx = ctx.detach();
    tokio::spawn(async move {
        let started = Instant::now();
        let result = tokio::task::spawn_blocking(move || {
            let mut messages = Vec::new();
            let output = backend.transform(&user, &transform_request(m), &cancel, &mut messages);
            // Before the results, or before the error, so that the message
            // of a terminating xsl:message arrives too.
            if send_messages {
                for text in messages {
                    let message = Message::TransformMessage(v1::TransformMessage {
                        text: cut_to(text, piece_size),
                    });
                    if !out.blocking_send(rid, message) {
                        return Ok(None);
                    }
                }
            }
            let output = output?;
            let outputs = std::iter::once(output.principal).chain(output.result_documents);
            let mut count = 0u64;
            for doc in outputs {
                count += 1;
                let mut pieces = doc.data.chunks(piece_size).peekable();
                let mut first = Some((doc.href, doc.method, doc.media_type, doc.encoding));
                loop {
                    if cancel.is_cancelled() {
                        return Err(cancelled());
                    }
                    let piece = pieces.next().unwrap_or_default();
                    let (href, method, media_type, encoding) = first.take().unwrap_or_default();
                    let message = Message::TransformOutput(v1::TransformOutput {
                        href,
                        method: method.to_owned(),
                        media_type,
                        encoding,
                        data: piece.to_vec(),
                        continued: pieces.peek().is_some(),
                    });
                    if !out.blocking_send(rid, message) {
                        return Ok(None);
                    }
                    if pieces.peek().is_none() {
                        break;
                    }
                }
            }
            Ok(Some(count))
        })
        .await
        .unwrap_or_else(|_| Err(internal()));
        lock(&ctx.requests).remove(&rid);
        let message = match result {
            Ok(Some(item_count)) => Message::ResultEnd(v1::ResultEnd {
                item_count,
                elapsed_micros: micros(started),
                documents_changed: 0,
            }),
            // The connection is gone.
            Ok(None) => return,
            Err(e) => Message::Error(query_error(&e, None)),
        };
        ctx.out.send(rid, message).await;
    });
}

fn item_kind(kind: urdr_engine::ItemKind) -> v1::ItemKind {
    use urdr_engine::ItemKind as K;
    match kind {
        K::Document => v1::ItemKind::Document,
        K::Element => v1::ItemKind::Element,
        K::Attribute => v1::ItemKind::Attribute,
        K::Text => v1::ItemKind::Text,
        K::Comment => v1::ItemKind::Comment,
        K::ProcessingInstruction => v1::ItemKind::ProcessingInstruction,
        K::Namespace => v1::ItemKind::Namespace,
        K::Atomic => v1::ItemKind::Atomic,
        K::Map => v1::ItemKind::Map,
        K::Array => v1::ItemKind::Array,
        K::Function => v1::ItemKind::Function,
    }
}

fn spawn_query<B: Backend>(
    rid: u32,
    exec: v1::Execute,
    cancel: CancelToken,
    started: Instant,
    ctx: &RequestContext<B>,
) {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let piece_size = ctx.piece_size();
    let out = ctx.out.clone();
    let ctx = ctx.detach();
    tokio::spawn(async move {
        let query = exec.query.clone();
        let result = tokio::task::spawn_blocking(move || {
            run_query(
                rid,
                exec,
                &cancel,
                &out,
                piece_size,
                &*backend,
                &user,
                |r, c| backend.execute(&user, r, c),
            )
        })
        .await
        .unwrap_or_else(|_| Err(internal()));
        end_query(rid, started, &query, result, &ctx).await;
    });
}

/// Runs a query, or explains it, and streams its result items. Returns the
/// item count and how many documents it changed, or `None` if the
/// connection closed.
#[allow(clippy::too_many_arguments)]
fn run_query<B: Backend>(
    rid: u32,
    exec: v1::Execute,
    cancel: &CancelToken,
    out: &Outbox,
    piece_size: usize,
    backend: &B,
    user: &str,
    execute: impl FnOnce(&QueryRequest, &CancelToken) -> Result<Executed, EngineError>,
) -> Result<Option<(u64, u64)>, EngineError> {
    let explain = exec.explain;
    let request = query_request(exec)?;
    let (items, changed) = if explain {
        // The plan, as one string item (decision 58).
        let plan = backend.explain(user, &request)?;
        let item = Box::new(std::iter::once(Ok(urdr_engine::SerializedItem {
            kind: urdr_engine::ItemKind::Atomic,
            type_name: Some("xs:string".to_owned()),
            data: plan.into_bytes(),
        }))) as crate::backend::ItemStream;
        (item, 0)
    } else {
        let executed = execute(&request, cancel)?;
        (executed.items, executed.documents_changed)
    };
    Ok(stream_items(rid, items, cancel, out, piece_size)?.map(|n| (n, changed)))
}

/// Ends a query with `ResultEnd` or `Error`.
async fn end_query<B>(
    rid: u32,
    started: Instant,
    query: &str,
    result: Result<Option<(u64, u64)>, EngineError>,
    ctx: &RequestContext<B>,
) {
    lock(&ctx.requests).remove(&rid);
    let message = match result {
        Ok(Some((item_count, documents_changed))) => Message::ResultEnd(v1::ResultEnd {
            item_count,
            elapsed_micros: micros(started),
            documents_changed,
        }),
        // The connection is gone.
        Ok(None) => return,
        Err(e) => Message::Error(query_error(&e, Some(query))),
    };
    ctx.out.send(rid, message).await;
}

// ---------------------------------------------------------------------------
// Transactions (spec/protocol §4e)
// ---------------------------------------------------------------------------

/// An open transaction's handle; empty once it is committed or rolled back.
type Slot = Option<Box<dyn TxnHandle>>;

/// What a step sends once its work in the transaction is done.
type Reply = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A step of a transaction: blocking work with its handle, then a reply.
type Job = Box<dyn FnOnce(&mut Slot) -> Reply + Send>;

/// A transaction open on this connection.
struct OpenTxn {
    database: String,
    /// Its steps, run one at a time in the order they were queued.
    jobs: mpsc::UnboundedSender<Job>,
}

/// The connection's open transactions, by the id the client knows them
/// by. Dropping it ends every worker, which rolls its transaction back.
#[derive(Default)]
struct TxnTable {
    last_id: u64,
    open: HashMap<u64, OpenTxn>,
}

type Txns = Arc<Mutex<TxnTable>>;

fn lock_txns(txns: &Txns) -> std::sync::MutexGuard<'_, TxnTable> {
    txns.lock().unwrap_or_else(|e| e.into_inner())
}

fn not_open(id: u64) -> EngineError {
    EngineError::new(
        ErrorCode::TXN0003,
        format!(
            "transaction {id} is not open on this connection: it was committed or rolled \
             back, or it was never begun here"
        ),
    )
}

/// The handle of an open transaction, or `urdr:TXN0003`.
fn open_slot(slot: &Slot, id: u64) -> Result<&dyn TxnHandle, EngineError> {
    slot.as_deref().ok_or_else(|| not_open(id))
}

/// Starts the task that runs a transaction's steps in order. When every
/// sender is gone it rolls back whatever is still open.
fn start_worker(handle: Box<dyn TxnHandle>) -> mpsc::UnboundedSender<Job> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Job>();
    tokio::spawn(async move {
        let mut slot: Slot = Some(handle);
        while let Some(job) = rx.recv().await {
            let ran = tokio::task::spawn_blocking(move || {
                let reply = job(&mut slot);
                (slot, reply)
            })
            .await;
            // A step that panicked took the handle down with it, which
            // rolled the transaction back.
            let Ok((left, reply)) = ran else { return };
            slot = left;
            reply.await;
        }
        if slot.is_some() {
            // Dropping the handle rolls back, which blocks.
            let _ = tokio::task::spawn_blocking(move || drop(slot)).await;
        }
    });
    tx
}

/// Queues `job` behind the earlier steps of transaction `id`, or answers
/// at once with `urdr:TXN0003` if it is not open here, or `urdr:TXN0002`
/// if the step names another database than the transaction's.
fn queue_step<B: Backend>(
    rid: u32,
    id: u64,
    database: Option<&str>,
    job: Job,
    ctx: &RequestContext<B>,
    txns: &Txns,
) {
    let jobs = {
        let table = lock_txns(txns);
        match table.open.get(&id) {
            None => Err(not_open(id)),
            Some(open) => match database {
                Some(db) if db != open.database => Err(EngineError::new(
                    ErrorCode::TXN0002,
                    format!(
                        "transaction {id} is on database {:?}, not {db:?}",
                        open.database
                    ),
                )),
                _ => Ok(open.jobs.clone()),
            },
        }
    };
    match jobs {
        Ok(jobs) => run_job(&jobs, job),
        Err(e) => {
            let ctx = ctx.detach();
            tokio::spawn(async move { finish(rid, &ctx, Err(e)).await });
        }
    }
}

/// Hands `job` to its transaction's worker; if the worker is gone, runs
/// it without a transaction, so that it fails with `urdr:TXN0003`.
fn run_job(jobs: &mpsc::UnboundedSender<Job>, job: Job) {
    if let Err(mpsc::error::SendError(job)) = jobs.send(job) {
        tokio::spawn(job(&mut None));
    }
}

/// `Begin`: opens a transaction and answers with `TransactionBegun`.
fn spawn_begin<B: Backend>(rid: u32, database: String, ctx: &RequestContext<B>, txns: &Txns) {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let ctx = ctx.detach();
    let txns = Arc::clone(txns);
    tokio::spawn(async move {
        let begun = tokio::task::spawn_blocking(move || {
            backend.begin(&user, &database).map(|h| (database, h))
        })
        .await
        .unwrap_or_else(|_| Err(internal()));
        let (database, handle) = match begun {
            Ok(b) => b,
            Err(e) => return finish(rid, &ctx, Err(e)).await,
        };
        let id = {
            let mut table = lock_txns(&txns);
            table.last_id += 1;
            let id = table.last_id;
            let jobs = start_worker(handle);
            table.open.insert(id, OpenTxn { database, jobs });
            id
        };
        // If the connection closed meanwhile, this was the last reference:
        // the transaction is rolled back here.
        drop(txns);
        lock(&ctx.requests).remove(&rid);
        let message = Message::TransactionBegun(v1::TransactionBegun { transaction: id });
        ctx.out.send(rid, message).await;
    });
}

/// `Commit` or `Rollback`: runs after the steps queued before it, then
/// answers with `ResourceDone`. `Rollback` of a transaction that is over
/// already succeeds too.
async fn end_transaction<B: Backend>(
    rid: u32,
    id: u64,
    commit: bool,
    started: Instant,
    ctx: &RequestContext<B>,
    txns: &Txns,
) {
    let Some(open) = lock_txns(txns).open.remove(&id) else {
        let result = if commit {
            Err(not_open(id))
        } else {
            Ok(started)
        };
        return finish(rid, ctx, result).await;
    };
    let reply_ctx = ctx.detach();
    let job: Job = Box::new(move |slot| {
        let result = match slot.take() {
            Some(txn) if commit => txn.commit(),
            Some(txn) => txn.rollback(),
            None if commit => Err(not_open(id)),
            None => Ok(()),
        };
        let result = match result {
            Err(e) if !commit && e.code == ErrorCode::TXN0003 => Ok(()),
            other => other,
        };
        Box::pin(async move { finish(rid, &reply_ctx, result.map(|()| started)).await })
    });
    run_job(&open.jobs, job);
}

/// An `Execute` step of a transaction.
fn query_job<B: Backend>(
    rid: u32,
    exec: v1::Execute,
    cancel: CancelToken,
    started: Instant,
    ctx: &RequestContext<B>,
) -> Job {
    let backend = Arc::clone(&ctx.backend);
    let user = Arc::clone(&ctx.user);
    let piece_size = ctx.piece_size();
    let out = ctx.out.clone();
    let ctx = ctx.detach();
    Box::new(move |slot| {
        let id = exec.transaction;
        let query = exec.query.clone();
        let result = open_slot(slot, id).and_then(|txn| {
            run_query(
                rid,
                exec,
                &cancel,
                &out,
                piece_size,
                &*backend,
                &user,
                |r, c| txn.execute(r, c),
            )
        });
        Box::pin(async move { end_query(rid, started, &query, result, &ctx).await })
    })
}

/// A `RetrieveDocument` step of a transaction.
fn retrieve_job<B: Backend>(
    rid: u32,
    m: v1::RetrieveDocument,
    started: Instant,
    ctx: &RequestContext<B>,
) -> Job {
    let piece_size = ctx.piece_size();
    let ctx = ctx.detach();
    Box::new(move |slot| {
        let fetched = open_slot(slot, m.transaction).and_then(|txn| txn.retrieve(&m.path));
        Box::pin(async move { send_document(rid, fetched, started, piece_size, &ctx).await })
    })
}

/// A `ListCollection` step of a transaction (protocol 1.18).
fn list_job<B: Backend>(
    rid: u32,
    m: v1::ListCollection,
    started: Instant,
    ctx: &RequestContext<B>,
) -> Job {
    let budget = ctx.piece_size();
    let ctx = ctx.detach();
    Box::new(move |slot| {
        let listed = open_slot(slot, m.transaction)
            .and_then(|txn| txn.list_collection(&m.path))
            .map(|(c, r)| admin::collection_lists(c, &r, budget));
        Box::pin(async move {
            let frames = match listed {
                Ok(f) => f,
                Err(e) => return finish(rid, &ctx, Err(e)).await,
            };
            for frame in frames {
                if !ctx.out.send(rid, frame).await {
                    return;
                }
            }
            finish(rid, &ctx, Ok(started)).await;
        })
    })
}

/// A `DeleteDocument` step of a transaction.
fn delete_job<B: Backend>(
    rid: u32,
    m: v1::DeleteDocument,
    started: Instant,
    ctx: &RequestContext<B>,
) -> Job {
    let ctx = ctx.detach();
    Box::new(move |slot| {
        let expected = expected(m.expected_version);
        let result = open_slot(slot, m.transaction)
            .and_then(|txn| txn.delete_document(&m.path, expected.as_ref()));
        Box::pin(async move { finish(rid, &ctx, result.map(|()| started)).await })
    })
}

/// Sends result items in chunks; returns the item count, or `None` if the
/// connection closed.
fn stream_items(
    rid: u32,
    items: crate::backend::ItemStream,
    cancel: &CancelToken,
    out: &Outbox,
    piece_size: usize,
) -> Result<Option<u64>, EngineError> {
    let mut chunk = v1::ResultChunk::default();
    let mut chunk_bytes = 0usize;
    let mut count = 0u64;
    for item in items {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let item = item?;
        count += 1;
        let kind = item_kind(item.kind) as i32;
        let type_name = item.type_name.unwrap_or_default();
        let mut pieces = item.data.chunks(piece_size).peekable();
        if pieces.peek().is_none() {
            chunk.items.push(v1::ResultItem {
                kind,
                type_name: type_name.clone(),
                data: Vec::new(),
                continued: false,
            });
        }
        while let Some(piece) = pieces.next() {
            if chunk_bytes + piece.len() > piece_size && !chunk.items.is_empty() {
                if !out.blocking_send(rid, Message::ResultChunk(std::mem::take(&mut chunk))) {
                    return Ok(None);
                }
                chunk_bytes = 0;
                if cancel.is_cancelled() {
                    return Err(cancelled());
                }
            }
            chunk_bytes += piece.len() + type_name.len() + 16;
            chunk.items.push(v1::ResultItem {
                kind,
                type_name: type_name.clone(),
                data: piece.to_vec(),
                continued: pieces.peek().is_some(),
            });
        }
    }
    if !chunk.items.is_empty() && !out.blocking_send(rid, Message::ResultChunk(chunk)) {
        return Ok(None);
    }
    Ok(Some(count))
}

#[cfg(test)]
mod tests {
    use super::line_column;

    #[test]
    fn spans_become_lines_and_columns() {
        let q = "for $x in 1\nreturn všemír[";
        assert_eq!(line_column(q, 0), (1, 1));
        assert_eq!(line_column(q, 4), (1, 5));
        let bracket = q.find('[').unwrap_or_default();
        // "všemír" has two two-byte characters; columns count characters.
        assert_eq!(line_column(q, bracket), (2, 14));
    }
}
