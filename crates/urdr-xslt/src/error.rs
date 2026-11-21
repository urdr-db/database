//! Errors of stylesheet compilation and evaluation.

use std::fmt;

/// Where in a stylesheet something is: the module's URI and a 1-based line
/// and column (in characters).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Location {
    /// The stylesheet module.
    pub uri: String,
    /// Line, from 1; 0 when unknown.
    pub line: u32,
    /// Column, from 1; 0 when unknown.
    pub column: u32,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            f.write_str(&self.uri)
        } else {
            write!(f, "{}:{}:{}", self.uri, self.line, self.column)
        }
    }
}

/// A static or dynamic XSLT error with its W3C error code, such as
/// `XTSE0010` (invariant 13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XsltError {
    code: String,
    message: String,
    location: Option<Location>,
}

impl XsltError {
    /// An error with a code in the `err` namespace (`XTSE0010`, `XPST0003`).
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            location: None,
        }
    }

    /// Adds where the error is, unless it already has a place.
    #[must_use]
    pub fn at(mut self, location: Option<Location>) -> Self {
        if self.location.is_none() {
            self.location = location;
        }
        self
    }

    /// The code's local name, for example `XTSE0010`.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }

    /// The message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Where the error is, if known.
    #[must_use]
    pub fn location(&self) -> Option<&Location> {
        self.location.as_ref()
    }
}

impl fmt::Display for XsltError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "err:{}: {}", self.code, self.message)?;
        if let Some(l) = &self.location {
            write!(f, " ({l})")?;
        }
        Ok(())
    }
}

impl std::error::Error for XsltError {}

/// Result type of this crate.
pub type Result<T> = std::result::Result<T, XsltError>;
