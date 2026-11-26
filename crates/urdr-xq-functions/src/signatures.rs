//! Signatures of the built-in functions.
//!
//! The table lists every function of *XPath and XQuery Functions and
//! Operators 3.1* in the `fn`, `math`, `map` and `array` namespaces, with
//! the arities it accepts. It was generated from the specification's
//! `function-catalog.xml` (W3C `qtspecs` repository); `op:` operators are
//! not callable and are left out. Constructor functions for atomic types
//! (`xs:integer(...)`) depend on the in-scope schema types and are resolved
//! by static analysis, not here.
//!
//! Each entry records the language version it first appears in, so a query
//! only sees functions of its own version.

use urdr_xq_syntax::Version;

/// The namespaces built-in functions live in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Namespace {
    /// `http://www.w3.org/2005/xpath-functions`
    Fn,
    /// `http://www.w3.org/2005/xpath-functions/math`
    Math,
    /// `http://www.w3.org/2005/xpath-functions/map`
    Map,
    /// `http://www.w3.org/2005/xpath-functions/array`
    Array,
    /// `urn:urdr:ft`, Urdr's full-text search functions (decision
    /// `fulltext-functions`), prefix `ft`.
    Ft,
    /// `urn:urdr:validate`, Urdr's RELAX NG and Schematron validation
    /// functions (decision `validation-functions`), prefix `validate`.
    Validate,
    /// `urn:urdr:xpath`, Urdr's dynamic XPath evaluation, which
    /// `xsl:evaluate` runs on (decision `xsl-evaluate`), prefix `xpath`.
    Xpath,
    /// `urn:urdr`, Urdr's own functions, prefix `urdr`: the unparsed
    /// entities of a document (decision `unparsed-entity-functions`). Its
    /// updating functions, `urdr:delete-document` and
    /// `urdr:rename-document` (decision U-D4), are not in the table: the
    /// query layers handle them.
    Urdr,
    /// `http://expath.org/ns/file`, the EXPath File Module 4.0, prefix
    /// `file`: files and folders the server opens to queries (P1-21).
    /// The evaluator runs these functions: they need the query's host.
    File,
}

impl Namespace {
    /// The namespace URI.
    #[must_use]
    pub fn uri(self) -> &'static str {
        match self {
            Namespace::Fn => "http://www.w3.org/2005/xpath-functions",
            Namespace::Math => "http://www.w3.org/2005/xpath-functions/math",
            Namespace::Map => "http://www.w3.org/2005/xpath-functions/map",
            Namespace::Array => "http://www.w3.org/2005/xpath-functions/array",
            Namespace::Ft => FT_NAMESPACE,
            Namespace::Validate => VALIDATE_NAMESPACE,
            Namespace::Xpath => XPATH_NAMESPACE,
            Namespace::Urdr => URDR_NAMESPACE,
            Namespace::File => FILE_NAMESPACE,
        }
    }

    /// The prefix the namespace is usually bound to: `fn`, `math`, `map`,
    /// `array`, `ft`, `validate`, `xpath`, `urdr` or `file`.
    #[must_use]
    pub fn prefix(self) -> &'static str {
        match self {
            Namespace::Fn => "fn",
            Namespace::Math => "math",
            Namespace::Map => "map",
            Namespace::Array => "array",
            Namespace::Ft => "ft",
            Namespace::Validate => "validate",
            Namespace::Xpath => "xpath",
            Namespace::Urdr => "urdr",
            Namespace::File => "file",
        }
    }

    /// The namespace with this URI, if built-in functions live there.
    #[must_use]
    pub fn from_uri(uri: &str) -> Option<Namespace> {
        [
            Namespace::Fn,
            Namespace::Math,
            Namespace::Map,
            Namespace::Array,
            Namespace::Ft,
            Namespace::Validate,
            Namespace::Xpath,
            Namespace::Urdr,
            Namespace::File,
        ]
        .into_iter()
        .find(|ns| ns.uri() == uri)
    }
}

