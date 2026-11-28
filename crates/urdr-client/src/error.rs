//! Client errors.

use std::fmt;

use urdr_protocol::v1;

/// An error the server reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerError {
    /// The code with its prefix, such as `err:XPST0003` or `urdr:RES0001`.
    pub code: String,
    /// The namespace URI of the code.
    pub namespace_uri: String,
    /// What went wrong.
    pub message: String,
    /// Where in the query, as (start line, start column, end line, end
    /// column), when known.
    pub span: Option<(u32, u32, u32, u32)>,
    /// True if the server closes the connection after it.
    pub fatal: bool,
}

impl ServerError {
    /// True for `urdr:RES0004`: a conditional store or delete found the
    /// document changed, deleted or created since the version it was
    /// given was read (decision `conditional-store`).
    pub fn is_version_conflict(&self) -> bool {
        self.code == "urdr:RES0004"
    }

    /// True for `urdr:LIMT0005`: the queries running on the server held
    /// all the memory it lets queries hold together, so the request was
    /// stopped (decision `query-memory-budget`). Nothing was changed, and
    /// sending it again once fewer queries run may succeed. Unlike
    /// `urdr:LIMT0001`, it says nothing about the request's own size.
    pub fn is_server_busy(&self) -> bool {
        self.code == "urdr:LIMT0005"
    }
}

impl From<v1::Error> for ServerError {
    fn from(e: v1::Error) -> Self {
        let span = e
            .span
            .filter(|s| s.start_line != 0)
            .map(|s| (s.start_line, s.start_column, s.end_line, s.end_column));
        Self {
            code: format!("{}:{}", e.prefix, e.local_name),
            namespace_uri: e.namespace_uri,
            message: e.message,
            span,
            fatal: e.fatal,
        }
    }
}

/// Why a client call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientError {
    /// Bad options or arguments, found before anything was sent.
    Config(String),
    /// The network failed or timed out.
    Io(String),
    /// TLS failed, for example an untrusted certificate.
    Tls(String),
    /// Login failed on the client side (the server's own refusal is a
    /// [`ClientError::Server`] with `urdr:AUTH0001`).
    Auth(String),
    /// The server broke the protocol.
    Protocol(String),
    /// The server closed the connection.
    Closed,
    /// The server answered with an error.
    Server(ServerError),
}

impl ClientError {
    /// The server's error code, if the server reported one.
    pub fn code(&self) -> Option<&str> {
        match self {
            ClientError::Server(e) => Some(&e.code),
            _ => None,
        }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Config(m) => f.write_str(m),
            ClientError::Io(m) => write!(f, "network error: {m}"),
            ClientError::Tls(m) => write!(f, "TLS error: {m}"),
            ClientError::Auth(m) => write!(f, "login failed: {m}"),
            ClientError::Protocol(m) => write!(f, "protocol error: {m}"),
            ClientError::Closed => f.write_str("the server closed the connection"),
            ClientError::Server(e) => write!(f, "{}: {}", e.code, e.message),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<std::io::Error> for ClientError {
    fn from(e: std::io::Error) -> Self {
        ClientError::Io(e.to_string())
    }
}
