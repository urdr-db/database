//! Rust client for the Ratatoskr protocol (`spec/protocol`).
//!
//! Layer: 7. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! **Unstable.** This API will change without notice until Urdr 1.0
//! (architecture invariant 20).
//!
//! [`Client::connect`] opens a TLS 1.3 connection, negotiates the protocol
//! and logs in with SCRAM-SHA-256-PLUS, checking the server's signature
//! before anything else is sent. After that the client runs one request at
//! a time: queries, databases, collections, listings, full-text indexes, documents,
//! users, roles and grants, backups, the server log and metrics, and the
//! sites schemas are downloaded from. [`Client::begin`] opens a [`Transaction`]
//! whose steps are saved together or not at all (protocol 1.2). New passwords are turned into SCRAM credentials here and never
//! sent (decision 50).
//!
//! ```no_run
//! # async fn demo() -> Result<(), urdr_client::ClientError> {
//! use urdr_client::{Client, ConnectOptions, Query};
//!
//! let mut db = Client::connect(&ConnectOptions {
//!     ca_pem: Some(std::fs::read("urdr-data/tls/server.crt")?),
//!     ..ConnectOptions::new("localhost:7878", "admin", "a long passphrase")
//! })
//! .await?;
//! db.create_database("dict").await?;
//! let result = db.query(&Query::new("1 + 1")).await?;
//! assert_eq!(result.items[0].text(), "2");
//! # Ok(()) }
//! ```
#![forbid(unsafe_code)]

mod backup;
mod error;
mod export;
mod grant;
mod import;
mod stream;
mod transaction;

use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use urdr_protocol::{
    BINARY_STORE_MINOR, CHECK_INDEXES_MINOR, CONDITIONAL_STORE_MINOR, DEFAULT_MAX_FRAME_SIZE,
    DESCRIBE_SCHEMA_MINOR, FULLTEXT_LEMMAS_MINOR, Frame, HANDSHAKE_MAX_FRAME_SIZE,
    INDEX_ADMIN_MINOR, LIMITS_MINOR, LIST_IN_TRANSACTION_MINOR, METRICS_MINOR, Message,
    SANDBOX_MINOR, SCHEMAS_MINOR, TOKENS_MINOR, TRANSFORM_MINOR, VALIDATE_MINOR,
};
use urdr_security::scram::{
    ChannelBinding, DEFAULT_ITERATIONS, ScramClient, ScramCredential, TLS_EXPORTER_LABEL,
    TLS_EXPORTER_LEN,
};

pub use backup::{BACKUP_PIECE, DownloadedBackup};
pub use error::{ClientError, ServerError};
pub use export::{
    ExportReport, MANIFEST_FORMAT, MANIFEST_NAME, MANIFEST_VERSION, Manifest, ManifestEntry,
    ManifestIndexes, export_file_name, read_manifest,
};
pub use grant::{Grant, Holder, Privilege, Privileges, RoleInfo, UserInfo};
pub use import::{
    BULK_IMPORT_BYTES, Bulk, COMPACT_AFTER_IMPORT_BYTES, Compaction, IMPORT_BINARY_EXTENSIONS,
    IMPORT_XML_EXTENSIONS, ImportFiles, ImportKind, ImportOptions, ImportReport, import_kind,
    import_kind_with, is_exist_contents,
};
pub use stream::{CANCELLED, QueryStream};
pub use transaction::Transaction;
pub use urdr_protocol::v1;

/// ALPN protocol id of Ratatoskr 1.
pub const ALPN: &[u8] = b"ratatoskr/1";

/// Default server port.
pub const DEFAULT_PORT: u16 = 7878;

/// The login with a token (spec/protocol §3).
const TOKEN_MECHANISM: &str = "TOKEN";

/// Shortest password accepted for a new credential, in characters.
pub const MIN_PASSWORD_LEN: usize = 8;

/// How to reach and log in to a server.
#[derive(Clone)]
pub struct ConnectOptions {
    /// `host:port`, or a host name for the default port.
    pub address: String,
    /// The name the certificate must carry; empty means the host of
    /// `address`.
    pub server_name: String,
    /// PEM certificates to trust instead of the system's roots, such as a
    /// server's self-signed `server.crt`.
    pub ca_pem: Option<Vec<u8>>,
    /// User name.
    pub username: String,
    /// Password; used for SCRAM only, never sent.
    pub password: String,
    /// A login token from [`Client::create_token`] or the HTTP API: when
    /// set, the client logs in with it (`TOKEN`, protocol 1.9) instead of
    /// the password (decision `login-tokens`).
    pub token: Option<String>,
    /// Largest frame payload this client accepts; 0 means 16 MiB.
    pub max_frame_size: u32,
    /// Client name sent in `Hello`.
    pub client_name: String,
    /// How long to wait for the server while connecting and logging in
    /// before giving up. A request has no limit of its own here: building
    /// the indexes of a big import, a backup or a long query may leave the
    /// server silent for minutes. Limit a query with
    /// [`Query::timeout_ms`]; a server that is gone is noticed by the
    /// connection's keep-alive probes.
    pub timeout: Duration,
}

impl std::fmt::Debug for ConnectOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectOptions")
            .field("address", &self.address)
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

impl ConnectOptions {
    /// Options with the defaults: system roots, 16 MiB frames, 30 s.
    pub fn new(address: &str, username: &str, password: &str) -> Self {
        Self {
            address: address.into(),
            server_name: String::new(),
            ca_pem: None,
            username: username.into(),
            password: password.into(),
            token: None,
            max_frame_size: 0,
            client_name: "urdr-client".into(),
            timeout: Duration::from_secs(30),
        }
    }
}

/// A query and how to run it. Build with [`Query::new`] and set fields.
#[derive(Clone, Debug, Default)]
pub struct Query {
    /// The protocol message; every field of `Execute` is available.
    pub execute: v1::Execute,
}

impl Query {
    /// An XQuery query with the server's defaults.
    pub fn new(query: &str) -> Self {
        Self {
            execute: v1::Execute {
                query: query.into(),
                ..v1::Execute::default()
            },
        }
    }

    /// Runs against a stored document as the context item.
    #[must_use]
    pub fn context(mut self, database: &str, path: &str) -> Self {
        self.execute.context_database = database.into();
        self.execute.context_path = path.into();
        self
    }

    /// Serializes results with `method`.
    #[must_use]
    pub fn output(mut self, method: v1::OutputMethod) -> Self {
        self.execute
            .output
            .get_or_insert_with(Default::default)
            .method = method.into();
        self
    }

    /// Sets a serialization parameter from XSLT and XQuery Serialization
    /// 3.1, such as `indent` = `no`. It wins over the query prolog's
    /// output declarations; a later parameter of the same name wins over
    /// an earlier one.
    #[must_use]
    pub fn parameter(mut self, name: &str, value: &str) -> Self {
        self.execute
            .output
            .get_or_insert_with(Default::default)
            .parameters
            .push(v1::SerializationParameter {
                name: name.into(),
                value: value.into(),
            });
        self
    }

    /// Runs the text as `language`, XQuery unless set.
    #[must_use]
    pub fn language(mut self, language: v1::QueryLanguage) -> Self {
        self.execute.language = language.into();
        self
    }

    /// Asks for a language version such as `"3.1"`; empty means the server
    /// default. A version declaration in the query prolog wins.
    #[must_use]
    pub fn language_version(mut self, version: &str) -> Self {
        self.execute.language_version = version.into();
        self
    }

    /// Stops the query on the server after `ms` milliseconds.
    #[must_use]
    pub fn timeout_ms(mut self, ms: u32) -> Self {
        self.execute.timeout_ms = ms;
        self
    }

    /// Lets the query run the turns of its loops on at most `threads`
    /// threads; 0, the default, for the server's number (protocol 1.16;
    /// an older server ignores it). The server's own number is the most
    /// a query gets: this can lower it, never raise it. The result is
    /// the same for every number.
    #[must_use]
    pub fn cores(mut self, threads: u32) -> Self {
        self.execute.cores = threads;
        self
    }

    /// Asks for the query's plan instead of its result: see
    /// [`Client::explain`].
    #[must_use]
    pub fn explain(mut self, on: bool) -> Self {
        self.execute.explain = on;
        self
    }

    /// Binds an external variable with no namespace.
    #[must_use]
    pub fn variable(mut self, name: &str, items: Vec<v1::value_item::Kind>) -> Self {
        self.execute.variables.push(v1::ExternalVariable {
            namespace_uri: String::new(),
            local_name: name.into(),
            value: Some(v1::Value {
                items: items
                    .into_iter()
                    .map(|k| v1::ValueItem { kind: Some(k) })
                    .collect(),
            }),
        });
        self
    }
}

/// A stylesheet run (decision `transform-request`). Build with
/// [`Transform::stored`] or [`Transform::sent`] and set the source.
#[derive(Clone, Debug, Default)]
pub struct Transform {
    /// The protocol message; every field of `Transform` is available.
    pub message: v1::Transform,
}

impl Transform {
    /// Runs the stylesheet stored at `path` of `database`.
    pub fn stored(database: &str, path: &str) -> Self {
        Self {
            message: v1::Transform {
                stylesheet_database: database.into(),
                stylesheet_path: path.into(),
                ..v1::Transform::default()
            },
        }
    }