/// The namespace of Urdr's full-text search functions.
pub const FT_NAMESPACE: &str = "urn:urdr:ft";

/// The namespace of Urdr's validation functions.
pub const VALIDATE_NAMESPACE: &str = "urn:urdr:validate";

/// The namespace of Urdr's dynamic XPath evaluation (decision
/// `xsl-evaluate`).
pub const XPATH_NAMESPACE: &str = "urn:urdr:xpath";

/// `urn:urdr`, Urdr's own functions, prefix `urdr`: the unparsed-entity
/// functions, and the document functions of XQuery Update (decision U-D4),
/// which the query layers handle themselves.
pub const URDR_NAMESPACE: &str = "urn:urdr";

/// The namespace of the EXPath File Module, and of its error codes
/// (`file:not-found` and so on).
pub const FILE_NAMESPACE: &str = "http://expath.org/ns/file";

/// One built-in function: a name and the arities it accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinFunction {
    /// Namespace of the function name.
    pub namespace: Namespace,
    /// Local part of the function name.
    pub local: &'static str,
    /// Bit `n` is set when the function accepts exactly `n` arguments.
    arities: u32,
    /// Accepts this many arguments or more (`fn:concat`).
    variadic_from: Option<u8>,
    /// The language version the function first appears in.
    pub since: Version,
    /// An arity added in a later version than the function itself
    /// (`fn:round#2` in 3.0), with that version.
    later_arity: Option<(u8, Version)>,
}

impl BuiltinFunction {
    /// Whether the function accepts `arity` arguments.
    #[must_use]
    pub fn accepts(&self, arity: usize) -> bool {
        self.variadic_from
            .is_some_and(|min| arity >= usize::from(min))
            || (arity < 32 && self.arities & (1 << arity) != 0)
    }

    /// Whether the function exists in `version`.
    #[must_use]
    pub fn available_in(&self, version: Version) -> bool {
        version >= self.since
    }

    /// The fixed numbers of arguments the function accepts in `version`,
    /// smallest first; see also [`BuiltinFunction::variadic_from`].
    #[must_use]
    pub fn arities_in(&self, version: Version) -> Vec<usize> {
        (0..32).filter(|&n| self.accepts_in(n, version)).collect()
    }

    /// The function accepts this many arguments or more (`fn:concat`).
    #[must_use]
    pub fn variadic_from(&self) -> Option<usize> {
        self.variadic_from.map(usize::from)
    }

    /// Whether the function accepts `arity` arguments in `version`.
    #[must_use]
    pub fn accepts_in(&self, arity: usize, version: Version) -> bool {
        self.available_in(version)
            && self.accepts(arity)
            && self
                .later_arity
                .is_none_or(|(n, since)| usize::from(n) != arity || version >= since)
    }

    /// The function's position in [`FUNCTIONS`], for a table with one
    /// entry per function: looking a function up there by its position
    /// costs nothing, where finding it by name compares strings.
    ///
    /// A function found with [`lookup`] is a reference into the table, so
    /// its position follows from where it lies. A copy is found by name.
    /// `None` only for a function that is not in the table, which this
    /// crate never gives out.
    #[must_use]
    pub fn index(&self) -> Option<usize> {
        let size = std::mem::size_of::<BuiltinFunction>();
        let first = FUNCTIONS.as_ptr().addr();
        let offset = std::ptr::from_ref(self).addr().wrapping_sub(first);
        if offset % size == 0 && offset / size < FUNCTIONS.len() {
            return Some(offset / size);
        }
        FUNCTIONS
            .binary_search_by(|f| (f.namespace, f.local).cmp(&(self.namespace, self.local)))
            .ok()
    }

    /// The function as first published in `version`.
    const fn from(mut self, version: Version) -> Self {
        self.since = version;
        self
    }

