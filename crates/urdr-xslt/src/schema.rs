//! `xsl:import-schema` (XSLT 3.0, section 3.15): the schema components a
//! stylesheet imports, which its expressions, patterns and `validation`
//! and `type` attributes may name. The schema documents are read through
//! the stylesheet's [`ModuleLoader`], from `schema-location` or from an
//! `xs:schema` element written inside the declaration, and compiled
//! together into one schema by `urdr-xml-validate`.

use std::fmt::Write as _;
use std::sync::Arc;

use urdr_xdm::NodeHandle;
use urdr_xml_parse::ParseOptions;
use urdr_xml_validate::xsd::{self, Schema, SchemaResolver};

use crate::compile::ModuleLoader;
use crate::error::XsltError;
use crate::tree::{Element, Node, XName};

/// The XML Schema namespace.
pub(crate) const XS: &str = "http://www.w3.org/2001/XMLSchema";

/// One `xsl:import-schema` declaration.
#[derive(Debug, Clone)]
pub(crate) struct SchemaImport {
    /// `namespace`, if given (empty for no namespace).
    pub namespace: Option<String>,
    /// `schema-location`, resolved against the declaration's base URI.
    pub location: Option<String>,
    /// An `xs:schema` child, as XML text.
    pub inline: Option<String>,
    /// The declaration's base URI.
    pub base: String,
}

impl SchemaImport {
    /// The declaration `el`, checked: `schema-location` and an inline
    /// schema together, or an inline schema whose target namespace is not
    /// `namespace`, are XTSE0215.
    pub(crate) fn read(el: &Element) -> Result<Self, XsltError> {
        let attr = |local: &str| {
            el.attrs
                .iter()
                .find(|a| a.name.uri.is_empty() && a.name.local == local)
                .map(|a| a.value.trim().to_owned())
        };
        let namespace = attr("namespace");
        let location = attr("schema-location")
            .map(|l| urdr_xml_parse::uri::resolve_reference(&l, &el.base_uri).unwrap_or(l));
        let schemas: Vec<&Element> = el
            .children
            .iter()
            .filter_map(|n| match n {
                Node::Element(e) if e.name.uri == XS && e.name.local == "schema" => Some(e),
                _ => None,
            })
            .collect();
        let inline = match schemas.as_slice() {
            [] => None,
            [s] => {
                if location.is_some() {
                    return Err(XsltError::new(
                        "XTSE0215",
                        "xsl:import-schema has both a schema-location and an xs:schema child",
                    ));
                }
                let target = s
                    .attrs
                    .iter()
                    .find(|a| a.name.uri.is_empty() && a.name.local == "targetNamespace")
                    .map_or("", |a| a.value.trim());
                if let Some(ns) = &namespace
                    && ns != target
                {
                    return Err(XsltError::new(
                        "XTSE0215",
                        format!(
                            "xsl:import-schema names namespace '{ns}', but its schema has target namespace '{target}'"
                        ),
                    ));
                }
                let mut text = String::new();
                write_element(s, true, &mut text);
                Some(text)
            }
            _ => {
                return Err(XsltError::new(
                    "XTSE0010",
                    "xsl:import-schema may contain only one xs:schema element",
                ));
            }
        };
        Ok(Self {
            namespace,
            location,
            inline,
            base: el.base_uri.clone(),
        })
    }
}

/// Adds the declarations `more` to `imports`, leaving out one that
/// imports what a declaration already there does (the same namespace,
/// location and inline schema): a package and the package using it often
/// import the same schema.
pub(crate) fn join(imports: &mut Vec<SchemaImport>, more: Vec<SchemaImport>) {
    for m in more {
        let known = imports.iter().any(|i| {
            i.namespace == m.namespace && i.location == m.location && i.inline == m.inline
        });
        if !known {
            imports.push(m);
        }
    }
}