    /// Runs the stylesheet `text`, as if stored at `path` of `database`:
    /// its imports resolve against that path.
    pub fn sent(database: &str, path: &str, text: &[u8]) -> Self {
        let mut t = Self::stored(database, path);
        t.message.stylesheet_text = text.to_vec();
        t
    }

    /// Runs over the stored document `path` of `database`.
    #[must_use]
    pub fn source(mut self, database: &str, path: &str) -> Self {
        self.message.source_database = database.into();
        self.message.source_path = path.into();
        self
    }

    /// Runs over the document `text`, sent with the request.
    #[must_use]
    pub fn source_text(mut self, text: &[u8]) -> Self {
        self.message.source_text = text.to_vec();
        self
    }

    /// Sets a stylesheet parameter with no namespace.
    #[must_use]
    pub fn param(mut self, name: &str, items: Vec<v1::value_item::Kind>) -> Self {
        self.message.parameters.push(v1::ExternalVariable {
            namespace_uri: String::new(),
            local_name: name.into(),
            value: Some(v1::Value {
                items: items
                    .into_iter()
                    .map(|k| v1::ValueItem { kind: Some(k) })
                    .collect(),
            }),
        });
        self
    }

    /// Calls the named template `name` (`local` or `Q{uri}local`).
    #[must_use]
    pub fn initial_template(mut self, name: &str) -> Self {
        self.message.initial_template = name.into();
        self
    }

    /// Applies templates in mode `name` (`local` or `Q{uri}local`).
    #[must_use]
    pub fn initial_mode(mut self, name: &str) -> Self {
        self.message.initial_mode = name.into();
        self
    }

    /// Stops the transformation on the server after `ms` milliseconds.
    #[must_use]
    pub fn timeout_ms(mut self, ms: u32) -> Self {
        self.message.timeout_ms = ms;
        self
    }

    /// Lets the transformation run the turns of its loops on at most
    /// `threads` threads; 0, the default, for the server's number
    /// (protocol 1.16; an older server ignores it). As
    /// [`Query::cores`].
    #[must_use]
    pub fn cores(mut self, threads: u32) -> Self {
        self.message.cores = threads;
        self
    }

    /// Checks `xsl:assert` instructions, which are off by default
    /// (protocol 1.12; an older server ignores it).
    #[must_use]
    pub fn assertions(mut self, on: bool) -> Self {
        self.message.assertions = on;
        self
    }
}

/// One result of a transformation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransformResult {
    /// The `href` of its `xsl:result-document`; empty for the principal
    /// result.
    pub href: String,
    /// The output method, such as `html`.
    pub method: String,
    /// The media type, such as `text/html`.
    pub media_type: String,
    /// The character encoding of `data`, such as `UTF-8`.
    pub encoding: String,
    /// The serialized result.
    pub data: Vec<u8>,
}

impl TransformResult {
    /// The result as text (lossy for bytes that are not UTF-8).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.data).into_owned()
    }
}

/// One item of a query result, serialized on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// What kind of item it is.
    pub kind: v1::ItemKind,
    /// For atomic values, the type, such as `xs:integer`.
    pub type_name: String,
    /// The serialized item.
    pub data: Vec<u8>,
}

impl Item {
    /// The item as text (lossy for bytes that are not UTF-8).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.data).into_owned()
    }
}

/// A finished query.
#[derive(Clone, Debug, Default)]
pub struct QueryResult {
    /// The items, in order.
    pub items: Vec<Item>,
    /// Server-side time in microseconds.
    pub elapsed_micros: u64,
    /// How many stored documents an update query created, changed,
    /// renamed or deleted; 0 for other queries, and from servers before
    /// protocol 1.2.
    pub documents_changed: u64,
}

/// A connection that has logged in.
#[derive(Debug)]
pub struct Client {
    stream: TlsStream<TcpStream>,
    buf: Vec<u8>,
    next_id: u32,
    max_frame_size: u32,
    server_max: u32,
    /// The longest silence accepted from the server: a limit while logging
    /// in, none once logged in.
    silence: Option<Duration>,
    user: String,
    welcome: v1::Welcome,
    /// Whether the user agreed to schemas downloaded over plain `http:`.
    allow_http: bool,
    /// Queries whose [`QueryStream`] was dropped before they ended, and
    /// whether their `Cancel` was sent: what the server still sends for
    /// them is skipped.
    abandoned: Vec<(u32, bool)>,
}

impl Client {
    /// Connects, negotiates protocol 1 and logs in.
    pub async fn connect(options: &ConnectOptions) -> Result<Self, ClientError> {
        let address = if options.address.contains(':') {
            options.address.clone()
        } else {
            format!("{}:{DEFAULT_PORT}", options.address)
        };
        let host = address
            .rsplit_once(':')
            .map_or(address.as_str(), |(h, _)| h)
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let name = if options.server_name.is_empty() {
            host
        } else {
            options.server_name.clone()
        };
        let server_name = ServerName::try_from(name.clone())
            .map_err(|_| ClientError::Config(format!("{name:?} is not a valid server name")))?;
        let config = tls_config(options.ca_pem.as_deref())?;
        let timeout = options.timeout;
        let tcp = connect_tcp(&address, timeout).await?;
        // Requests are written in pieces and then answered: without this,
        // the last piece of each can wait for the server's delayed
        // acknowledgement (Nagle's algorithm).
        let _ = tcp.set_nodelay(true);
        // Nothing else notices a server that vanished without closing the
        // connection (a machine switched off, a cable pulled) while a
        // request waits for its answer.
        let _ = socket2::SockRef::from(&tcp).set_tcp_keepalive(&keepalive());
        let stream = within(
            timeout,
            TlsConnector::from(config).connect(server_name, tcp),
        )
        .await?
        .map_err(|e| ClientError::Tls(e.to_string()))?;
        let mut binding = [0u8; TLS_EXPORTER_LEN];
        stream
            .get_ref()
            .1
            .export_keying_material(&mut binding, TLS_EXPORTER_LABEL, Some(&[]))
            .map_err(|e| ClientError::Tls(e.to_string()))?;
        let max_frame_size = if options.max_frame_size == 0 {
            DEFAULT_MAX_FRAME_SIZE
        } else {
            options.max_frame_size
        };
        let mut client = Client {
            stream,
            buf: Vec::new(),
            next_id: 1,
            max_frame_size,
            server_max: HANDSHAKE_MAX_FRAME_SIZE,
            silence: Some(timeout),
            user: String::new(),
            welcome: v1::Welcome::default(),
            allow_http: false,
            abandoned: Vec::new(),
        };
        client.handshake(options, binding.to_vec()).await?;
        client.silence = None;
        Ok(client)
    }

    async fn handshake(
        &mut self,
        options: &ConnectOptions,
        binding: Vec<u8>,
    ) -> Result<(), ClientError> {
        self.send(
            0,
            Message::Hello(v1::Hello {
                versions: vec![urdr_protocol::PROTOCOL_VERSION],
                client_name: options.client_name.clone(),
                client_version: env!("CARGO_PKG_VERSION").into(),
                max_frame_size: self.max_frame_size,
            }),
        )
        .await?;
        let welcome = match self.recv_session().await? {
            Message::Welcome(w) => w,
            other => return Err(unexpected("Welcome", &other)),
        };
        self.server_max = if welcome.max_frame_size == 0 {
            DEFAULT_MAX_FRAME_SIZE
        } else {
            welcome.max_frame_size
        };
        if let Some(token) = &options.token {
            return self.token_login(welcome, token).await;
        }
        let plus = welcome
            .auth_mechanisms
            .iter()
            .any(|m| m == urdr_security::scram::SCRAM_SHA_256_PLUS);
        let binding = if plus {
            ChannelBinding::TlsExporter(binding)
        } else {
            ChannelBinding::NotOffered
        };
        let (scram, first) = ScramClient::start(&options.username, &options.password, binding)
            .map_err(|e| ClientError::Auth(e.to_string()))?;
        self.send(
            0,
            Message::AuthStart(v1::AuthStart {
                mechanism: scram.mechanism().into(),
                initial_response: first,
            }),
        )
        .await?;
        let challenge = match self.recv_session().await? {
            Message::AuthChallenge(c) => c,
            other => return Err(unexpected("AuthChallenge", &other)),
        };
        let (verifier, last) = scram
            .respond(&challenge.data)
            .map_err(|e| ClientError::Auth(e.to_string()))?;
        self.send(0, Message::AuthResponse(v1::AuthResponse { data: last }))
            .await?;
        let ready = match self.recv_session().await? {
            Message::Ready(r) => r,
            other => return Err(unexpected("Ready", &other)),
        };
        verifier.verify(&ready.final_data).map_err(|e| {
            ClientError::Auth(format!(
                "the server could not prove it knows the credential: {e}"
            ))
        })?;
        self.user = ready.user;
        self.welcome = welcome;
        Ok(())
    }

