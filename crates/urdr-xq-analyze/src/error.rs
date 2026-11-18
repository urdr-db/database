//! Static errors.

use std::fmt;

use urdr_xq_syntax::{Span, SyntaxError};

/// A static error with its W3C error code and the source span it concerns.
///
/// For an error inside an imported library module, the span refers to that
/// module's text and [`StaticError::module`] names its namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticError {
    code: &'static str,
    message: String,
    span: Span,
    module: Option<String>,
}

impl StaticError {
    /// Creates an error. `code` is the local part of a W3C error code, such as `XPST0017`.
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            module: None,
        }
    }

    /// The W3C error code, without the `err:` prefix.
    #[must_use]
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// The human-readable message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The source span the error concerns.
    #[must_use]
    pub fn span(&self) -> Span {
        self.span
    }

    /// The target namespace of the library module the error is in, if it is
    /// not in the module passed to [`analyze`](crate::analyze).
    #[must_use]
    pub fn module(&self) -> Option<&str> {
        self.module.as_deref()
    }

    pub(crate) fn in_module(mut self, namespace: &str) -> Self {
        if self.module.is_none() {
            self.module = Some(namespace.to_owned());
        }
        self
    }
}

impl From<SyntaxError> for StaticError {
    fn from(e: SyntaxError) -> Self {
        StaticError::new(e.code(), e.message(), e.span())
    }
}

impl fmt::Display for StaticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "err:{} at {:?}", self.code, self.span)?;
        if let Some(m) = &self.module {
            write!(f, " in module {m}")?;
        }
        write!(f, ": {}", self.message)
    }
}

impl std::error::Error for StaticError {}
