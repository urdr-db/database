//! Errors raised by data model operations.

use std::fmt;

/// An error raised while constructing or combining XDM values.
///
/// Every error carries a W3C error code (for example `FOAR0002`), so callers can
/// report it to the user unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XdmError {
    code: &'static str,
    message: String,
}

impl XdmError {
    /// Creates an error with a W3C error code (local part only, such as `XPTY0004`)
    /// and a human-readable message.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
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
}

impl fmt::Display for XdmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "err:{}: {}", self.code, self.message)
    }
}

impl std::error::Error for XdmError {}

/// Shorthand for results whose error is [`XdmError`].
pub type XdmResult<T> = Result<T, XdmError>;