    /// Logs in with a login token. The server sends no proof of its own:
    /// TLS, with the certificate checked, says who it is.
    async fn token_login(&mut self, welcome: v1::Welcome, token: &str) -> Result<(), ClientError> {
        if !welcome.auth_mechanisms.iter().any(|m| m == TOKEN_MECHANISM) {
            return Err(ClientError::Auth(format!(
                "this server does not take login tokens (it needs protocol 1.{TOKENS_MINOR})"
            )));
        }
        self.send(
            0,
            Message::AuthStart(v1::AuthStart {
                mechanism: TOKEN_MECHANISM.into(),
                initial_response: token.as_bytes().to_vec(),
            }),
        )
        .await?;
        let ready = match self.recv_session().await? {
            Message::Ready(r) => r,
            other => return Err(unexpected("Ready", &other)),
        };
        self.user = ready.user;
        self.welcome = welcome;
        Ok(())
    }

    /// The negotiated minor version of protocol 1.
    fn minor(&self) -> u32 {
        self.welcome.version.as_ref().map_or(0, |v| v.minor)
    }

    /// A login token for this connection's user, valid for
    /// `expires_in_seconds` (an hour): it logs in again without the
    /// password, with [`ConnectOptions::token`], and is an HTTP API bearer
    /// token too (decision `login-tokens`). Keep it secret, and end it with
    /// [`Client::revoke_token`] when it is no longer needed.
    pub async fn create_token(&mut self) -> Result<v1::Token, ClientError> {
        if self.minor() < TOKENS_MINOR {
            return Err(ClientError::Config(format!(
                "this server does not offer login tokens (it needs protocol 1.{TOKENS_MINOR})"
            )));
        }
        match self
            .request(Message::CreateToken(v1::CreateToken {}), |m| {
                Err(unexpected("Token", &m))
            })
            .await?
        {
            Message::Token(t) => Ok(t),
            other => Err(unexpected("Token", &other)),
        }
    }

    /// Ends a login token; succeeds also when it had already ended.
    pub async fn revoke_token(&mut self, token: &str) -> Result<(), ClientError> {
        if self.minor() < TOKENS_MINOR {
            return Err(ClientError::Config(format!(
                "this server does not offer login tokens (it needs protocol 1.{TOKENS_MINOR})"
            )));
        }
        self.resource(Message::RevokeToken(v1::RevokeToken {
            token: token.into(),
        }))
        .await
    }

    /// The logged-in user.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// What the server said about itself.
    pub fn welcome(&self) -> &v1::Welcome {
        &self.welcome
    }

    /// Says goodbye and closes the connection.
    pub async fn close(mut self) -> Result<(), ClientError> {
        self.send(0, Message::Goodbye(v1::Goodbye::default()))
            .await?;
        self.stream
            .shutdown()
            .await
            .map_err(|e| ClientError::Io(e.to_string()))
    }

    async fn send(&mut self, request_id: u32, message: Message) -> Result<(), ClientError> {
        // Queries given up on are cancelled before anything else is sent.
        while let Some(at) = self.abandoned.iter().position(|(_, sent)| !sent) {
            self.abandoned[at].1 = true;
            let id = self.abandoned[at].0;
            self.send_frame(id, Message::Cancel(v1::Cancel {})).await?;
        }
        self.send_frame(request_id, message).await
    }

    async fn send_frame(&mut self, request_id: u32, message: Message) -> Result<(), ClientError> {
        let bytes = Frame::new(request_id, message)
            .to_bytes(self.server_max)
            .map_err(|e| ClientError::Protocol(e.to_string()))?;
        // TLS can keep the end of the frame buffered when the socket is
        // full, and `write_all` returns once the plaintext is accepted:
        // without the flush the server may never get the whole frame, and
        // both sides wait (seen on Windows, whose socket buffers are small).
        let io = |e: std::io::Error| ClientError::Io(e.to_string());
        self.stream.write_all(&bytes).await.map_err(io)?;
        self.stream.flush().await.map_err(io)
    }

