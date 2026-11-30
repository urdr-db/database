//! Expanded names and well-known namespaces.

use std::fmt;

/// Well-known namespace URIs.
pub mod ns {
    /// `xml`
    pub const XML: &str = "http://www.w3.org/XML/1998/namespace";
    /// Reserved for namespace declarations (`xmlns`).
    pub const XMLNS: &str = "http://www.w3.org/2000/xmlns/";
    /// `xs`
    pub const XS: &str = "http://www.w3.org/2001/XMLSchema";
    /// `xsi`
    pub const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";
    /// `fn`
    pub const FN: &str = "http://www.w3.org/2005/xpath-functions";
    /// `math`
    pub const MATH: &str = "http://www.w3.org/2005/xpath-functions/math";
    /// `ft`: Urdr's full-text search functions (decision `fulltext-functions`).
    pub const FT: &str = "urn:urdr:ft";
    /// `validate`: Urdr's validation functions (decision
    /// `validation-functions`).
    pub const VALIDATE: &str = "urn:urdr:validate";
    /// The EXPath File Module, predeclared as `file`.
    pub const FILE: &str = "http://expath.org/ns/file";
    /// `xpath`: Urdr's run-time XPath evaluation (decision `xsl-evaluate`).
    pub const XPATH: &str = "urn:urdr:xpath";
    /// `urdr`: Urdr's own functions, such as `urdr:delete-document`.
    pub const URDR: &str = "urn:urdr";
    /// `map`
    pub const MAP: &str = "http://www.w3.org/2005/xpath-functions/map";
    /// `array`
    pub const ARRAY: &str = "http://www.w3.org/2005/xpath-functions/array";
    /// `err`
    pub const ERR: &str = "http://www.w3.org/2005/xqt-errors";
    /// `local`
    pub const LOCAL: &str = "http://www.w3.org/2005/xquery-local-functions";
    /// Annotations and options without a prefix.
    pub const XQUERY: &str = "http://www.w3.org/2012/xquery";
    /// Serialization parameters (`declare option output:...`).
    pub const OUTPUT: &str = "http://www.w3.org/2010/xslt-xquery-serialization";
}

/// A name with its namespace resolved. The empty namespace means "no namespace".
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExpandedName {
    /// Namespace URI, empty for no namespace.
    pub ns: String,
    /// Local part.
    pub local: String,
}

impl ExpandedName {
    /// Creates a name.
    pub fn new(ns: impl Into<String>, local: impl Into<String>) -> Self {
        Self {
            ns: ns.into(),
            local: local.into(),
        }
    }
}

impl fmt::Display for ExpandedName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Q{{{}}}{}", self.ns, self.local)
    }
}

/// The namespace URI a prefix usually stands for in digital humanities and
/// web data, for a message that tells how to declare a prefix the query
/// uses but does not declare. `None` for a prefix with no usual URI.
#[must_use]
pub fn well_known_namespace(prefix: &str) -> Option<&'static str> {
    Some(match prefix {
        "tei" => "http://www.tei-c.org/ns/1.0",
        "xhtml" | "html" | "h" => "http://www.w3.org/1999/xhtml",
        "xlink" => "http://www.w3.org/1999/xlink",
        "svg" => "http://www.w3.org/2000/svg",
        "mml" | "mathml" => "http://www.w3.org/1998/Math/MathML",
        "xi" => "http://www.w3.org/2001/XInclude",
        "mods" => "http://www.loc.gov/mods/v3",
        "mets" => "http://www.loc.gov/METS/",
        "marc" => "http://www.loc.gov/MARC21/slim",
        "ead" => "urn:isbn:1-931666-22-9",
        "dc" => "http://purl.org/dc/elements/1.1/",
        "dcterms" => "http://purl.org/dc/terms/",
        "rdf" => "http://www.w3.org/1999/02/22-rdf-syntax-ns#",
        "rdfs" => "http://www.w3.org/2000/01/rdf-schema#",
        "skos" => "http://www.w3.org/2004/02/skos/core#",
        "owl" => "http://www.w3.org/2002/07/owl#",
        "foaf" => "http://xmlns.com/foaf/0.1/",
        "oai" => "http://www.openarchives.org/OAI/2.0/",
        "atom" => "http://www.w3.org/2005/Atom",
        "xsl" => "http://www.w3.org/1999/XSL/Transform",
        "xs" | "xsd" => ns::XS,
        "fn" => ns::FN,
        "map" => ns::MAP,
        "array" => ns::ARRAY,
        "math" => ns::MATH,
        _ => return None,
    })
}

/// Collapses whitespace in a URI literal the way `xs:anyURI` does.
pub(crate) fn collapse(uri: &str) -> String {
    uri.split([' ', '\t', '\n', '\r'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
