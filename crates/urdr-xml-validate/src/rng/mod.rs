//! RELAX NG (ISO/IEC 19757-2), package SA-11: reading schemas in XML
//! syntax and validating documents against them.
//!
//! [`load`] reads a schema, follows its `include` and `externalRef`
//! elements through a [`Resolver`], simplifies it as section 4 of the
//! specification says and checks the restrictions of section 7.
//! [`validate`] then checks documents against it, matching by derivatives
//! (James Clark's algorithm). The built-in datatype library and the XML
//! Schema datatypes (`http://www.w3.org/2001/XMLSchema-datatypes`) with
//! their facets are supported. Annotations such as `a:defaultValue` are
//! read past, never applied.
//!
//! What is supported is listed in `docs/xml/validation.md`.

mod datatype;
mod grammar;
mod pattern;
mod syntax;
mod validate;

use std::fmt;
use std::sync::Mutex;

use urdr_xdm::NodeHandle;

pub use datatype::XSD_DATATYPES;
pub use syntax::RNG_NAMESPACE;
pub use validate::validate;

/// Finds the documents that `include` and `externalRef` name. The crate
/// opens no files and no URLs itself: the caller decides where schemas may
/// come from (decision `schema-sources`).
pub trait Resolver {
    /// The document (a document or element node) at the absolute URI
    /// `uri`. `Ok(None)` when there is none or it may not be read; the
    /// schema is then in error.
    ///
    /// # Errors
    /// A message when the resource is not a well-formed XML document.
    fn resolve(&self, uri: &str) -> Result<Option<NodeHandle>, String>;
}

/// A resolver that finds nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoResources;

impl Resolver for NoResources {
    fn resolve(&self, _: &str) -> Result<Option<NodeHandle>, String> {
        Ok(None)
    }
}

/// An error in a schema: it is not a correct RELAX NG schema, or it uses
/// something this version does not support.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError {
    /// What is wrong.
    pub message: String,
    /// Where: the document's URI and the path of the element, when known.
    pub location: Option<String>,
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.location {
            Some(l) => write!(f, "{l}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for SchemaError {}

/// A place where a document breaks its schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    /// The path of the element or attribute, such as `/TEI/text[1]/@type`.
    pub path: String,
    /// What is wrong there.
    pub message: String,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for ValidationError {}

/// A compiled RELAX NG schema.
///
/// The derivatives computed while validating are kept, so later documents
/// validate faster. Validations against one schema take turns.
#[derive(Debug)]
pub struct Schema {
    patterns: Mutex<pattern::Patterns>,
    start: pattern::Id,
}

/// Reads a schema in XML syntax from a document or element node, with no
/// other documents.
///
/// # Errors
/// [`SchemaError`] when it is not a correct schema.
pub fn load(schema: &NodeHandle) -> Result<Schema, SchemaError> {
    load_with(schema, &NoResources)
}

/// [`load`], finding the documents that `include` and `externalRef` name
/// through `resolver`. Relative references are resolved against the base
/// URI of the element that holds them.
///
/// # Errors
/// [`SchemaError`] when it is not a correct schema, or a document it
/// names cannot be found.
pub fn load_with(schema: &NodeHandle, resolver: &dyn Resolver) -> Result<Schema, SchemaError> {
    let mut reader = syntax::Reader::new(resolver);
    let top = reader.read(schema)?;
    let (patterns, start) = grammar::compile(reader.grammars, top)?;
    Ok(Schema {
        patterns: Mutex::new(patterns),
        start,
    })
}