    async fn recv(&mut self) -> Result<Frame, ClientError> {
        loop {
            if let Some((frame, used)) = Frame::decode(&self.buf, self.max_frame_size)
                .map_err(|e| ClientError::Protocol(e.to_string()))?
            {
                self.buf.drain(..used);
                // The rest of a query given up on is skipped, until its
                // last frame.
                if let Some(at) = self
                    .abandoned
                    .iter()
                    .position(|(id, _)| *id == frame.request_id)
                {
                    if matches!(frame.message, Message::ResultEnd(_) | Message::Error(_)) {
                        self.abandoned.swap_remove(at);
                    }
                    continue;
                }
                return Ok(frame);
            }
            let mut chunk = vec![0u8; 64 * 1024];
            let read = self.stream.read(&mut chunk);
            let n = match self.silence {
                Some(limit) => within(limit, read).await?,
                None => read.await,
            }
            .map_err(|e| ClientError::Io(e.to_string()))?;
            if n == 0 {
                return Err(ClientError::Closed);
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    /// The next session frame; a server `Error` becomes [`ClientError::Server`].
    async fn recv_session(&mut self) -> Result<Message, ClientError> {
        match self.recv().await?.message {
            Message::Error(e) => Err(ClientError::Server(ServerError::from(e))),
            m => Ok(m),
        }
    }

    fn allocate_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).unwrap_or(1);
        id
    }

    /// Sends `message` as a new request and passes every answer frame to
    /// `each` until the request ends with `ResultEnd` or `ResourceDone`.
    async fn request(
        &mut self,
        message: Message,
        mut each: impl FnMut(Message) -> Result<(), ClientError>,
    ) -> Result<Message, ClientError> {
        let id = self.allocate_id();
        self.send(id, message).await?;
        self.finish(id, &mut each).await
    }

    async fn finish(
        &mut self,
        id: u32,
        each: &mut impl FnMut(Message) -> Result<(), ClientError>,
    ) -> Result<Message, ClientError> {
        loop {
            let frame = self.recv().await?;
            if frame.request_id != id {
                if let Message::Error(e) = frame.message {
                    return Err(ClientError::Server(ServerError::from(e)));
                }
                continue;
            }
            match frame.message {
                Message::Error(e) => return Err(ClientError::Server(ServerError::from(e))),
                m @ (Message::ResultEnd(_)
                | Message::ResourceDone(_)
                | Message::Token(_)
                | Message::DatabaseCompacted(_)
                | Message::IndexesChecked(_)
                | Message::DatabaseBackedUp(_)) => return Ok(m),
                m => each(m)?,
            }
        }
    }

    async fn resource(&mut self, message: Message) -> Result<(), ClientError> {
        self.request(message, |m| Err(unexpected("ResourceDone", &m)))
            .await
            .map(drop)
    }

    /// The plan the server would run `query` with, as indented text, one
    /// operator per line, without running it (decision 58). The text is
    /// for people; its wording may change between server versions.
    pub async fn explain(&mut self, query: &Query) -> Result<String, ClientError> {
        let query = query.clone().explain(true);
        let result = self.query(&query).await?;
        Ok(result.items.iter().map(Item::text).collect())
    }

    /// Runs a query and collects its items. An update query's changes are
    /// saved before the result comes back.
    pub async fn query(&mut self, query: &Query) -> Result<QueryResult, ClientError> {
        self.query_in(query, 0).await
    }

    /// Runs a query in transaction `txn`, or on its own for 0.
    pub(crate) async fn query_in(
        &mut self,
        query: &Query,
        txn: u64,
    ) -> Result<QueryResult, ClientError> {
        let mut items: Vec<Item> = Vec::new();
        let mut open = false;
        let execute = v1::Execute {
            transaction: txn,
            ..query.execute.clone()
        };
        let end = self
            .request(Message::Execute(execute), |m| {
                let Message::ResultChunk(chunk) = m else {
                    return Err(unexpected("ResultChunk", &m));
                };
                for piece in chunk.items {
                    match items.last_mut() {
                        Some(last) if open => last.data.extend_from_slice(&piece.data),
                        _ => items.push(Item {
                            kind: piece.kind(),
                            type_name: piece.type_name,
                            data: piece.data,
                        }),
                    }
                    open = piece.continued;
                }
                Ok(())
            })
            .await?;
        let (elapsed_micros, documents_changed) = match end {
            Message::ResultEnd(e) => (e.elapsed_micros, e.documents_changed),
            _ => (0, 0),
        };
        Ok(QueryResult {
            items,
            elapsed_micros,
            documents_changed,
        })
    }

    /// Runs an XSLT stylesheet and collects its results: the principal
    /// result first, then each `xsl:result-document` (decision
    /// `transform-request`). Nothing is stored.
    pub async fn transform(
        &mut self,
        transform: &Transform,
    ) -> Result<Vec<TransformResult>, ClientError> {
        self.transform_with_messages(transform, &mut Vec::new())
            .await
    }

    /// Runs an XSLT stylesheet as [`transform`](Self::transform) does,
    /// and adds the texts of its messages to `messages`: the output of
    /// each `xsl:message`, and of each failed `xsl:assert`, as XML, in the
    /// order the stylesheet made them. They are added also when the
    /// transformation fails, so the message of a terminating
    /// `xsl:message` says why. A server before protocol 1.12 sends none.
    pub async fn transform_with_messages(
        &mut self,
        transform: &Transform,
        messages: &mut Vec<String>,
    ) -> Result<Vec<TransformResult>, ClientError> {
        // Transform came with protocol 1.1; an older server would end the
        // connection over a frame type it does not know.
        let negotiated = self.welcome.version.unwrap_or_default();
        if negotiated.major == 1 && negotiated.minor < TRANSFORM_MINOR {
            return Err(ClientError::Config(format!(
                "the server speaks protocol {}.{}, which cannot run stylesheets; \
                 it needs 1.{TRANSFORM_MINOR}",
                negotiated.major, negotiated.minor
            )));
        }
        let mut results: Vec<TransformResult> = Vec::new();
        let mut open = false;
        self.request(Message::Transform(transform.message.clone()), |m| {
            let o = match m {
                Message::TransformOutput(o) => o,
                Message::TransformMessage(t) => {
                    messages.push(t.text);
                    return Ok(());
                }
                m => return Err(unexpected("TransformOutput", &m)),
            };
            match results.last_mut() {
                Some(last) if open => last.data.extend_from_slice(&o.data),
                _ => results.push(TransformResult {
                    href: o.href,
                    method: o.method,
                    media_type: o.media_type,
                    encoding: o.encoding,
                    data: o.data,
                }),
            }
            open = o.continued;
            Ok(())
        })
        .await?;
        Ok(results)
    }

    /// Creates a database.
    pub async fn create_database(&mut self, name: &str) -> Result<(), ClientError> {
        self.resource(Message::CreateDatabase(v1::CreateDatabase {
            name: name.into(),
        }))
        .await
    }

    /// Compacts a database: the server copies the newest version of every
    /// record, packed, into fresh files that replace the old ones, so the
    /// files shrink to what the data needs (decision 77). Reads and writes
    /// go on meanwhile. Refused while a transaction is open. Needs `manage`
    /// on the database. Returns the records copied and the data file's size
    /// before and after.
    pub async fn compact_database(
        &mut self,
        name: &str,
    ) -> Result<v1::DatabaseCompacted, ClientError> {
        let message = Message::CompactDatabase(v1::CompactDatabase { name: name.into() });
        match self
            .request(message, |m| Err(unexpected("DatabaseCompacted", &m)))
            .await?
        {
            Message::DatabaseCompacted(r) => Ok(r),
            m => Err(unexpected("DatabaseCompacted", &m)),
        }
    }

    /// Checks every index of a database (protocol 1.21, decision
    /// `index-check`): the server reads every document, works out the
    /// entries it should have in each index, and compares them with those
    /// stored. Changes nothing, and reads and writes go on meanwhile. In a
    /// sound database `problem_count` is 0. Needs `manage` on the
    /// database.
    pub async fn check_indexes(&mut self, name: &str) -> Result<v1::IndexesChecked, ClientError> {
        if self.minor() < CHECK_INDEXES_MINOR {
            return Err(ClientError::Config(format!(
                "this server cannot check indexes (it needs protocol 1.{CHECK_INDEXES_MINOR})"
            )));
        }
        let message = Message::CheckIndexes(v1::CheckIndexes { name: name.into() });
        match self
            .request(message, |m| Err(unexpected("IndexesChecked", &m)))
            .await?
        {
            Message::IndexesChecked(r) => Ok(r),
            m => Err(unexpected("IndexesChecked", &m)),
        }
    }

    /// Drops a database with everything in it.
    pub async fn drop_database(&mut self, name: &str) -> Result<(), ClientError> {
        self.resource(Message::DropDatabase(v1::DropDatabase {
            name: name.into(),
        }))
        .await
    }

    /// Creates a collection; its parent must exist.
    pub async fn create_collection(
        &mut self,
        database: &str,
        path: &str,
    ) -> Result<(), ClientError> {
        self.resource(Message::CreateCollection(v1::CreateCollection {
            database: database.into(),
            path: path.into(),
        }))
        .await
    }

    /// Drops a collection with everything in it.
    pub async fn drop_collection(&mut self, database: &str, path: &str) -> Result<(), ClientError> {
        self.resource(Message::DropCollection(v1::DropCollection {
            database: database.into(),
            path: path.into(),
        }))
        .await
    }

    /// Creates a full-text index on a collection, as `index` describes
    /// it: unit paths, inline and skipped elements, and the language.
    /// Fails with `urdr:INDX0001` if the definition is invalid, and with
    /// `urdr:RES0002` if the name is taken.
    pub async fn create_fulltext_index(
        &mut self,
        index: v1::CreateFullTextIndex,
    ) -> Result<(), ClientError> {
        if index.lemmas && self.minor() < FULLTEXT_LEMMAS_MINOR {
            return Err(ClientError::Config(format!(
                "this server builds no full-text index with lemmas (it needs protocol \
                 1.{FULLTEXT_LEMMAS_MINOR})"
            )));
        }
        self.resource(Message::CreateFullTextIndex(index)).await
    }

    /// Drops a full-text index.
    pub async fn drop_fulltext_index(
        &mut self,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), ClientError> {
        self.resource(Message::DropFullTextIndex(v1::DropFullTextIndex {
            database: database.into(),
            collection: collection.into(),
            name: name.into(),
        }))
        .await
    }

    /// Fails unless the server knows index administration (protocol 1.10).
    fn need_index_admin(&self) -> Result<(), ClientError> {
        if self.minor() < INDEX_ADMIN_MINOR {
            return Err(ClientError::Config(format!(
                "this server cannot manage range indexes or collection settings \
                 (it needs protocol 1.{INDEX_ADMIN_MINOR})"
            )));
        }
        Ok(())
    }

    /// Declares a range index on a collection (decision `index-admin`):
    /// the nodes of `index.target`, such as `//entry`, keyed by
    /// `index.fields`, each an expression relative to the node and a type.
    /// The server builds it for the stored documents and keeps it up to
    /// date. Needs `manage` on the collection. Fails with `urdr:INDX0001`
    /// if the definition is invalid or a key fails on a stored document,
    /// and with `urdr:RES0002` if the name is taken.
    pub async fn create_range_index(
        &mut self,
        index: v1::CreateRangeIndex,
    ) -> Result<(), ClientError> {
        self.need_index_admin()?;
        self.resource(Message::CreateRangeIndex(index)).await
    }

    /// Drops a range index. Needs `manage` on the collection.
    pub async fn drop_range_index(
        &mut self,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), ClientError> {
        self.need_index_admin()?;
        self.resource(Message::DropRangeIndex(v1::DropRangeIndex {
            database: database.into(),
            collection: collection.into(),
            name: name.into(),
        }))
        .await
    }

    /// Turns the value index of `collection` on or off (decision
    /// `index-admin`). Off, lookups use the path index at once. On, the
    /// index is built at once when the user has `manage` on the database,
    /// otherwise when the database has been idle for five minutes;
    /// [`list_indexes`](Self::list_indexes) shows it as deferred until
    /// then. Needs `manage` on the collection.
    pub async fn set_value_index(
        &mut self,
        database: &str,
        collection: &str,
        on: bool,
    ) -> Result<(), ClientError> {
        self.need_index_admin()?;
        self.resource(Message::SetCollectionSettings(v1::SetCollectionSettings {
            database: database.into(),
            collection: collection.into(),
            value_index: Some(on),
        }))
        .await
    }

    /// Turns off the value index of `collection` for a big import
    /// (decision `bulk-import`): the documents stored next go in several
    /// times faster, and each is visible at once. Queries in the
    /// collection give the same answers, more slowly, until
    /// [`build_value_indexes`](Self::build_value_indexes). Needs `write`
    /// on the collection.
    pub async fn defer_value_index(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<(), ClientError> {
        self.resource(Message::DeferValueIndex(v1::DeferValueIndex {
            database: database.into(),
            collection: collection.into(),
        }))
        .await
    }

    /// Builds every value index of `database` that
    /// [`defer_value_index`](Self::defer_value_index) turned off, in one
    /// step. Writes to the whole database wait meanwhile, so this needs
    /// `manage` on the database, as compaction does; `collection` names
    /// the collection the import filled.
    pub async fn build_value_indexes(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<(), ClientError> {
        self.resource(Message::BuildValueIndexes(v1::BuildValueIndexes {
            database: database.into(),
            collection: collection.into(),
        }))
        .await
    }

    /// The indexes of `collection`, or of every collection of `database`
    /// the user may read when `collection` is empty, in path order: each
    /// with its value index state, its full-text indexes and (from
    /// protocol 1.10) its range indexes as they were declared (decisions
    /// `list-indexes` and `index-admin`). Needs `read` on the collection.
    pub async fn list_indexes(
        &mut self,
        database: &str,
        collection: &str,
    ) -> Result<Vec<v1::CollectionIndexes>, ClientError> {
        let mut out = Vec::new();
        let msg = Message::ListIndexes(v1::ListIndexes {
            database: database.into(),
            collection: collection.into(),
        });
        self.request(msg, |m| match m {
            Message::IndexList(l) => {
                out.extend(l.collections);
                Ok(())
            }
            m => Err(unexpected("IndexList", &m)),
        })
        .await?;
        Ok(out)
    }

    /// The server log's entries newer than `after`: at most `limit` of
    /// them (0: every entry the server keeps), the newest, in id order;
    /// and the id of the newest entry the server has, which is lower than
    /// `after` once the server has restarted (decision `server-log`).
    /// Only administrators may read it.
    pub async fn read_server_log(
        &mut self,
        after: u64,
        limit: u32,
    ) -> Result<(Vec<v1::ServerLogEntry>, u64), ClientError> {
        let mut entries = Vec::new();
        let mut last_id = 0;
        let msg = Message::ReadServerLog(v1::ReadServerLog { after, limit });
        self.request(msg, |m| match m {
            Message::ServerLog(l) => {
                entries.extend(l.entries);
                last_id = l.last_id;
                Ok(())
            }
            m => Err(unexpected("ServerLog", &m)),
        })
        .await?;
        Ok((entries, last_id))
    }

    /// Backs up a database into the server's backups folder: a packed
    /// copy of its newest committed data, taken at one moment (decision
    /// `database-backup`). Reads and writes go on meanwhile. Needs `manage` on the database. Fails with `urdr:NIMP0001` when
    /// the server keeps no backups.
    pub async fn backup_database(&mut self, name: &str) -> Result<v1::BackupInfo, ClientError> {
        let message = Message::BackupDatabase(v1::BackupDatabase { name: name.into() });
        match self
            .request(message, |m| Err(unexpected("DatabaseBackedUp", &m)))
            .await?
        {
            Message::DatabaseBackedUp(v1::DatabaseBackedUp {
                backup: Some(backup),
                ..
            }) => Ok(backup),
            m => Err(unexpected("DatabaseBackedUp", &m)),
        }
    }

    /// The backups this user may see, of `database` or of every database
    /// when it is empty, by database name, then id. An administrator sees
    /// every backup; any other user those of the databases they may
    /// manage.
    pub async fn list_backups(
        &mut self,
        database: &str,
    ) -> Result<Vec<v1::BackupInfo>, ClientError> {
        let mut out = Vec::new();
        let msg = Message::ListBackups(v1::ListBackups {
            database: database.into(),
        });
        self.request(msg, |m| match m {
            Message::BackupList(l) => {
                out.extend(l.backups);
                Ok(())
            }
            m => Err(unexpected("BackupList", &m)),
        })
        .await?;
        Ok(out)
    }

    /// Creates database `name` from backup `id` of `database`. `name` must
    /// not exist: a restore never replaces a database, so drop it first to
    /// put a backup in its place. Grants are not restored; the caller gets
    /// `manage` on the new database. Administrators only.
    pub async fn restore_database(
        &mut self,
        database: &str,
        id: &str,
        name: &str,
    ) -> Result<(), ClientError> {
        self.resource(Message::RestoreDatabase(v1::RestoreDatabase {
            database: database.into(),
            id: id.into(),
            name: name.into(),
        }))
        .await
    }

    /// Deletes backup `id` of `database`. Administrators only.
    pub async fn delete_backup(&mut self, database: &str, id: &str) -> Result<(), ClientError> {
        self.resource(Message::DeleteBackup(v1::DeleteBackup {
            database: database.into(),
            id: id.into(),
        }))
        .await
    }

    /// What the server has counted since it started (protocol 1.3,
    /// decision `server-metrics`): connections, requests and logins by
    /// outcome with their durations, HTTP API requests by status, and each
    /// database's size. Only administrators may read them; a successful
    /// read is not logged, so polling is fine.
    pub async fn read_metrics(&mut self) -> Result<v1::Metrics, ClientError> {
        if self.minor() < METRICS_MINOR {
            return Err(ClientError::Config(format!(
                "this server does not offer metrics (it needs protocol 1.{METRICS_MINOR})"
            )));
        }
        let mut metrics = None;
        self.request(Message::ReadMetrics(v1::ReadMetrics {}), |m| match m {
            Message::Metrics(m) => {
                metrics = Some(m);
                Ok(())
            }
            m => Err(unexpected("Metrics", &m)),
        })
        .await?;
        metrics.ok_or_else(|| ClientError::Protocol("the server sent no metrics".into()))
    }

    /// The sites the server downloads schemas from and the copies it keeps
    /// (protocol 1.4, decision `schema-sources`). Any user may list them.
    pub async fn list_schemas(&mut self) -> Result<v1::SchemaState, ClientError> {
        self.manage_schemas(v1::SchemaAction::List, "", &[]).await
    }

    /// Adds a site schemas may be downloaded from: `tei-c.org`,
    /// `*.example.org` (subdomains only), optionally with `:PORT`. It
    /// applies at once, for every user and client. Administrators only;
    /// addresses inside the server's own network stay refused whatever the
    /// list says. Fails with `urdr:RES0003` for a malformed site.
    pub async fn add_schema_site(&mut self, site: &str) -> Result<v1::SchemaState, ClientError> {
        self.manage_schemas(v1::SchemaAction::AddSite, site, &[])
            .await
    }

    /// Removes a site an administrator added. Sites from the server's
    /// configuration fail with `urdr:PERM0001`. Administrators only.
    pub async fn remove_schema_site(&mut self, site: &str) -> Result<v1::SchemaState, ClientError> {
        self.manage_schemas(v1::SchemaAction::RemoveSite, site, &[])
            .await
    }

    /// Downloads the copies at `urls` again, or every copy when `urls` is
    /// empty. A failed download keeps the old copy and fails with
    /// `urdr:SCHM0001`. Administrators only.
    pub async fn refresh_schemas(
        &mut self,
        urls: &[String],
    ) -> Result<v1::SchemaState, ClientError> {
        self.manage_schemas(v1::SchemaAction::Refresh, "", urls)
            .await
    }

    /// Removes the copies at `urls`; the next use downloads them again.
    /// Administrators only.
    pub async fn forget_schemas(
        &mut self,
        urls: &[String],
    ) -> Result<v1::SchemaState, ClientError> {
        self.manage_schemas(v1::SchemaAction::Forget, "", urls)
            .await
    }

    async fn manage_schemas(
        &mut self,
        action: v1::SchemaAction,
        site: &str,
        urls: &[String],
    ) -> Result<v1::SchemaState, ClientError> {
        if self.minor() < SCHEMAS_MINOR {
            return Err(ClientError::Config(format!(
                "this server cannot manage schemas (it needs protocol 1.{SCHEMAS_MINOR})"
            )));
        }
        let mut state = None;
        let msg = Message::ManageSchemas(v1::ManageSchemas {
            action: action as i32,
            site: site.into(),
            urls: urls.to_vec(),
        });
        self.request(msg, |m| match m {
            Message::SchemaState(s) => {
                state = Some(s);
                Ok(())
            }
            m => Err(unexpected("SchemaState", &m)),
        })
        .await?;
        state.ok_or_else(|| ClientError::Protocol("the server sent no schema state".into()))
    }

    /// What is open to queries outside the database: the folder roots,
    /// the folders and hosts of the server's configuration and those
    /// administrators added (protocol 1.15). Administrators see
    /// everything; a user with the `files` grant sees the folders, one
    /// with `network` the hosts.
    pub async fn list_sandbox(&mut self) -> Result<v1::SandboxState, ClientError> {
        self.manage_sandbox(v1::SandboxAction::List, "", false, "")
            .await
    }

    /// Opens `folder`, an existing folder under one of the server's folder
    /// roots, to queries: for reading, or for writing too with `writable`.
    /// For a folder already opened, sets `writable`. It applies at once
    /// and the server keeps it. Administrators only; a folder under no
    /// root fails with `urdr:RES0003`.
    pub async fn open_folder(
        &mut self,
        folder: &str,
        writable: bool,
    ) -> Result<v1::SandboxState, ClientError> {
        self.manage_sandbox(v1::SandboxAction::AddFolder, folder, writable, "")
            .await
    }

    /// Closes a folder an administrator opened. One of the server's
    /// configuration fails with `urdr:PERM0001`. Administrators only.
    pub async fn close_folder(&mut self, folder: &str) -> Result<v1::SandboxState, ClientError> {
        self.manage_sandbox(v1::SandboxAction::RemoveFolder, folder, false, "")
            .await
    }

    /// Opens a host to queries: `example.org`, `*.example.org`, optionally
    /// with `:PORT`, or `http://name[:PORT]` for plain `http:` too. It
    /// applies at once and the server keeps it. Administrators only.
    pub async fn open_host(&mut self, host: &str) -> Result<v1::SandboxState, ClientError> {
        self.manage_sandbox(v1::SandboxAction::AddHost, "", false, host)
            .await
    }

    /// Closes a host an administrator opened. One of the server's
    /// configuration fails with `urdr:PERM0001`. Administrators only.
    pub async fn close_host(&mut self, host: &str) -> Result<v1::SandboxState, ClientError> {
        self.manage_sandbox(v1::SandboxAction::RemoveHost, "", false, host)
            .await
    }

    async fn manage_sandbox(
        &mut self,
        action: v1::SandboxAction,
        folder: &str,
        writable: bool,
        host: &str,
    ) -> Result<v1::SandboxState, ClientError> {
        if self.minor() < SANDBOX_MINOR {
            return Err(ClientError::Config(format!(
                "this server cannot list or change what queries may reach \
                 (it needs protocol 1.{SANDBOX_MINOR})"
            )));
        }
        let mut state = None;
        let msg = Message::ManageSandbox(v1::ManageSandbox {
            action: action as i32,
            folder: folder.into(),
            writable,
            host: host.into(),
        });
        self.request(msg, |m| match m {
            Message::SandboxState(s) => {
                state = Some(s);
                Ok(())
            }
            m => Err(unexpected("SandboxState", &m)),
        })
        .await?;
        state.ok_or_else(|| ClientError::Protocol("the server sent no sandbox state".into()))
    }

    /// The most threads one query or transformation may use on this
    /// server, and where the number comes from: the server's
    /// configuration, an administrator, or the default (protocol 1.17,
    /// decision `kept-limits`). Administrators only.
    pub async fn limits(&mut self) -> Result<v1::LimitsState, ClientError> {
        self.manage_limits(v1::LimitsAction::List, 0).await
    }

    /// Sets the most threads one query or transformation may use to
    /// `cores`, from 1 to [`v1::LimitsState::most_query_cores`]. It holds
    /// for every request that starts afterwards, and the server keeps
    /// it. A request can still ask for fewer ([`Query::cores`]).
    /// Administrators only; while the server's configuration names a
    /// number, that one holds and this fails with `urdr:PERM0001`.
    pub async fn set_query_cores(&mut self, cores: u32) -> Result<v1::LimitsState, ClientError> {
        self.manage_limits(v1::LimitsAction::SetQueryCores, cores)
            .await
    }

    /// Forgets the number set with
    /// [`set_query_cores`](Self::set_query_cores), so that the server's
    /// default holds again. Administrators only.
    pub async fn forget_query_cores(&mut self) -> Result<v1::LimitsState, ClientError> {
        self.manage_limits(v1::LimitsAction::ForgetQueryCores, 0)
            .await
    }

    async fn manage_limits(
        &mut self,
        action: v1::LimitsAction,
        query_cores: u32,
    ) -> Result<v1::LimitsState, ClientError> {
        if self.minor() < LIMITS_MINOR {
            return Err(ClientError::Config(format!(
                "this server cannot show or set its limits while it runs \
                 (it needs protocol 1.{LIMITS_MINOR})"
            )));
        }
        let mut state = None;
        let msg = Message::ManageLimits(v1::ManageLimits {
            action: action as i32,
            query_cores,
        });
        self.request(msg, |m| match m {
            Message::LimitsState(s) => {
                state = Some(s);
                Ok(())
            }
            m => Err(unexpected("LimitsState", &m)),
        })
        .await?;
        state.ok_or_else(|| ClientError::Protocol("the server sent no limits".into()))
    }

    /// Stores a document, in pieces if it is larger than a frame. Returns
    /// its new version, an opaque token for
    /// [`store_document_if`](Self::store_document_if).
    pub async fn store_document(
        &mut self,
        database: &str,
        path: &str,
        mode: v1::StoreMode,
        data: &[u8],
    ) -> Result<String, ClientError> {
        self.store_document_if(database, path, mode, data, None)
            .await
    }

    /// Like [`store_document`](Self::store_document), but with `expected`
    /// only if the document is still at that version, as
    /// [`retrieve_document_versioned`](Self::retrieve_document_versioned),
    /// a listing or an earlier store gave it: nobody stored, deleted or
    /// created it since. Otherwise the server stores nothing and answers
    /// `urdr:RES0004` ([`ServerError::is_version_conflict`]). `mode` is
    /// checked first (decision `conditional-store`).
    pub async fn store_document_if(
        &mut self,
        database: &str,
        path: &str,
        mode: v1::StoreMode,
        data: &[u8],
        expected: Option<&str>,
    ) -> Result<String, ClientError> {
        let kind = v1::ResourceKind::Xml;
        self.store_in(database, path, mode, data, expected, kind, 0)
            .await
    }

    /// Stores a binary resource: `data` is kept byte for byte and not
    /// parsed, in pieces if it is larger than a frame (decision
    /// `binary-store`). An XML document and a binary resource share one
    /// name space, so either may replace the other. With `expected`, only
    /// if what is at `path` is still at that version, as for
    /// [`store_document_if`](Self::store_document_if). Returns the new
    /// version. Needs protocol 1.6; an older server would parse the bytes
    /// as XML, so the client refuses.
    pub async fn store_binary_if(
        &mut self,
        database: &str,
        path: &str,
        mode: v1::StoreMode,
        data: &[u8],
        expected: Option<&str>,
    ) -> Result<String, ClientError> {
        let kind = v1::ResourceKind::Binary;
        self.store_in(database, path, mode, data, expected, kind, 0)
            .await
    }

    /// Stores a document or binary resource in transaction `txn`, or on
    /// its own for 0.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn store_in(
        &mut self,
        database: &str,
        path: &str,
        mode: v1::StoreMode,
        data: &[u8],
        expected: Option<&str>,
        kind: v1::ResourceKind,
        txn: u64,
    ) -> Result<String, ClientError> {
        self.check_conditional(expected)?;
        if kind == v1::ResourceKind::Binary {
            self.check_binary()?;
        }
        let id = self
            .send_store(
                database,
                path,
                mode,
                data,
                expected.unwrap_or_default(),
                kind,
                txn,
            )
            .await?;
        match self
            .finish(id, &mut |m| Err(unexpected("ResourceDone", &m)))
            .await?
        {
            Message::ResourceDone(d) => Ok(d.version),
            m => Err(unexpected("ResourceDone", &m)),
        }
    }

    /// Whether [`validate`](Self::validate) and
    /// [`describe_schema`](Self::describe_schema) let the server download
    /// schemas on plain `http:` from listed sites (protocol 1.8, decision
    /// `schema-sources`). Off by default. Turn it on only after the user
    /// agreed, told that such a download can be read and changed on the
    /// way and that the server's copy is then used by everyone. While it
    /// is off, reports list such schemas in `http_schemas`.
    pub fn set_allow_http_schemas(&mut self, agreed: bool) {
        self.allow_http = agreed;
    }

    /// Whether plain `http:` schema downloads are allowed; see
    /// [`set_allow_http_schemas`](Self::set_allow_http_schemas).
    #[must_use]
    pub fn allows_http_schemas(&self) -> bool {
        self.allow_http
    }

    /// Checks `data` against XML Schema as the document `path` of
    /// `database` would be stored, without storing it (decision
    /// `validate-request`). `schema` names the schema, as a path such as
    /// `/archive/letters.xsd` or one relative to `path`; empty, the server
    /// uses the one the document's location hints name. Long texts go in
    /// pieces, as for [`store_document`](Self::store_document).
    pub async fn validate(
        &mut self,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
    ) -> Result<v1::ValidationReport, ClientError> {
        // Validate came with protocol 1.1; an older server would end the
        // connection over a frame type it does not know.
        if self.welcome.version.as_ref().map_or(0, |v| v.minor) < VALIDATE_MINOR {
            return Err(ClientError::Config(
                "this server does not offer Validate (it needs protocol 1.1)".into(),
            ));
        }
        let piece = self.piece_size();
        let mut pieces = data.chunks(piece).peekable();
        let first = pieces.next().unwrap_or(&[]);
        let id = self.allocate_id();
        self.send(
            id,
            Message::Validate(v1::Validate {
                database: database.into(),
                path: path.into(),
                data: first.to_vec(),
                continued: pieces.peek().is_some(),
                schema: schema.into(),
                allow_http: self.allow_http,
            }),
        )
        .await?;
        while let Some(p) = pieces.next() {
            self.send(
                id,
                Message::DocumentData(v1::DocumentData {
                    data: p.to_vec(),
                    continued: pieces.peek().is_some(),
                }),
            )
            .await?;
        }
        let mut report: Option<v1::ValidationReport> = None;
        self.finish(id, &mut |m| match m {
            Message::ValidationReport(r) => {
                match &mut report {
                    None => report = Some(r),
                    Some(all) => all.issues.extend(r.issues),
                }
                Ok(())
            }
            m => Err(unexpected("ValidationReport", &m)),
        })
        .await?;
        report.ok_or_else(|| {
            unexpected(
                "ValidationReport",
                &Message::ResourceDone(v1::ResourceDone::default()),
            )
        })
    }

    /// The schema of `data`, the document `path` of `database` as it would
    /// be stored, as an outline for an editor's suggestions (decision
    /// `describe-schema`): for each element name, the children, attributes
    /// and values the schema allows. `schema` names the schema as for
    /// [`validate`](Self::validate); empty, the document's location hints
    /// do. The outline's frames are joined into one.
    pub async fn describe_schema(
        &mut self,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
    ) -> Result<v1::SchemaOutline, ClientError> {
        // DescribeSchema came with protocol 1.5; an older server would end
        // the connection over a frame type it does not know.
        if self.welcome.version.as_ref().map_or(0, |v| v.minor) < DESCRIBE_SCHEMA_MINOR {
            return Err(ClientError::Config(
                "this server does not offer DescribeSchema (it needs protocol 1.5)".into(),
            ));
        }
        let piece = self.piece_size();
        let mut pieces = data.chunks(piece).peekable();
        let first = pieces.next().unwrap_or(&[]);
        let id = self.allocate_id();
        self.send(
            id,
            Message::DescribeSchema(v1::DescribeSchema {
                database: database.into(),
                path: path.into(),
                data: first.to_vec(),
                continued: pieces.peek().is_some(),
                schema: schema.into(),
                allow_http: self.allow_http,
            }),
        )
        .await?;
        while let Some(p) = pieces.next() {
            self.send(
                id,
                Message::DocumentData(v1::DocumentData {
                    data: p.to_vec(),
                    continued: pieces.peek().is_some(),
                }),
            )
            .await?;
        }
        let mut outline: Option<v1::SchemaOutline> = None;
        self.finish(id, &mut |m| match m {
            Message::SchemaOutline(o) => {
                match &mut outline {
                    None => outline = Some(o),
                    Some(all) => all.elements.extend(o.elements),
                }
                Ok(())
            }
            m => Err(unexpected("SchemaOutline", &m)),
        })
        .await?;
        outline.ok_or_else(|| {
            unexpected(
                "SchemaOutline",
                &Message::ResourceDone(v1::ResourceDone::default()),
            )
        })
    }

    /// Sends a `StoreDocument` request, in pieces, without waiting for its
    /// answer; returns its request ID for [`finish_any`](Self::finish_any).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn send_store(
        &mut self,
        database: &str,
        path: &str,
        mode: v1::StoreMode,
        data: &[u8],
        expected_version: &str,
        kind: v1::ResourceKind,
        txn: u64,
    ) -> Result<u32, ClientError> {
        let piece = self.piece_size();
        let mut pieces = data.chunks(piece).peekable();
        let first = pieces.next().unwrap_or(&[]);
        let id = self.allocate_id();
        self.send(
            id,
            Message::StoreDocument(v1::StoreDocument {
                database: database.into(),
                path: path.into(),
                mode: mode.into(),
                data: first.to_vec(),
                continued: pieces.peek().is_some(),
                expected_version: expected_version.into(),
                transaction: txn,
                kind: kind.into(),
            }),
        )
        .await?;
        while let Some(p) = pieces.next() {
            self.send(
                id,
                Message::DocumentData(v1::DocumentData {
                    data: p.to_vec(),
                    continued: pieces.peek().is_some(),
                }),
            )
            .await?;
        }
        Ok(id)
    }

    /// Waits until one of the requests in `pending`, each answered by
    /// `ResourceDone`, ends; returns its ID and how it ended. Frames of
    /// other requests are skipped, but an `Error` for none of them ends
    /// the wait with that error.
    pub(crate) async fn finish_any(
        &mut self,
        pending: &[u32],
    ) -> Result<(u32, Result<(), ClientError>), ClientError> {
        loop {
            let frame = self.recv().await?;
            let id = frame.request_id;
            let ours = pending.contains(&id);
            match frame.message {
                Message::Error(e) if ours => {
                    return Ok((id, Err(ClientError::Server(ServerError::from(e)))));
                }
                Message::Error(e) => return Err(ClientError::Server(ServerError::from(e))),
                Message::ResourceDone(_) if ours => return Ok((id, Ok(()))),
                m if ours => return Ok((id, Err(unexpected("ResourceDone", &m)))),
                _ => {}
            }
        }
    }

    /// Fetches a stored document. From protocol 1.6 a binary resource is
    /// fetched too, byte for byte; [`retrieve`](Self::retrieve) says which
    /// it is.
    pub async fn retrieve_document(
        &mut self,
        database: &str,
        path: &str,
    ) -> Result<Vec<u8>, ClientError> {
        Ok(self.retrieve_document_versioned(database, path).await?.0)
    }

    /// Fetches a stored document with its version, for a later
    /// [`store_document_if`](Self::store_document_if). Both come from one
    /// snapshot, so the version is that of the bytes returned. A server
    /// older than conditional stores gives an empty version.
    pub async fn retrieve_document_versioned(
        &mut self,
        database: &str,
        path: &str,
    ) -> Result<(Vec<u8>, String), ClientError> {
        let r = self.retrieve_in(database, path, 0).await?;
        Ok((r.data, r.version))
    }

    /// Fetches an XML document or a binary resource exactly as stored,
    /// with its version and which of the two it is (decision
    /// `binary-store`). Before protocol 1.6 the server fetches XML
    /// documents only, and `kind` is unspecified.
    pub async fn retrieve(&mut self, database: &str, path: &str) -> Result<Retrieved, ClientError> {
        self.retrieve_in(database, path, 0).await
    }

    /// Fetches a document as transaction `txn` sees it, or as committed
    /// for 0.
    pub(crate) async fn retrieve_in(
        &mut self,
        database: &str,
        path: &str,
        txn: u64,
    ) -> Result<Retrieved, ClientError> {
        let mut data = Vec::new();
        let done = self
            .request(
                Message::RetrieveDocument(v1::RetrieveDocument {
                    database: database.into(),
                    path: path.into(),
                    transaction: txn,
                }),
                |m| match m {
                    Message::DocumentData(d) => {
                        data.extend_from_slice(&d.data);
                        Ok(())
                    }
                    m => Err(unexpected("DocumentData", &m)),
                },
            )
            .await?;
        match done {
            Message::ResourceDone(d) => Ok(Retrieved {
                data,
                version: d.version,
                kind: v1::ResourceKind::try_from(d.kind).unwrap_or_default(),
            }),
            m => Err(unexpected("ResourceDone", &m)),
        }
    }

    /// Deletes a document.
    pub async fn delete_document(&mut self, database: &str, path: &str) -> Result<(), ClientError> {
        self.delete_document_if(database, path, None).await
    }

    /// Like [`delete_document`](Self::delete_document), but with
    /// `expected` only if the document is still at that version;
    /// `urdr:RES0004` otherwise, also if it no longer exists.
    pub async fn delete_document_if(
        &mut self,
        database: &str,
        path: &str,
        expected: Option<&str>,
    ) -> Result<(), ClientError> {
        self.delete_in(database, path, expected, 0).await
    }

    /// Deletes a document in transaction `txn`, or on its own for 0.
    pub(crate) async fn delete_in(
        &mut self,
        database: &str,
        path: &str,
        expected: Option<&str>,
        txn: u64,
    ) -> Result<(), ClientError> {
        self.check_conditional(expected)?;
        self.resource(Message::DeleteDocument(v1::DeleteDocument {
            database: database.into(),
            path: path.into(),
            expected_version: expected.unwrap_or_default().into(),
            transaction: txn,
        }))
        .await
    }

    /// Refuses an expected version a server too old to check it would
    /// ignore, storing or deleting unchecked.
    fn check_conditional(&self, expected: Option<&str>) -> Result<(), ClientError> {
        let negotiated = self.welcome.version.unwrap_or_default();
        match expected {
            Some("") => Err(ClientError::Config(
                "an expected version may not be empty".into(),
            )),
            Some(_) if negotiated.major == 1 && negotiated.minor < CONDITIONAL_STORE_MINOR => {
                Err(ClientError::Config(format!(
                    "the server speaks protocol {}.{}, which cannot check an expected version; \
                     it needs 1.{CONDITIONAL_STORE_MINOR}",
                    negotiated.major, negotiated.minor
                )))
            }
            _ => Ok(()),
        }
    }

    /// Refuses a binary store a server before protocol 1.6 would take
    /// for XML.
    pub(crate) fn check_binary(&self) -> Result<(), ClientError> {
        let negotiated = self.welcome.version.unwrap_or_default();
        if negotiated.major == 1 && negotiated.minor < BINARY_STORE_MINOR {
            return Err(ClientError::Config(format!(
                "the server speaks protocol {}.{}, which cannot store binary resources; \
                 it needs 1.{BINARY_STORE_MINOR}",
                negotiated.major, negotiated.minor
            )));
        }
        Ok(())
    }

    fn piece_size(&self) -> usize {
        // Room for the message's own fields around the bytes.
        (self.server_max as usize).saturating_sub(1024).max(1024)
    }

    /// Creates a user. Only a SCRAM credential derived here travels.
    pub async fn create_user(&mut self, name: &str, password: &str) -> Result<(), ClientError> {
        let credential = Some(wire_credential(password)?);
        self.resource(Message::CreateUser(v1::CreateUser {
            name: name.into(),
            credential,
        }))
        .await
    }

    /// Changes a user's password; anyone may change their own.
    pub async fn set_password(&mut self, name: &str, password: &str) -> Result<(), ClientError> {
        let credential = Some(wire_credential(password)?);
        self.resource(Message::SetCredential(v1::SetCredential {
            name: name.into(),
            credential,
        }))
        .await
    }

    /// Drops a user.
    pub async fn drop_user(&mut self, name: &str) -> Result<(), ClientError> {
        self.resource(Message::DropUser(v1::DropUser { name: name.into() }))
            .await
    }

    /// Creates a role with no grants.
    pub async fn create_role(&mut self, name: &str) -> Result<(), ClientError> {
        self.resource(Message::CreateRole(v1::CreateRole { name: name.into() }))
            .await
    }

    /// Drops a role, taking it from every user.
    pub async fn drop_role(&mut self, name: &str) -> Result<(), ClientError> {
        self.resource(Message::DropRole(v1::DropRole { name: name.into() }))
            .await
    }

    /// Gives a user a role.
    pub async fn add_role(&mut self, user: &str, role: &str) -> Result<(), ClientError> {
        self.resource(Message::AddRole(v1::AddRole {
            user: user.into(),
            role: role.into(),
        }))
        .await
    }

    /// Takes a role from a user.
    pub async fn remove_role(&mut self, user: &str, role: &str) -> Result<(), ClientError> {
        self.resource(Message::RemoveRole(v1::RemoveRole {
            user: user.into(),
            role: role.into(),
        }))
        .await
    }

    /// Gives a grant to a role or a user.
    pub async fn grant(&mut self, holder: &Holder, grant: &Grant) -> Result<(), ClientError> {
        self.resource(Message::Grant(v1::Grant {
            grant: Some(grant.to_wire()),
            holder: Some(match holder.clone() {
                Holder::Role(r) => v1::grant::Holder::Role(r),
                Holder::User(u) => v1::grant::Holder::User(u),
            }),
        }))
        .await
    }

    /// Removes a grant from a role or a user.
    pub async fn revoke(&mut self, holder: &Holder, grant: &Grant) -> Result<(), ClientError> {
        self.resource(Message::Revoke(v1::Revoke {
            grant: Some(grant.to_wire()),
            holder: Some(match holder.clone() {
                Holder::Role(r) => v1::revoke::Holder::Role(r),
                Holder::User(u) => v1::revoke::Holder::User(u),
            }),
        }))
        .await
    }

    /// The databases the user may read, in name order.
    pub async fn list_databases(&mut self) -> Result<Vec<String>, ClientError> {
        let mut out = Vec::new();
        self.request(Message::ListDatabases(v1::ListDatabases {}), |m| match m {
            Message::ResourceList(l) => {
                out.extend(l.databases);
                Ok(())
            }
            m => Err(unexpected("ResourceList", &m)),
        })
        .await?;
        Ok(out)
    }

    /// What is directly inside a collection, or the top-level collections
    /// of the database when `path` is empty. Only what the user may read is
    /// shown.
    pub async fn list_collection(
        &mut self,
        database: &str,
        path: &str,
    ) -> Result<Listing, ClientError> {
        self.list_collection_in(database, path, 0).await
    }

    /// Lists a collection as transaction `txn` sees it, or as committed
    /// for 0.
    pub(crate) async fn list_collection_in(
        &mut self,
        database: &str,
        path: &str,
        txn: u64,
    ) -> Result<Listing, ClientError> {
        // An older server would list what is committed now, not what the
        // transaction sees.
        if txn != 0 && self.minor() < LIST_IN_TRANSACTION_MINOR {
            return Err(ClientError::Config(format!(
                "this server cannot list in a transaction (it needs protocol \
                 1.{LIST_IN_TRANSACTION_MINOR})"
            )));
        }
        let mut out = Listing::default();
        let msg = Message::ListCollection(v1::ListCollection {
            database: database.into(),
            path: path.into(),
            transaction: txn,
        });
        self.request(msg, |m| match m {
            Message::ResourceList(l) => {
                out.collections.extend(l.collections);
                out.resources.extend(l.resources);
                Ok(())
            }
            m => Err(unexpected("ResourceList", &m)),
        })
        .await?;
        Ok(out)
    }

    /// Every user, `admin` first.
    pub async fn list_users(&mut self) -> Result<Vec<UserInfo>, ClientError> {
        let mut out = Vec::new();
        self.request(Message::ListUsers(v1::ListUsers {}), |m| match m {
            Message::UserList(l) => {
                for u in l.users {
                    out.push(UserInfo::from_wire(u)?);
                }
                Ok(())
            }
            m => Err(unexpected("UserList", &m)),
        })
        .await?;
        Ok(out)
    }

    /// The logged-in user's roles and every grant that applies to them, so a
    /// program can offer only what the user may do. Any user may ask.
    pub async fn privileges(&mut self) -> Result<Privileges, ClientError> {
        let mut out = Privileges {
            user: String::new(),
            roles: Vec::new(),
            grants: Vec::new(),
        };
        let msg = Message::ShowPrivileges(v1::ShowPrivileges {});
        self.request(msg, |m| match m {
            Message::Privileges(p) => {
                if out.user.is_empty() {
                    out.user = p.user;
                    out.roles = p.roles;
                }
                for g in p.grants {
                    out.grants.push(Grant::from_wire(g)?);
                }
                Ok(())
            }
            m => Err(unexpected("Privileges", &m)),
        })
        .await?;
        Ok(out)
    }

    /// Every role but the built-in `admin`.
    pub async fn list_roles(&mut self) -> Result<Vec<RoleInfo>, ClientError> {
        let mut out = Vec::new();
        self.request(Message::ListRoles(v1::ListRoles {}), |m| match m {
            Message::RoleList(l) => {
                for r in l.roles {
                    out.push(RoleInfo::from_wire(r)?);
                }
                Ok(())
            }
            m => Err(unexpected("RoleList", &m)),
        })
        .await?;
        Ok(out)
    }
}

/// One level of a database, as [`Client::list_collection`] returns it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    /// Full paths of the child collections, in name order.
    pub collections: Vec<String>,
    /// The documents and binary resources, in name order.
    pub resources: Vec<v1::ResourceEntry>,
}

