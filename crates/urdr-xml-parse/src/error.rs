//! Parse errors.

use std::fmt;

/// What kind of problem stopped the parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The input is not well-formed XML 1.0.
    WellFormedness,
    /// The input is well-formed but breaks Namespaces in XML 1.0.
    Namespace,
    /// The input's encoding is unknown, unsupported or contradicts its
    /// declaration, or the bytes are not valid in it.
    Encoding,
    /// A configured limit was exceeded: nesting depth, entity expansion,
    /// attribute count or name length. Guards against hostile input such as
    /// "billion laughs".
    Limit,
    /// An external entity could not be loaded.
    External,
    /// Reading the input failed.
    Io,
}

/// An error with the byte offset in the document where it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlError {
    kind: ErrorKind,
    message: String,
    offset: u64,
}

impl XmlError {
    /// An error of `kind` with `message`, at offset 0. The parser makes
    /// its own; a [`Handler`](crate::Handler) makes one to stop reading.
    #[must_use]
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            offset: 0,
        }
    }

    pub(crate) fn at(mut self, offset: u64) -> Self {
        if self.offset == 0 {
            self.offset = offset;
        }
        self
    }

    /// The kind of error.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// A description of the problem.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Byte offset in the (decoded) document entity near the problem.
    #[must_use]
    pub fn offset(&self) -> u64 {
        self.offset
    }
}

impl fmt::Display for XmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.message, self.offset)
    }
}

impl std::error::Error for XmlError {}

/// A well-formedness error.
pub(crate) fn wf(message: impl Into<String>) -> XmlError {
    XmlError::new(ErrorKind::WellFormedness, message)
}

/// A namespace error.
pub(crate) fn ns(message: impl Into<String>) -> XmlError {
    XmlError::new(ErrorKind::Namespace, message)
}

/// A limit error.
pub(crate) fn limit(message: impl Into<String>) -> XmlError {
    XmlError::new(ErrorKind::Limit, message)
}

/// An encoding error.
pub(crate) fn encoding(message: impl Into<String>) -> XmlError {
    XmlError::new(ErrorKind::Encoding, message)
}

pub(crate) type Result<T> = std::result::Result<T, XmlError>;
