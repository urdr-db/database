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

/// Why a node is not valid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationErrorKind {
    /// The node breaks a validation rule of XSD 1.1; the name of the
    /// constraint, as the specification gives it (for example
    /// `cvc-complex-type.2.4`).
    Invalid(&'static str),
    /// The node uses a construct this version cannot validate yet.
    Unsupported,
}

/// An error from validating a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    /// What kind of error.
    pub kind: ValidationErrorKind,
    /// The path of the node, such as `/a:root/a:date` or `/a:root/@a:attr`.
    pub path: String,
    /// What went wrong, for people.
    pub message: String,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ValidationErrorKind::Invalid(c) => write!(f, "{c} at {}: {}", self.path, self.message),
            ValidationErrorKind::Unsupported => {
                write!(f, "not supported at {}: {}", self.path, self.message)
            }
        }
    }
}

impl std::error::Error for ValidationError {}