/// A stored XML document or binary resource, as [`Client::retrieve`]
/// returns it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Retrieved {
    /// Its bytes, exactly as stored.
    pub data: Vec<u8>,
    /// Its version, for a later conditional store.
    pub version: String,
    /// Whether it is an XML document or a binary resource; unspecified
    /// from a server before protocol 1.6.
    pub kind: v1::ResourceKind,
}

fn wire_credential(password: &str) -> Result<v1::ScramCredential, ClientError> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(ClientError::Config(format!(
            "a password needs at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    let c = ScramCredential::new(password, DEFAULT_ITERATIONS)
        .map_err(|e| ClientError::Config(e.to_string()))?;
    Ok(v1::ScramCredential {
        iterations: c.iterations(),
        salt: c.salt().to_vec(),
        stored_key: c.stored_key().to_vec(),
        server_key: c.server_key().to_vec(),
    })
}

fn tls_config(ca_pem: Option<&[u8]>) -> Result<Arc<rustls::ClientConfig>, ClientError> {
    let mut roots = rustls::RootCertStore::empty();
    match ca_pem {
        Some(pem) => {
            for cert in CertificateDer::pem_slice_iter(pem) {
                let cert =
                    cert.map_err(|e| ClientError::Config(format!("bad CA certificate: {e}")))?;
                roots
                    .add(cert)
                    .map_err(|e| ClientError::Config(format!("bad CA certificate: {e}")))?;
            }
            if roots.is_empty() {
                return Err(ClientError::Config(
                    "the CA file holds no certificate".into(),
                ));
            }
        }
        None => {
            let found = rustls_native_certs::load_native_certs();
            for cert in found.certs {
                let _ = roots.add(cert);
            }
            if roots.is_empty() {
                return Err(ClientError::Config(
                    "no trusted root certificates found on this system; pass a CA file".into(),
                ));
            }
        }
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| ClientError::Tls(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![ALPN.to_vec()];
    Ok(Arc::new(config))
}

/// Connects to the first address of `address` that answers within
/// `limit`. Each attempt gets its share of the time left, so an address
/// that never answers (on Windows, even one that refuses, such as `::1`
/// for `localhost` when the server listens on IPv4 only) does not use up
/// the whole limit.
async fn connect_tcp(address: &str, limit: Duration) -> Result<TcpStream, ClientError> {
    let cannot =
        |e: &dyn std::fmt::Display| ClientError::Io(format!("cannot connect to {address}: {e}"));
    let deadline = tokio::time::Instant::now() + limit;
    let found: Vec<std::net::SocketAddr> = within(limit, tokio::net::lookup_host(address))
        .await?
        .map_err(|e| cannot(&e))?
        .collect();
    let mut last = if found.is_empty() {
        "no address found".to_owned()
    } else {
        format!("no answer within {} s", limit.as_secs())
    };
    for (i, a) in found.iter().enumerate() {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }
        let share = left / u32::try_from(found.len() - i).unwrap_or(u32::MAX);
        match tokio::time::timeout(share, TcpStream::connect(a)).await {
            Ok(Ok(tcp)) => return Ok(tcp),
            Ok(Err(e)) => last = e.to_string(),
            Err(_) => last = format!("no answer within {} s", limit.as_secs()),
        }
    }
    Err(cannot(&last))
}

/// Probes an idle connection after a minute, then every 15 seconds; the
/// system gives the connection up after some unanswered probes (9 on
/// Linux by default).
fn keepalive() -> socket2::TcpKeepalive {
    socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(60))
        .with_interval(Duration::from_secs(15))
}

async fn within<T>(limit: Duration, f: impl Future<Output = T>) -> Result<T, ClientError> {
    tokio::time::timeout(limit, f)
        .await
        .map_err(|_| ClientError::Io(format!("no answer within {} s", limit.as_secs())))
}

fn unexpected(wanted: &str, got: &Message) -> ClientError {
    ClientError::Protocol(format!(
        "expected {wanted}, got {}",
        got.frame_type().as_str_name()
    ))
}
