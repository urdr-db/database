//! XPath inside schemas (SA-09): the trait through which validators compile
//! and run full XPath without depending on the query engine.
//!
//! XSD 1.1 assertions (`xs:assert`, the `xs:assertion` facet) and type
//! alternatives (`xs:alternative`), and every Schematron rule, are XPath
//! expressions. This crate is in layer 2 and cannot use the query engine
//! (layer 5), so it defines [`XPathCompiler`] here and the engine
//! implements it on its own parser and evaluator. A caller that has no
//! implementation passes none: validation still works for every schema
//! that needs no XPath beyond the subset the validator implements itself,
//! and a schema that needs more fails with an error that says so.
//!
//! An everyday picture: this crate is a clerk who sometimes has to check a
//! rule written in another language. Instead of learning that language, the
//! clerk keeps a phone number to call (the trait). Whoever hires the clerk
//! (the engine) answers the phone.

use std::fmt;
use std::sync::Arc;

use urdr_xdm::{Item, QName, Sequence};

/// Which XPath an expression is written in. The implementation uses it to
/// pick the grammar and the function library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum XPathLanguage {
    /// XPath 2.0, as XSD 1.1 asks for assertions and type alternatives.
    /// Implementations may accept the XPath 3.1 superset, as XSD 1.1
    /// allows a processor to.
    Xsd11,
    /// XPath 2.0 (Schematron query binding `xpath2` or `xslt2`).
    XPath20,
    /// XPath 3.0 (Schematron query binding `xpath3`).
    XPath30,
    /// XPath 3.1 (Schematron query bindings `xpath31` and `xslt3`).
    XPath31,
}

/// The static context an expression is compiled in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XPathStaticContext {
    /// Namespace bindings in scope, as `(prefix, uri)`. The empty prefix is
    /// not used here; see [`Self::default_element_namespace`].
    pub namespaces: Vec<(String, String)>,
    /// The namespace of unprefixed element and type names
    /// (`xpathDefaultNamespace` in XSD, none in Schematron).
    pub default_element_namespace: Option<String>,
    /// The base URI of the schema document, if known.
    pub base_uri: Option<String>,
    /// Variables the expression may refer to, besides those it binds
    /// itself: `$value` for the assertion facet, `let` variables in
    /// Schematron. Each is bound when the expression runs.
    pub variables: Vec<QName>,
}

/// An error compiling or running an XPath expression, with its W3C code
/// (`XPST0003`, `FORG0001`, ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XPathError {
    /// The W3C error code, without a prefix (`XPST0003`).
    pub code: String,
    /// What went wrong, for people.
    pub message: String,
}

impl XPathError {
    /// An error with `code` and `message`.
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for XPathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for XPathError {}

/// Compiles XPath expressions for validators. The query engine implements
/// it (SA-09); validators call it and never depend on layer 5.
pub trait XPathCompiler: Send + Sync + fmt::Debug {
    /// Compiles `expr` written in `language` in the static context `ctx`.
    /// A static error (`XPST0003`, `XPST0008`, ...) is returned as an
    /// [`XPathError`], which a schema reader reports as a schema error.
    fn compile(
        &self,
        expr: &str,
        language: XPathLanguage,
        ctx: &XPathStaticContext,
    ) -> Result<Arc<dyn CompiledXPath>, XPathError>;
}

/// A compiled expression, ready to run any number of times, from any
/// thread.
pub trait CompiledXPath: Send + Sync + fmt::Debug {
    /// Runs the expression with `context_item` as the context item (none
    /// for an absent focus, as for the assertion facet) and `variables`
    /// bound to the names given at compile time. The implicit timezone
    /// and current date and time are the implementation's. For XSD, the
    /// context item is a node of a tree that holds only the element's
    /// subtree, so the expression cannot see outside it.
    fn evaluate(
        &self,
        context_item: Option<&Item>,
        variables: &[(QName, Sequence)],
    ) -> Result<Sequence, XPathError>;

    /// Runs the expression and takes its effective boolean value, as
    /// assertions, type alternatives and Schematron tests use it.
    fn evaluate_boolean(
        &self,
        context_item: Option<&Item>,
        variables: &[(QName, Sequence)],
    ) -> Result<bool, XPathError>;
}
