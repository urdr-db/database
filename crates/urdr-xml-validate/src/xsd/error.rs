//! Schema errors.

use std::fmt;

/// Why schema documents did not give a schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaErrorKind {
    /// The documents break a rule of XSD 1.1; the name of the constraint,
    /// as the specification gives it (for example `src-resolve`).
    Invalid(&'static str),
    /// The documents use a construct this version does not read yet.
    Unsupported,
}

/// An error from reading schema documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError {
    /// What kind of error.
    pub kind: SchemaErrorKind,
    /// What went wrong, for people.
    pub message: String,
}

impl SchemaError {
    pub(crate) fn new(kind: SchemaErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            SchemaErrorKind::Invalid(c) => write!(f, "{c}: {}", self.message),
            SchemaErrorKind::Unsupported => write!(f, "not supported: {}", self.message),
        }
    }
}

impl std::error::Error for SchemaError {}
