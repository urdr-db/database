//! Errors with W3C or Urdr error codes (architecture invariant 13).

use std::fmt;

/// An error code: namespace URI, conventional prefix and local name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ErrorCode {
    /// Namespace URI of the code.
    pub namespace_uri: &'static str,
    /// Conventional prefix: `err`, `urdr`, or `file` for the EXPath File
    /// functions.
    pub prefix: &'static str,
    /// Local part, for example `XPST0003`.
    pub local_name: &'static str,
}

/// Namespace of W3C query errors.
pub const W3C_ERRORS: &str = "http://www.w3.org/2005/xqt-errors";
/// Namespace of Urdr's own errors.
pub const URDR_ERRORS: &str = "urn:urdr:errors";
/// Namespace of the errors of the EXPath File functions, such as
/// `file:not-found`.
pub const FILE_ERRORS: &str = "http://expath.org/ns/file";

const fn urdr(local_name: &'static str) -> ErrorCode {
    ErrorCode {
        namespace_uri: URDR_ERRORS,
        prefix: "urdr",
        local_name,
    }
}

impl ErrorCode {
    /// Database, collection or document not found.
    pub const RES0001: ErrorCode = urdr("RES0001");
    /// Database, collection or document already exists.
    pub const RES0002: ErrorCode = urdr("RES0002");
    /// Invalid database, collection or document name.
    pub const RES0003: ErrorCode = urdr("RES0003");
    /// The document is not at the version the request expected: it was
    /// changed, deleted or created since that version was read.
    pub const RES0004: ErrorCode = urdr("RES0004");
    /// Document is not well-formed XML or breaks a parser limit.
    pub const DOC0001: ErrorCode = urdr("DOC0001");
    /// The user lacks the permission for this operation.
    pub const PERM0001: ErrorCode = urdr("PERM0001");
    /// Request cancelled by the client.
    pub const CANC0001: ErrorCode = urdr("CANC0001");
    /// The request ran past its time limit.
    pub const TIME0001: ErrorCode = urdr("TIME0001");
    /// An upload sent in pieces was dropped: its next piece did not
    /// arrive in time.
    pub const TIME0002: ErrorCode = urdr("TIME0002");
    /// Feature not implemented in this build.
    pub const NIMP0001: ErrorCode = urdr("NIMP0001");
    /// The storage failed: a disk error, or damaged database files.
    pub const STOR0001: ErrorCode = urdr("STOR0001");
    /// A database has another data-format version than this build's:
    /// an older one, which `urdr upgrade` brings up to date, or a newer
    /// one (decision `format-upgrade`).
    pub const STOR0002: ErrorCode = urdr("STOR0002");
    /// A schema cannot be used: it is not a valid schema, or uses what
    /// the validator does not read yet.
    pub const SCHM0001: ErrorCode = urdr("SCHM0001");
    /// A declared index's definition is invalid, or one of its key
    /// expressions failed on a document, refusing the store.
    pub const INDX0001: ErrorCode = urdr("INDX0001");
    /// The query held more items than the engine's memory limit allows.
    pub const LIMT0001: ErrorCode = urdr("LIMT0001");
    /// The query's results exceeded the engine's result-size limit.
    pub const LIMT0002: ErrorCode = urdr("LIMT0002");
    /// A connection asked for more requests in flight at once than the
    /// server allows.
    pub const LIMT0003: ErrorCode = urdr("LIMT0003");
    /// A connection's unfinished uploads would hold more bytes than the
    /// server allows.
    pub const LIMT0004: ErrorCode = urdr("LIMT0004");
    /// The queries running on the server hold all the memory it lets
    /// them hold together (decision `query-memory-budget`). The query
    /// may fit once fewer run: sending it again later is safe.
    pub const LIMT0005: ErrorCode = urdr("LIMT0005");
    /// Write conflict: a document an update read was changed by someone
    /// else before the update was saved. Nothing was changed; running the
    /// update again is safe.
    pub const TXN0001: ErrorCode = urdr("TXN0001");
    /// An update or transaction touches more than one database (decision
    /// U-D3). Nothing was changed.
    pub const TXN0002: ErrorCode = urdr("TXN0002");
    /// An update query names one document in two of `fn:put`,
    /// `urdr:delete-document` and `urdr:rename-document` (decision U-D6).
    /// Nothing was changed.
    pub const UPD0001: ErrorCode = urdr("UPD0001");
    /// The transaction is not open: it was committed or rolled back, or
    /// its idle timeout rolled it back (U-05).
    pub const TXN0003: ErrorCode = urdr("TXN0003");
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.prefix, self.local_name)
    }
}

/// An engine error: a code and a human-readable message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineError {
    /// The error code.
    pub code: ErrorCode,
    /// What went wrong.
    pub message: String,
    /// Where in the query text the error was raised, as byte offsets
    /// (start inclusive, end exclusive), when known.
    pub span: Option<(u32, u32)>,
}

impl EngineError {
    /// A new error.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            span: None,
        }
    }

    /// An error with a code from the query layer (W3C or Urdr namespace)
    /// and the span of the offending source.
    pub fn query(
        namespace_uri: &str,
        local_name: &'static str,
        message: impl Into<String>,
        span: (u32, u32),
    ) -> Self {
        let code = if namespace_uri == URDR_ERRORS {
            urdr(local_name)
        } else if namespace_uri == FILE_ERRORS {
            ErrorCode {
                namespace_uri: FILE_ERRORS,
                prefix: "file",
                local_name,
            }
        } else {
            ErrorCode {
                namespace_uri: W3C_ERRORS,
                prefix: "err",
                local_name,
            }
        };
        Self {
            code,
            message: message.into(),
            span: Some(span),
        }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for EngineError {}
