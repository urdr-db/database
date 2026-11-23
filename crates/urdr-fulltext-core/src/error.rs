//! Errors of definitions and searches.

use std::fmt;

/// Why a full-text definition or search failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextError {
    /// The definition or the query is not valid.
    Definition(String),
    /// Stored bytes, such as an encoded definition, are damaged.
    Corrupt(String),
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The same wording as the index's errors these become.
        match self {
            Self::Definition(w) => write!(f, "invalid index definition: {w}"),
            Self::Corrupt(w) => write!(f, "corrupt index: {w}"),
        }
    }
}

impl std::error::Error for TextError {}

/// A result with a [`TextError`].
pub type Result<T> = std::result::Result<T, TextError>;
