//! Serialization 3.1: xml, xhtml, html, text, json and adaptive output methods.
//!
//! Layer: 2. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! [`serialize`] turns a [`Sequence`] into text with one of the output
//! methods of Serialization 3.1. So far the `xml` and `json` methods are
//! implemented, without indentation or character maps; the others report
//! `SEPM0016`. [`canonical`] writes a node as Canonical XML 1.1 (with
//! comments), for comparing documents in round-trip tests.
//! [`write_events`] writes parser events back as the markup the author
//! wrote, for returning stored documents (invariant 21).
//!
//! # Where Urdr differs from the specification
//!
//! With the `json` method, an attribute node is written as a JSON string
//! holding the attribute's value: `@num="1"` becomes `"1"`. Serialization
//! 3.1 makes this an error (`SENR0001`, because the XML method cannot write
//! a lone attribute), but returning attribute values as JSON is the common
//! case for an XML database (maintainer's decision, slice 1 of Phase 1).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod canonical;
mod events;
mod json;
mod xml;

pub use canonical::canonical;
pub use events::write_events;
pub use urdr_xdm::{XdmError, XdmResult};

use urdr_xdm::Sequence;

/// A serialization output method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Method {
    /// `xml` (the default).
    #[default]
    Xml,
    /// `json`.
    Json,
    /// `xhtml` (not implemented yet).
    Xhtml,
    /// `html` (not implemented yet).
    Html,
    /// `text` (not implemented yet).
    Text,
    /// `adaptive` (not implemented yet).
    Adaptive,
}

impl Method {
    /// Looks a method up by its name in the specification (`"xml"`, `"json"`, ...).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Method> {
        Some(match name {
            "xml" => Method::Xml,
            "json" => Method::Json,
            "xhtml" => Method::Xhtml,
            "html" => Method::Html,
            "text" => Method::Text,
            "adaptive" => Method::Adaptive,
            _ => return None,
        })
    }
}

/// Serialization parameters. Fields not listed here take their default
/// values from Serialization 3.1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Params {
    /// `method`.
    pub method: Method,
    /// `omit-xml-declaration` (default `false`, as in the specification).
    pub omit_xml_declaration: bool,
    /// `allow-duplicate-names` for the JSON method (default `false`).
    pub allow_duplicate_names: bool,
    /// `json-node-output-method`: how the JSON method writes nodes (default `xml`).
    pub json_node_output_method: Method,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            method: Method::Xml,
            omit_xml_declaration: false,
            allow_duplicate_names: false,
            json_node_output_method: Method::Xml,
        }
    }
}

impl Params {
    /// Default parameters for `method`.
    #[must_use]
    pub fn for_method(method: Method) -> Self {
        Self {
            method,
            ..Self::default()
        }
    }
}

fn not_implemented(method: Method) -> XdmError {
    XdmError::new(
        "SEPM0016",
        format!("the {method:?} output method is not implemented yet"),
    )
}

/// Serializes a sequence.
///
/// # Errors
/// The serialization errors of Serialization 3.1: `SENR0001` for items the
/// method cannot write (such as a lone attribute with the XML method),
/// `SERE0020` to `SERE0023` for values JSON cannot hold, and `SEPM0016` for
/// a method that is not implemented yet.
pub fn serialize(sequence: &Sequence, params: &Params) -> XdmResult<String> {
    match params.method {
        Method::Xml => xml::serialize(sequence, params),
        Method::Json => json::serialize(sequence, params),
        m => Err(not_implemented(m)),
    }
}
