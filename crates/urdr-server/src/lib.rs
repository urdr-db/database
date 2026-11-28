//! The `urdr` server binary: TLS listeners, sessions, wire protocol and HTTP front ends.
//!
//! Layer: 7. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! The server speaks Ratatoskr (`spec/protocol`) over TCP with TLS 1.3.
//! [`datadir`] sets up a data directory (administrator credential and,
//! optionally, a self-signed certificate), [`tls`] builds the TLS
//! configuration, [`connection`] runs the protocol for one client, and
//! [`Server`] accepts connections. Users, roles and grants are managed
//! with the messages of spec/protocol §4b. Browsers reach the same
//! protocol over WebSocket on the same port ([`websocket`]): the TLS
//! handshake's ALPN id tells the two apart; [`web`] checks the origin of
//! browser pages and serves Urðr Studio. [`config`] reads the
//! configuration file, `urdr.toml`. Other HTTP requests go to the HTTP
//! API (`urdr-http-api`).
#![forbid(unsafe_code)]

mod admin;
pub mod backend;
pub mod config;
pub mod connection;
pub mod datadir;
pub mod diagnostics;
pub mod gate;
pub mod log;
pub mod metrics;
pub mod schedule;
pub mod schema_tls;
pub mod tls;
pub mod web;
pub mod websocket;

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;

use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use urdr_security::scram::{ChannelBinding, TLS_EXPORTER_LABEL, TLS_EXPORTER_LEN};

pub use backend::Backend;
pub use connection::{Limits, Shared};

/// Stack size for the server's threads, which run queries. Parsing and
/// evaluating a query recurses once per nesting level; a stack overflow
/// aborts the whole process, so the threads get room for the deepest query
/// the parser accepts (`urdr_xq_syntax`'s nesting limit) with a wide
/// margin, also in debug builds. Only the pages a thread touches use
/// memory.
pub const QUERY_THREAD_STACK: usize = 16 << 20;

/// The runtime the server runs on. Its threads, which run the queries,
/// have [`QUERY_THREAD_STACK`], and each says so to the query evaluator
/// as it starts ([`urdr_engine::set_thread_stack`]): a query may then nest
/// function calls as deeply as that stack allows, and one that recurses
/// without end stops with `urdr:LIMT0002` before the stack runs out.
/// Giving the threads their stack and saying how much it is happen here,
/// in one place, so that the two cannot differ.
///
/// # Errors
/// What the operating system reports when the runtime cannot start.
pub fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(QUERY_THREAD_STACK)
        .on_thread_start(|| urdr_engine::set_thread_stack(QUERY_THREAD_STACK))
        .build()
}

/// Why the server could not start.
#[derive(Debug)]
pub enum ServerError {
    /// Bad configuration or data directory contents.
    Config(String),
    /// An I/O failure.
    Io(String),
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServerError::Config(m) | ServerError::Io(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ServerError {}

/// How often the server logs that it refuses connections, at most.
const REFUSAL_WARNING_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// A bound Ratatoskr listener.
pub struct Server<B> {
    listener: TcpListener,
    acceptor: TlsAcceptor,
    shared: Arc<Shared<B>>,
    gate: Arc<gate::Gate>,
}

impl<B> fmt::Debug for Server<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("listener", &self.listener)
            .finish_non_exhaustive()
    }
}

impl<B: Backend> Server<B> {
    /// Binds `addr` (port 0 picks a free port).
    pub async fn bind(
        addr: SocketAddr,
        tls: Arc<rustls::ServerConfig>,
        shared: Shared<B>,
    ) -> Result<Self, ServerError> {
        let listener = TcpListener::bind(addr)
            .await
            .map_err(|e| ServerError::Io(format!("cannot listen on {addr}: {e}")))?;
        // HTTP API requests go to the request log and the metrics, as
        // Ratatoskr requests do (decision `http-scope`).
        let mut shared = shared;
        if let Some(http) = shared.http.take() {
            let log = Arc::clone(&shared.log);
            shared.http = Some(http.observed(Arc::new(move |r| log.record_http(r))));
        }
        let gate = gate::Gate::new(
            shared.limits.max_connections,
            shared.limits.max_connections_per_address,
        );
        Ok(Self {
            listener,
            acceptor: TlsAcceptor::from(tls),
            shared: Arc::new(shared),
            gate,
        })
    }

    /// The address the server listens on.
    pub fn local_addr(&self) -> Result<SocketAddr, ServerError> {
        self.listener
            .local_addr()
            .map_err(|e| ServerError::Io(e.to_string()))
    }

    /// Accepts connections until the task is dropped.
    ///
    /// A connection over [`Limits::max_connections`] or
    /// [`Limits::max_connections_per_address`] is closed at once, before
    /// the TLS handshake (see [`gate`]).
    pub async fn run(self) {
        let mut warned: Option<std::time::Instant> = None;
        loop {
            let (tcp, peer) = match self.listener.accept().await {
                Ok(accepted) => accepted,
                Err(e) => {
                    // Out of file descriptors or similar: back off briefly.
                    tracing::warn!("cannot accept a connection: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
            };
            let pass = match self.gate.enter(peer.ip()) {
                Ok(pass) => pass,
                Err(refused) => {
                    drop(tcp);
                    if warned.is_none_or(|w| w.elapsed() >= REFUSAL_WARNING_EVERY) {
                        warned = Some(std::time::Instant::now());
                        match refused {
                            gate::Refused::Full => tracing::warn!(
                                "refusing connections: {} are open, the most allowed (max_connections)",
                                self.gate.open()
                            ),
                            gate::Refused::Address => tracing::warn!(
                                "refusing connections from {}: it has {} open, the most one address may (max_connections_per_address)",
                                peer.ip(),
                                self.shared.limits.max_connections_per_address
                            ),
                        }
                    }
                    continue;
                }
            };
            let _ = tcp.set_nodelay(true);
            let acceptor = self.acceptor.clone();
            let shared = Arc::clone(&self.shared);
            tokio::spawn(async move {
                // Held until the connection ends.
                let _pass = pass;
                let handshake = acceptor.accept(tcp);
                let Ok(Ok(stream)) =
                    tokio::time::timeout(shared.limits.handshake_timeout, handshake).await
                else {
                    return;
                };
                let counters = Arc::clone(shared.log.metrics());
                if stream.get_ref().1.alpn_protocol() != Some(tls::ALPN) {
                    // `http/1.1` or no ALPN: HTTP, so far only the
                    // WebSocket upgrade.
                    let _open = counters.connection(metrics::Transport::Http);
                    websocket::serve(stream, peer.ip(), shared).await;
                    return;
                }
                let mut exporter = [0u8; TLS_EXPORTER_LEN];
                let binding = match stream.get_ref().1.export_keying_material(
                    &mut exporter,
                    TLS_EXPORTER_LABEL,
                    Some(&[]),
                ) {
                    Ok(_) => ChannelBinding::TlsExporter(exporter.to_vec()),
                    Err(_) => ChannelBinding::None,
                };
                let _open = counters.connection(metrics::Transport::Ratatoskr);
                connection::serve_connection(stream, binding, Some(peer.ip()), shared).await;
            });
        }
    }
}