/// The schema the declarations `imports` import together, `None` when
/// there are none.
///
/// # Errors
/// `XTSE0220` when a schema cannot be read or is not valid.
pub(crate) fn build(
    imports: &[SchemaImport],
    loader: Option<&dyn ModuleLoader>,
) -> Result<Option<Arc<Schema>>, XsltError> {
    if imports.is_empty() {
        return Ok(None);
    }
    let resolver = Resolver { loader };
    let mut documents = Vec::new();
    for i in imports {
        if let Some(text) = &i.inline {
            documents.push(parse(text.as_bytes(), &i.base)?);
        } else if let Some(location) = &i.location {
            let found = resolver
                .resolve(None, Some(location), i.namespace.as_deref())
                .map_err(|m| XsltError::new("XTSE0220", m))?;
            match found {
                Some(doc) => documents.push(doc),
                None => {
                    return Err(XsltError::new(
                        "XTSE0220",
                        format!("the schema at {location} cannot be read"),
                    ));
                }
            }
        } else if let Some(ns) = &i.namespace {
            // A namespace without a location names a schema the processor
            // knows: the built-in types (the XML Schema namespace), the
            // schemas of the `fn` namespace Urdr builds in, or one that
            // another declaration imports.
            for text in urdr_xq_exec::builtin_schema_documents(ns) {
                documents.push(parse(text.as_bytes(), &i.base)?);
            }
        }
    }
    // Assertions in the schema run the engine's XPath.
    xsd::load_with_xpath(&documents, &resolver, Arc::new(urdr_xq_exec::SchemaXPath))
        .map(|s| Some(Arc::new(s)))
        .map_err(|e| XsltError::new("XTSE0220", format!("the imported schema is not valid: {e}")))
}

/// Finds the documents that `xs:include` and `xs:import` name through the
/// stylesheet's module loader.
struct Resolver<'a> {
    loader: Option<&'a dyn ModuleLoader>,
}

impl SchemaResolver for Resolver<'_> {
    fn resolve(
        &self,
        base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<NodeHandle>, String> {
        let (Some(loader), Some(location)) = (self.loader, location) else {
            return Ok(None);
        };
        let uri = base
            .and_then(|b| urdr_xml_parse::uri::resolve_reference(location, b))
            .unwrap_or_else(|| location.to_owned());
        match loader.load(&uri) {
            Ok(bytes) => parse(&bytes, &uri).map(Some).map_err(|e| e.to_string()),
            Err(_) => Ok(None),
        }
    }
}

/// A schema document parsed into a tree.
fn parse(bytes: &[u8], uri: &str) -> Result<NodeHandle, XsltError> {
    let options = ParseOptions {
        base_uri: Some(uri),
        ..ParseOptions::default()
    };
    crate::space::parse_source(bytes, options, &crate::space::SpaceRules::default())
        .map(|t| t.root_handle())
        .map_err(|e| {
            XsltError::new(
                "XTSE0220",
                format!("the schema document {uri} is not well-formed XML: {e}"),
            )
        })
}

fn write_name(n: &XName, out: &mut String) {
    if let Some(p) = n.prefix.as_deref().filter(|p| !p.is_empty()) {
        out.push_str(p);
        out.push(':');
    }
    out.push_str(&n.local);
}

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            '\n' => out.push_str("&#10;"),
            '\t' => out.push_str("&#9;"),
            c => out.push(c),
        }
    }
}

/// `e` as XML text; `top` declares every namespace in scope.
fn write_element(e: &Element, top: bool, out: &mut String) {
    out.push('<');
    write_name(&e.name, out);
    let namespaces = if top {
        &e.namespaces[..]
    } else {
        &e.declared[..]
    };
    for (prefix, uri) in namespaces {
        if prefix == "xml" {
            continue;
        }
        if prefix.is_empty() {
            out.push_str(" xmlns=\"");
        } else {
            let _ = write!(out, " xmlns:{prefix}=\"");
        }
        escape(uri, out);
        out.push('"');
    }
    for a in &e.attrs {
        out.push(' ');
        write_name(&a.name, out);
        out.push_str("=\"");
        escape(&a.value, out);
        out.push('"');
    }
    out.push('>');
    for c in &e.children {
        match c {
            Node::Element(c) => write_element(c, false, out),
            Node::Text(t, _) => {
                for ch in t.chars() {
                    match ch {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        c => out.push(c),
                    }
                }
            }
        }
    }
    out.push_str("</");
    write_name(&e.name, out);
    out.push('>');
}