    /// The function with `arity` added in `version`.
    const fn arity_from(mut self, arity: u8, version: Version) -> Self {
        self.later_arity = Some((arity, version));
        self
    }
}

const fn sig(
    namespace: Namespace,
    local: &'static str,
    arities: u32,
    variadic_from: Option<u8>,
) -> BuiltinFunction {
    BuiltinFunction {
        namespace,
        local,
        arities,
        variadic_from,
        since: Version::V1_0,
        later_arity: None,
    }
}

/// Looks up a built-in function by expanded name, in the given language
/// version. Returns it whatever its arity; check [`BuiltinFunction::accepts`].
#[must_use]
pub fn lookup(
    namespace_uri: &str,
    local: &str,
    version: Version,
) -> Option<&'static BuiltinFunction> {
    let ns = Namespace::from_uri(namespace_uri)?;
    FUNCTIONS
        .binary_search_by(|f| (f.namespace, f.local).cmp(&(ns, local)))
        .ok()
        .map(|i| &FUNCTIONS[i])
        .filter(|f| f.available_in(version))
}

/// Every built-in function, sorted by namespace and local name.
pub static FUNCTIONS: &[BuiltinFunction] = &[
    sig(Namespace::Fn, "QName", 0b100, None),
    sig(Namespace::Fn, "abs", 0b10, None),
    sig(Namespace::Fn, "adjust-date-to-timezone", 0b110, None),
    sig(Namespace::Fn, "adjust-dateTime-to-timezone", 0b110, None),
    sig(Namespace::Fn, "adjust-time-to-timezone", 0b110, None),
    sig(Namespace::Fn, "analyze-string", 0b1100, None).from(Version::V3_0),
    sig(Namespace::Fn, "apply", 0b100, None).from(Version::V3_1),
    sig(Namespace::Fn, "available-environment-variables", 0b1, None).from(Version::V3_0),
    sig(Namespace::Fn, "avg", 0b10, None),
    sig(Namespace::Fn, "base-uri", 0b11, None),
    sig(Namespace::Fn, "boolean", 0b10, None),
    sig(Namespace::Fn, "ceiling", 0b10, None),
    sig(Namespace::Fn, "codepoint-equal", 0b100, None),
    sig(Namespace::Fn, "codepoints-to-string", 0b10, None),
    sig(Namespace::Fn, "collation-key", 0b110, None).from(Version::V3_1),
    sig(Namespace::Fn, "collection", 0b11, None),
    sig(Namespace::Fn, "compare", 0b1100, None),
    sig(Namespace::Fn, "concat", 0b100, Some(2)),
    sig(Namespace::Fn, "contains", 0b1100, None),
    sig(Namespace::Fn, "contains-token", 0b1100, None).from(Version::V3_1),
    sig(Namespace::Fn, "count", 0b10, None),
    sig(Namespace::Fn, "current-date", 0b1, None),
    sig(Namespace::Fn, "current-dateTime", 0b1, None),
    sig(Namespace::Fn, "current-time", 0b1, None),
    sig(Namespace::Fn, "data", 0b11, None).arity_from(0, Version::V3_0),
    sig(Namespace::Fn, "dateTime", 0b100, None),
    sig(Namespace::Fn, "day-from-date", 0b10, None),
    sig(Namespace::Fn, "day-from-dateTime", 0b10, None),
    sig(Namespace::Fn, "days-from-duration", 0b10, None),
    sig(Namespace::Fn, "deep-equal", 0b1100, None),
    sig(Namespace::Fn, "default-collation", 0b1, None),
    sig(Namespace::Fn, "default-language", 0b1, None).from(Version::V3_1),
    sig(Namespace::Fn, "distinct-values", 0b110, None),
    sig(Namespace::Fn, "doc", 0b10, None),
    sig(Namespace::Fn, "doc-available", 0b10, None),
    sig(Namespace::Fn, "document-uri", 0b11, None).arity_from(0, Version::V3_0),
    sig(Namespace::Fn, "element-with-id", 0b110, None),
    sig(Namespace::Fn, "empty", 0b10, None),
    sig(Namespace::Fn, "encode-for-uri", 0b10, None),
    sig(Namespace::Fn, "ends-with", 0b1100, None),
    sig(Namespace::Fn, "environment-variable", 0b10, None).from(Version::V3_0),
    sig(Namespace::Fn, "error", 0b1111, None),
    sig(Namespace::Fn, "escape-html-uri", 0b10, None),
    sig(Namespace::Fn, "exactly-one", 0b10, None),
    sig(Namespace::Fn, "exists", 0b10, None),
    sig(Namespace::Fn, "false", 0b1, None),
    sig(Namespace::Fn, "filter", 0b100, None).from(Version::V3_0),
    sig(Namespace::Fn, "floor", 0b10, None),
    sig(Namespace::Fn, "fold-left", 0b1000, None).from(Version::V3_0),
    sig(Namespace::Fn, "fold-right", 0b1000, None).from(Version::V3_0),
    sig(Namespace::Fn, "for-each", 0b100, None).from(Version::V3_0),
    sig(Namespace::Fn, "for-each-pair", 0b1000, None).from(Version::V3_0),
    sig(Namespace::Fn, "format-date", 0b100100, None).from(Version::V3_0),
    sig(Namespace::Fn, "format-dateTime", 0b100100, None).from(Version::V3_0),
    sig(Namespace::Fn, "format-integer", 0b1100, None).from(Version::V3_0),
    sig(Namespace::Fn, "format-number", 0b1100, None).from(Version::V3_0),
    sig(Namespace::Fn, "format-time", 0b100100, None).from(Version::V3_0),
    sig(Namespace::Fn, "function-arity", 0b10, None).from(Version::V3_0),
    sig(Namespace::Fn, "function-lookup", 0b100, None).from(Version::V3_0),
    sig(Namespace::Fn, "function-name", 0b10, None).from(Version::V3_0),
    sig(Namespace::Fn, "generate-id", 0b11, None).from(Version::V3_0),
    sig(Namespace::Fn, "has-children", 0b11, None).from(Version::V3_0),
    sig(Namespace::Fn, "head", 0b10, None).from(Version::V3_0),
    sig(Namespace::Fn, "hours-from-dateTime", 0b10, None),
    sig(Namespace::Fn, "hours-from-duration", 0b10, None),
    sig(Namespace::Fn, "hours-from-time", 0b10, None),
    sig(Namespace::Fn, "id", 0b110, None),
    sig(Namespace::Fn, "idref", 0b110, None),
    sig(Namespace::Fn, "implicit-timezone", 0b1, None),
    sig(Namespace::Fn, "in-scope-prefixes", 0b10, None),
    sig(Namespace::Fn, "index-of", 0b1100, None),
    sig(Namespace::Fn, "innermost", 0b10, None).from(Version::V3_0),
    sig(Namespace::Fn, "insert-before", 0b1000, None),
    sig(Namespace::Fn, "iri-to-uri", 0b10, None),
    sig(Namespace::Fn, "json-doc", 0b110, None).from(Version::V3_1),
    sig(Namespace::Fn, "json-to-xml", 0b110, None).from(Version::V3_1),
    sig(Namespace::Fn, "lang", 0b110, None),
    sig(Namespace::Fn, "last", 0b1, None),
    sig(Namespace::Fn, "load-xquery-module", 0b110, None).from(Version::V3_1),
    sig(Namespace::Fn, "local-name", 0b11, None),
    sig(Namespace::Fn, "local-name-from-QName", 0b10, None),
    sig(Namespace::Fn, "lower-case", 0b10, None),
    sig(Namespace::Fn, "matches", 0b1100, None),
    sig(Namespace::Fn, "max", 0b110, None),
    sig(Namespace::Fn, "min", 0b110, None),
    sig(Namespace::Fn, "minutes-from-dateTime", 0b10, None),
    sig(Namespace::Fn, "minutes-from-duration", 0b10, None),
    sig(Namespace::Fn, "minutes-from-time", 0b10, None),
    sig(Namespace::Fn, "month-from-date", 0b10, None),
    sig(Namespace::Fn, "month-from-dateTime", 0b10, None),
    sig(Namespace::Fn, "months-from-duration", 0b10, None),
    sig(Namespace::Fn, "name", 0b11, None),
    sig(Namespace::Fn, "namespace-uri", 0b11, None),
    sig(Namespace::Fn, "namespace-uri-for-prefix", 0b100, None),
    sig(Namespace::Fn, "namespace-uri-from-QName", 0b10, None),
    sig(Namespace::Fn, "nilled", 0b11, None).arity_from(0, Version::V3_0),
    sig(Namespace::Fn, "node-name", 0b11, None).arity_from(0, Version::V3_0),
    sig(Namespace::Fn, "normalize-space", 0b11, None),
    sig(Namespace::Fn, "normalize-unicode", 0b110, None),
    sig(Namespace::Fn, "not", 0b10, None),
    sig(Namespace::Fn, "number", 0b11, None),
    sig(Namespace::Fn, "one-or-more", 0b10, None),
    sig(Namespace::Fn, "outermost", 0b10, None).from(Version::V3_0),
    sig(Namespace::Fn, "parse-ietf-date", 0b10, None).from(Version::V3_1),
    sig(Namespace::Fn, "parse-json", 0b110, None).from(Version::V3_1),
    sig(Namespace::Fn, "parse-xml", 0b10, None).from(Version::V3_0),
    sig(Namespace::Fn, "parse-xml-fragment", 0b10, None).from(Version::V3_0),
    sig(Namespace::Fn, "path", 0b11, None).from(Version::V3_0),
    sig(Namespace::Fn, "position", 0b1, None),
    sig(Namespace::Fn, "prefix-from-QName", 0b10, None),
    sig(Namespace::Fn, "random-number-generator", 0b11, None).from(Version::V3_1),
    sig(Namespace::Fn, "remove", 0b100, None),
    sig(Namespace::Fn, "replace", 0b11000, None),
    sig(Namespace::Fn, "resolve-QName", 0b100, None),
    sig(Namespace::Fn, "resolve-uri", 0b110, None),
    sig(Namespace::Fn, "reverse", 0b10, None),
    sig(Namespace::Fn, "root", 0b11, None),
    sig(Namespace::Fn, "round", 0b110, None).arity_from(2, Version::V3_0),
    sig(Namespace::Fn, "round-half-to-even", 0b110, None),
    sig(Namespace::Fn, "seconds-from-dateTime", 0b10, None),
    sig(Namespace::Fn, "seconds-from-duration", 0b10, None),
    sig(Namespace::Fn, "seconds-from-time", 0b10, None),
    sig(Namespace::Fn, "serialize", 0b110, None).from(Version::V3_0),
    sig(Namespace::Fn, "sort", 0b1110, None).from(Version::V3_1),
    sig(Namespace::Fn, "starts-with", 0b1100, None),
    sig(Namespace::Fn, "static-base-uri", 0b1, None),
    sig(Namespace::Fn, "string", 0b11, None),
    sig(Namespace::Fn, "string-join", 0b110, None).arity_from(1, Version::V3_0),
    sig(Namespace::Fn, "string-length", 0b11, None),
    sig(Namespace::Fn, "string-to-codepoints", 0b10, None),
    sig(Namespace::Fn, "subsequence", 0b1100, None),
    sig(Namespace::Fn, "substring", 0b1100, None),
    sig(Namespace::Fn, "substring-after", 0b1100, None),
    sig(Namespace::Fn, "substring-before", 0b1100, None),
    sig(Namespace::Fn, "sum", 0b110, None),
    sig(Namespace::Fn, "tail", 0b10, None).from(Version::V3_0),
    sig(Namespace::Fn, "timezone-from-date", 0b10, None),
    sig(Namespace::Fn, "timezone-from-dateTime", 0b10, None),
    sig(Namespace::Fn, "timezone-from-time", 0b10, None),
    sig(Namespace::Fn, "tokenize", 0b1110, None).arity_from(1, Version::V3_1),
    sig(Namespace::Fn, "trace", 0b110, None).arity_from(1, Version::V3_1),
    sig(Namespace::Fn, "transform", 0b10, None).from(Version::V3_1),
    sig(Namespace::Fn, "translate", 0b1000, None),
    sig(Namespace::Fn, "true", 0b1, None),
    sig(Namespace::Fn, "unordered", 0b10, None),
    sig(Namespace::Fn, "unparsed-text", 0b110, None).from(Version::V3_0),
    sig(Namespace::Fn, "unparsed-text-available", 0b110, None).from(Version::V3_0),
    sig(Namespace::Fn, "unparsed-text-lines", 0b110, None).from(Version::V3_0),
    sig(Namespace::Fn, "upper-case", 0b10, None),
    sig(Namespace::Fn, "uri-collection", 0b11, None).from(Version::V3_0),
    sig(Namespace::Fn, "xml-to-json", 0b110, None).from(Version::V3_1),
    sig(Namespace::Fn, "year-from-date", 0b10, None),
    sig(Namespace::Fn, "year-from-dateTime", 0b10, None),
    sig(Namespace::Fn, "years-from-duration", 0b10, None),
    sig(Namespace::Fn, "zero-or-one", 0b10, None),
    sig(Namespace::Math, "acos", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "asin", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "atan", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "atan2", 0b100, None).from(Version::V3_0),
    sig(Namespace::Math, "cos", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "exp", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "exp10", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "log", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "log10", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "pi", 0b1, None).from(Version::V3_0),
    sig(Namespace::Math, "pow", 0b100, None).from(Version::V3_0),
    sig(Namespace::Math, "sin", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "sqrt", 0b10, None).from(Version::V3_0),
    sig(Namespace::Math, "tan", 0b10, None).from(Version::V3_0),
    sig(Namespace::Map, "contains", 0b100, None).from(Version::V3_1),
    sig(Namespace::Map, "entry", 0b100, None).from(Version::V3_1),
    sig(Namespace::Map, "find", 0b100, None).from(Version::V3_1),
    sig(Namespace::Map, "for-each", 0b100, None).from(Version::V3_1),
    sig(Namespace::Map, "get", 0b100, None).from(Version::V3_1),
    sig(Namespace::Map, "keys", 0b10, None).from(Version::V3_1),
    sig(Namespace::Map, "merge", 0b110, None).from(Version::V3_1),
    sig(Namespace::Map, "put", 0b1000, None).from(Version::V3_1),
    sig(Namespace::Map, "remove", 0b100, None).from(Version::V3_1),
    sig(Namespace::Map, "size", 0b10, None).from(Version::V3_1),
    sig(Namespace::Array, "append", 0b100, None).from(Version::V3_1),
    sig(Namespace::Array, "filter", 0b100, None).from(Version::V3_1),
    sig(Namespace::Array, "flatten", 0b10, None).from(Version::V3_1),
    sig(Namespace::Array, "fold-left", 0b1000, None).from(Version::V3_1),
    sig(Namespace::Array, "fold-right", 0b1000, None).from(Version::V3_1),
    sig(Namespace::Array, "for-each", 0b100, None).from(Version::V3_1),
    sig(Namespace::Array, "for-each-pair", 0b1000, None).from(Version::V3_1),
    sig(Namespace::Array, "get", 0b100, None).from(Version::V3_1),
    sig(Namespace::Array, "head", 0b10, None).from(Version::V3_1),
    sig(Namespace::Array, "insert-before", 0b1000, None).from(Version::V3_1),
    sig(Namespace::Array, "join", 0b10, None).from(Version::V3_1),
    sig(Namespace::Array, "put", 0b1000, None).from(Version::V3_1),
    sig(Namespace::Array, "remove", 0b100, None).from(Version::V3_1),
    sig(Namespace::Array, "reverse", 0b10, None).from(Version::V3_1),
    sig(Namespace::Array, "size", 0b10, None).from(Version::V3_1),
    sig(Namespace::Array, "sort", 0b1110, None).from(Version::V3_1),
    sig(Namespace::Array, "subarray", 0b1100, None).from(Version::V3_1),
    sig(Namespace::Array, "tail", 0b10, None).from(Version::V3_1),
    sig(Namespace::Ft, "locate", 0b1100, None),
    sig(Namespace::Ft, "score", 0b10, None),
    sig(Namespace::Ft, "search", 0b1100, None),
    sig(Namespace::Ft, "snippet", 0b1100, None),
    sig(Namespace::Validate, "rng", 0b1100, None),
    sig(Namespace::Validate, "rng-report", 0b1100, None),
    sig(Namespace::Validate, "schematron", 0b1100, None),
    sig(Namespace::Validate, "schematron-report", 0b1100, None),
    sig(Namespace::Xpath, "evaluate", 0b110, None),
    sig(Namespace::Urdr, "accumulator-applicable", 0b100, None),
    sig(Namespace::Urdr, "accumulator-original", 0b10, None),
    sig(Namespace::Urdr, "analyze-string", 0b1100, None),
    sig(Namespace::Urdr, "attributes-first", 0b10, None),
    sig(Namespace::Urdr, "copy-accumulators", 0b100, None),
    sig(Namespace::Urdr, "format-numbers", 0b100_0000, None),
    sig(Namespace::Urdr, "group-adjacent", 0b100, None),
    sig(Namespace::Urdr, "group-by", 0b100, None),
    sig(Namespace::Urdr, "guard", 0b1000, None),
    sig(Namespace::Urdr, "in-scope-namespaces", 0b10, None),
    sig(Namespace::Urdr, "result-document", 0b100, None),
    sig(Namespace::Urdr, "result-documents", 0b1, None),
    sig(Namespace::Urdr, "simple-content", 0b100, None),
    sig(Namespace::Urdr, "unescaped-text", 0b10, None),
    sig(Namespace::Urdr, "unparsed-entity-public-id", 0b100, None),
    sig(Namespace::Urdr, "unparsed-entity-uri", 0b100, None),
    sig(Namespace::Urdr, "use-accumulators", 0b100, None),
    sig(Namespace::Urdr, "validate", 0b100, None),
    sig(Namespace::Urdr, "xml-starts", 0b10, None),
    sig(Namespace::File, "append", 0b1100, None),
    sig(Namespace::File, "append-binary", 0b100, None),
    sig(Namespace::File, "append-text", 0b1100, None),
    sig(Namespace::File, "append-text-lines", 0b1100, None),
    sig(Namespace::File, "base-dir", 0b1, None),
    sig(Namespace::File, "children", 0b10, None),
    sig(Namespace::File, "copy", 0b100, None),
    sig(Namespace::File, "create-dir", 0b10, None),
    sig(Namespace::File, "delete", 0b110, None),
    sig(Namespace::File, "descendants", 0b10, None),
    sig(Namespace::File, "dir-separator", 0b1, None),
    sig(Namespace::File, "exists", 0b10, None),
    sig(Namespace::File, "is-absolute", 0b10, None),
    sig(Namespace::File, "is-dir", 0b10, None),
    sig(Namespace::File, "is-file", 0b10, None),
    sig(Namespace::File, "last-modified", 0b10, None),
    sig(Namespace::File, "line-separator", 0b1, None),
    sig(Namespace::File, "list", 0b1110, None),
    sig(Namespace::File, "move", 0b100, None),
    sig(Namespace::File, "name", 0b10, None),
    sig(Namespace::File, "parent", 0b10, None),
    sig(Namespace::File, "path-separator", 0b1, None),
    sig(Namespace::File, "path-to-native", 0b10, None),
    sig(Namespace::File, "path-to-uri", 0b10, None),
    sig(Namespace::File, "read-binary", 0b1110, None),
    sig(Namespace::File, "read-text", 0b1110, None),
    sig(Namespace::File, "read-text-lines", 0b1110, None),
    sig(Namespace::File, "resolve-path", 0b110, None),
    sig(Namespace::File, "size", 0b10, None),
    sig(Namespace::File, "write", 0b1100, None),
    sig(Namespace::File, "write-binary", 0b100, None),
    sig(Namespace::File, "write-text", 0b1100, None),
    sig(Namespace::File, "write-text-lines", 0b1100, None),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted() {
        for w in FUNCTIONS.windows(2) {
            assert!(
                (w[0].namespace, w[0].local) < (w[1].namespace, w[1].local),
                "{:?} before {:?}",
                w[0].local,
                w[1].local
            );
        }
    }

    #[test]
    fn every_function_knows_its_position() {
        for (i, f) in FUNCTIONS.iter().enumerate() {
            assert_eq!(f.index(), Some(i), "{}", f.local);
            // A copy lies elsewhere and is found by its name.
            let copy = *f;
            assert_eq!(copy.index(), Some(i), "a copy of {}", f.local);
        }
        let abs = lookup(Namespace::Fn.uri(), "abs", Version::V3_1).expect("built in");
        assert_eq!(abs.index(), Some(1));
    }

    #[test]
    fn lookups() {
        let fn_ns = Namespace::Fn.uri();
        let concat = lookup(fn_ns, "concat", Version::V3_1).expect("built in");
        assert!(!concat.accepts(1));
        assert!(concat.accepts(2) && concat.accepts(40));
        let substring = lookup(fn_ns, "substring", Version::V3_1).expect("built in");
        assert!(substring.accepts(2) && substring.accepts(3) && !substring.accepts(4));
        assert!(
            lookup(Namespace::Math.uri(), "pi", Version::V3_1)
                .expect("built in")
                .accepts(0)
        );
        assert!(lookup(Namespace::Map.uri(), "merge", Version::V3_1).is_some());
        assert!(lookup(Namespace::Array.uri(), "fold-left", Version::V3_1).is_some());
        assert!(lookup(fn_ns, "no-such-function", Version::V3_1).is_none());
        assert!(lookup("http://example.com", "concat", Version::V3_1).is_none());
        assert!(lookup(FT_NAMESPACE, "search", Version::V3_1).is_some_and(|f| f.accepts(3)));
        assert!(
            lookup(VALIDATE_NAMESPACE, "schematron-report", Version::V3_1)
                .is_some_and(|f| f.accepts(2) && f.accepts(3))
        );
        assert!(
            lookup(XPATH_NAMESPACE, "evaluate", Version::V3_1)
                .is_some_and(|f| f.accepts(1) && f.accepts(2) && !f.accepts(3))
        );
        assert!(
            lookup(URDR_NAMESPACE, "unparsed-entity-uri", Version::V3_1)
                .is_some_and(|f| f.accepts(2) && !f.accepts(1))
        );
        assert!(lookup(URDR_NAMESPACE, "delete-document", Version::V3_1).is_none());
        // 197 of Functions and Operators, 4 of Urdr's `ft`, 4 of `validate`,
        // 1 of `xpath`, 19 of `urdr`, 33 of `file`.
        assert_eq!(FUNCTIONS.len(), 258);
        assert!(
            lookup(FILE_NAMESPACE, "read-text", Version::V3_1)
                .is_some_and(|f| f.accepts(1) && f.accepts(3) && !f.accepts(4))
        );
    }
}
