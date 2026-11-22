//! Errors of the update primitives.

use std::fmt;

/// A dynamic error raised while checking or applying updates. Its code is
/// in the W3C error namespace (`err:XUDY0015` and so on).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateError {
    /// The local part of the code, such as `XUDY0015`.
    pub code: &'static str,
    /// A human-readable message.
    pub message: String,
}

impl UpdateError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "err:{}: {}", self.code, self.message)
    }
}

impl std::error::Error for UpdateError {}
