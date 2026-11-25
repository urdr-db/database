//! Static errors.

use std::fmt;

use urdr_xq_syntax::{Span, SyntaxError};

use crate::context::LibrarySource;

/// A static error with its W3C error code and the source span it concerns.
///
/// For an error inside an imported library module, the span refers to that
/// module's text and [`StaticError::module`] names its namespace;
/// [`StaticError::location`] names its place, if it has one, and
/// [`StaticError::import_span`] the main module's import that led to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticError {
    code: &'static str,
    message: String,
    span: Span,
    module: Option<String>,
    location: Option<String>,
    import: Option<Span>,
}

impl StaticError {
    /// Creates an error. `code` is the local part of a W3C error code, such as `XPST0017`.
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            module: None,
            location: None,
            import: None,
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

    /// Where in an imported library module the error is, when the module
    /// has a place ([`LibrarySource::location`]): the place, then the line
    /// and column, such as `urdr:/edition/modules/text.xqm, line 3, column
    /// 5`.
    #[must_use]
    pub fn location(&self) -> Option<&str> {
        self.location.as_deref()
    }

    /// For an error inside an imported library module, the span of the
    /// `import module` in the module passed to [`analyze`](crate::analyze)
    /// that led to it.
    #[must_use]
    pub fn import_span(&self) -> Option<Span> {
        self.import
    }

    pub(crate) fn in_module(mut self, namespace: &str) -> Self {
        if self.module.is_none() {
            self.module = Some(namespace.to_owned());
        }
        self
    }

    /// [`StaticError::in_module`], for an error in the text of `source`.
    pub(crate) fn in_source(mut self, namespace: &str, source: &LibrarySource) -> Self {
        if self.module.is_none() {
            self.module = Some(namespace.to_owned());
            if let Some(place) = &source.location {
                let (line, column) = line_column(&source.text, self.span.start);
                self.location = Some(format!("{place}, line {line}, column {column}"));
            }
        }
        self
    }

    /// Records the main module's import that led to an error inside a
    /// library module.
    pub(crate) fn via_import(mut self, span: Span) -> Self {
        if self.module.is_some() && self.import.is_none() {
            self.import = Some(span);
        }
        self
    }
}

/// The line and column, both from 1, of byte offset `offset` in `text`;
/// the column counts characters.
fn line_column(text: &str, offset: u32) -> (usize, usize) {
    let offset = usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(text.len());
    let before = text.get(..offset).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let column = before
        .rfind('\n')
        .map_or(before, |i| &before[i + 1..])
        .chars()
        .count()
        + 1;
    (line, column)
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
        if let Some(l) = &self.location {
            write!(f, " ({l})")?;
        }
        write!(f, ": {}", self.message)
    }
}

impl std::error::Error for StaticError {}
