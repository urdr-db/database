//! The static context a query is analyzed in.

use std::sync::Arc;

use urdr_xml_validate::xsd::Schema;
use urdr_xq_syntax::{Language, Version};

use crate::names::{ExpandedName, ns};

/// The parts of the static context supplied from outside the query: by the
/// host application, or by a test environment.
#[derive(Debug, Clone)]
pub struct StaticContext {
    /// XPath or XQuery.
    pub language: Language,
    /// Language version.
    pub version: Version,
    /// Statically known namespaces as (prefix, URI) pairs. Later entries
    /// override earlier ones.
    pub namespaces: Vec<(String, String)>,
    /// Default namespace for element and type names (empty for none).
    pub default_element_namespace: String,
    /// Default namespace for function names.
    pub default_function_namespace: String,
    /// Variables bound by the host (external parameters not declared in the
    /// query).
    pub variables: Vec<ExpandedName>,
    /// Static base URI.
    pub base_uri: Option<String>,
    /// Collation URIs the host provides besides the built-in ones.
    pub collations: Vec<String>,
    /// The default collation, as an absolute URI; `None` for the codepoint
    /// collation. A query's `declare default collation` replaces it.
    pub default_collation: Option<String>,
    /// Named decimal formats the host provides.
    pub decimal_formats: Vec<ExpandedName>,
    /// Use the XML 1.1 rules for names, characters and line ends in the
    /// query text, and allow namespace undeclarations (`xmlns:p=""`) in
    /// direct constructors. Off by default: queries follow XML 1.0.
    pub xml11: bool,
    /// Offer the XQuery Update Facility 3.0 (the optional Update feature):
    /// its syntax, the `%updating` and `%simple` annotations and its static
    /// rules. Off by default; XPath ignores it.
    pub update: bool,
    /// In-scope schema definitions the host gives (SA-05): their types,
    /// element and attribute declarations can be named in the query
    /// besides the built-in types. This is how XPath gets a schema; an
    /// XQuery module adds those it imports (`import schema`).
    pub schema: Option<Arc<Schema>>,
    /// The query is an XSLT stylesheet's, compiled to a query module:
    /// messages then say how to fix a mistake in XSLT's terms
    /// (`xsl:variable`, `xmlns:` on `xsl:stylesheet`) rather than
    /// XQuery's. Off by default.
    pub stylesheet: bool,
}

/// URIs of the collations every query can use.
pub(crate) const BUILTIN_COLLATIONS: &[&str] = &[
    "http://www.w3.org/2005/xpath-functions/collation/codepoint",
    "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive",
    "urn:urdr:collation:fold",
];

/// Collation URIs that take query parameters (`?lang=de;strength=primary`).
pub(crate) const UCA_COLLATION: &str = "http://www.w3.org/2013/collation/UCA";

impl StaticContext {
    /// The default static context: the predeclared namespace prefixes, `fn`
    /// as default function namespace and no default element namespace.
    #[must_use]
    pub fn new(language: Language, version: Version) -> Self {
        let mut namespaces: Vec<(String, String)> = [
            ("xml", ns::XML),
            ("xs", ns::XS),
            ("xsi", ns::XSI),
            ("fn", ns::FN),
            ("math", ns::MATH),
            ("map", ns::MAP),
            ("array", ns::ARRAY),
            ("err", ns::ERR),
            ("ft", ns::FT),
            ("validate", ns::VALIDATE),
            ("xpath", ns::XPATH),
            ("urdr", ns::URDR),
            ("file", ns::FILE),
        ]
        .iter()
        .map(|(p, u)| ((*p).to_owned(), (*u).to_owned()))
        .collect();
        if language == Language::XQuery {
            namespaces.push(("local".into(), ns::LOCAL.into()));
        }
        Self {
            language,
            version,
            namespaces,
            default_element_namespace: String::new(),
            default_function_namespace: ns::FN.into(),
            variables: Vec::new(),
            base_uri: None,
            collations: Vec::new(),
            default_collation: None,
            decimal_formats: Vec::new(),
            xml11: false,
            update: false,
            stylesheet: false,
            schema: None,
        }
    }
}

/// A library module's source text and where it was found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LibrarySource {
    /// The module's text.
    pub text: String,
    /// Where the module was found, such as `/edition/modules/text.xqm`:
    /// the `at` locations of its own imports resolve against it, and
    /// errors in it name it. `None` when it has no place; it then has the
    /// host's base URI.
    pub location: Option<String>,
    /// The module's static base URI, an absolute URI such as
    /// `urdr:/edition/modules/text.xqm`, which `fn:static-base-uri()` and
    /// relative URIs in its code use. `None` uses
    /// [`LibrarySource::location`].
    pub base_uri: Option<String>,
}

/// Finds the source text of library modules for `import module`.
pub trait ModuleResolver {
    /// Returns the source text of every library module with target
    /// namespace `namespace`, using `locations` (the `at` hints, resolved
    /// against nothing) where they help. An empty result means no module was
    /// found (`XQST0059`).
    fn resolve(&self, namespace: &str, locations: &[String]) -> Vec<String>;

    /// The library modules with target namespace `namespace` that an
    /// `import module` names with the `at` hints `locations`, as written.
    /// `base` is the importing module's static base URI: its `declare
    /// base-uri`, else the place its own [`LibrarySource::location`] gave
    /// it, else the host's. Relative hints resolve against it. An empty
    /// result means no module was found (`XQST0059`).
    ///
    /// The default asks [`ModuleResolver::resolve`] and gives the modules
    /// no place.
    ///
    /// # Errors
    /// Why no module could be loaded, such as a location that names
    /// nothing or a module the caller may not read; reported as
    /// `XQST0059` with this reason.
    fn library(
        &self,
        namespace: &str,
        locations: &[String],
        base: Option<&str>,
    ) -> Result<Vec<LibrarySource>, String> {
        let _ = base;
        Ok(self
            .resolve(namespace, locations)
            .into_iter()
            .map(|text| LibrarySource {
                text,
                ..LibrarySource::default()
            })
            .collect())
    }

    /// The schema an `import schema` names: the components for target
    /// namespace `namespace` (empty for none), found with the `at` hints
    /// `locations` where they help. `Ok(None)` when no schema is found
    /// (`XQST0059`). The default does not support schema import
    /// (`XQST0009`).
    ///
    /// # Errors
    /// [`SchemaImportError::Invalid`] when the schema found is not valid
    /// (`XQST0012`); [`SchemaImportError::NotSupported`] when the host
    /// offers no schema import.
    fn schema(
        &self,
        namespace: &str,
        locations: &[String],
    ) -> Result<Option<Arc<Schema>>, SchemaImportError> {
        let _ = (namespace, locations);
        Err(SchemaImportError::NotSupported)
    }
}

/// Why an `import schema` failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaImportError {
    /// The host does not support schema import (`XQST0009`).
    NotSupported,
    /// The schema found is not valid, and why (`XQST0012`).
    Invalid(String),
    /// No schema could be found, and why: the location named nothing, the
    /// caller may not read it, or it could not be downloaded (`XQST0059`).
    NotFound(String),
}

/// A resolver that finds no modules.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoModules;

impl ModuleResolver for NoModules {
    fn resolve(&self, _namespace: &str, _locations: &[String]) -> Vec<String> {
        Vec::new()
    }
}
