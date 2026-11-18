//! Static errors raised while lexing and parsing.

use std::fmt;

use crate::span::Span;

/// A static error with its W3C error code and the source span it concerns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    code: &'static str,
    message: String,
    span: Span,
}

impl SyntaxError {
    /// Creates an error. `code` is the local part of a W3C error code, such as `XPST0003`.
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
        }
    }

    /// The W3C error code, without the `err:` prefix.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// The human-readable message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The source span the error concerns.
    pub fn span(&self) -> Span {
        self.span
    }
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "err:{} at {:?}: {}", self.code, self.span, self.message)
    }
}

impl std::error::Error for SyntaxError {}
