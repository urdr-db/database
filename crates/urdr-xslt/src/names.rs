//! Namespaces and the vocabulary of XSLT 3.0: which elements exist, where
//! they may appear and which attributes they take (the element syntax
//! summary, appendix D of the specification).

/// The XSLT namespace.
pub const XSLT_NS: &str = "http://www.w3.org/1999/XSL/Transform";
/// The `xml` namespace.
pub const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
/// XML Schema.
pub const XS_NS: &str = "http://www.w3.org/2001/XMLSchema";
/// Functions and operators.
pub const FN_NS: &str = "http://www.w3.org/2005/xpath-functions";
/// Error codes.
pub const ERR_NS: &str = "http://www.w3.org/2005/xqt-errors";

/// Where an XSLT element may appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// A top-level declaration, a child of `xsl:stylesheet` or
    /// `xsl:package`.
    Declaration,
    /// An instruction, inside a sequence constructor.
    Instruction,
    /// Only as a child of particular elements (`xsl:when`, `xsl:sort`...).
    Other,
    /// The root of a module (`xsl:stylesheet`, `xsl:transform`,
    /// `xsl:package`).
    Root,
}

/// The syntax of one XSLT element.
#[derive(Debug, Clone, Copy)]
pub struct ElementSyntax {
    /// Local name.
    pub name: &'static str,
    /// Where it may appear. `xsl:param` and `xsl:variable` are both
    /// declarations and instructions or children; see [`also_instruction`].
    pub role: Role,
    /// Attributes it must have.
    pub required: &'static [&'static str],
    /// Attributes it may have, besides the required ones and the standard
    /// attributes.
    pub optional: &'static [&'static str],
}

/// Serialization attributes shared by `xsl:output` and
/// `xsl:result-document`.
const SERIALIZATION: &[&str] = &[
    "method",
    "allow-duplicate-names",
    "build-tree",
    "byte-order-mark",
    "cdata-section-elements",
    "doctype-public",
    "doctype-system",
    "encoding",
    "escape-uri-attributes",
    "html-version",
    "include-content-type",
    "indent",
    "item-separator",
    "json-node-output-method",
    "media-type",
    "normalization-form",
    "omit-xml-declaration",
    "parameter-document",
    "standalone",
    "suppress-indentation",
    "undeclare-prefixes",
    "use-character-maps",
];

macro_rules! syntax {
    ($name:literal, $role:ident, [$($req:literal),*], [$($opt:literal),*]) => {
        ElementSyntax {
            name: $name,
            role: Role::$role,
            required: &[$($req),*],
            optional: &[$($opt),*],
        }
    };
}

/// Every XSLT 3.0 element.
pub const ELEMENTS: &[ElementSyntax] = &[
    syntax!("accept", Other, ["component", "names", "visibility"], []),
    syntax!(
        "accumulator",
        Declaration,
        ["name", "initial-value"],
        ["as", "streamable"]
    ),
    syntax!("accumulator-rule", Other, ["match"], ["phase", "select"]),
    syntax!(
        "analyze-string",
        Instruction,
        ["select", "regex"],
        ["flags"]
    ),
    syntax!("apply-imports", Instruction, [], []),
    syntax!("apply-templates", Instruction, [], ["select", "mode"]),
    syntax!("assert", Instruction, ["test"], ["select", "error-code"]),
    syntax!(
        "attribute",
        Instruction,
        ["name"],
        ["namespace", "select", "separator", "type", "validation"]
    ),
    syntax!(
        "attribute-set",
        Declaration,
        ["name"],
        ["use-attribute-sets", "visibility", "streamable"]
    ),
    syntax!("break", Instruction, [], ["select"]),
    syntax!("call-template", Instruction, ["name"], []),
    syntax!("catch", Other, [], ["errors", "select"]),
    syntax!(
        "character-map",
        Declaration,
        ["name"],
        ["use-character-maps"]
    ),
    syntax!("choose", Instruction, [], []),
    syntax!("comment", Instruction, [], ["select"]),
    syntax!("context-item", Other, [], ["as", "use"]),
    syntax!(
        "copy",
        Instruction,
        [],
        [
            "select",
            "copy-namespaces",
            "inherit-namespaces",
            "use-attribute-sets",
            "type",
            "validation"
        ]
    ),
    syntax!(
        "copy-of",
        Instruction,
        ["select"],
        ["copy-accumulators", "copy-namespaces", "type", "validation"]
    ),
    syntax!(
        "decimal-format",
        Declaration,
        [],
        [
            "name",
            "decimal-separator",
            "grouping-separator",
            "infinity",
            "minus-sign",
            "exponent-separator",
            "NaN",
            "percent",
            "per-mille",
            "zero-digit",
            "digit",
            "pattern-separator"
        ]
    ),
    syntax!("document", Instruction, [], ["validation", "type"]),
    syntax!(
        "element",
        Instruction,
        ["name"],
        [
            "namespace",
            "inherit-namespaces",
            "use-attribute-sets",
            "type",
            "validation"
        ]
    ),
    syntax!(
        "evaluate",
        Instruction,
        ["xpath"],
        [
            "as",
            "base-uri",
            "with-params",
            "context-item",
            "namespace-context",
            "schema-aware"
        ]
    ),
    syntax!(
        "expose",
        Declaration,
        ["component", "names", "visibility"],
        []
    ),
    syntax!("fallback", Instruction, [], []),
    syntax!("for-each", Instruction, ["select"], []),
    syntax!(
        "for-each-group",
        Instruction,
        ["select"],
        [
            "group-by",
            "group-adjacent",
            "group-starting-with",
            "group-ending-with",
            "composite",
            "collation"
        ]
    ),
    syntax!("fork", Instruction, [], []),
    syntax!(
        "function",
        Declaration,
        ["name"],
        [
            "as",
            "visibility",
            "streamability",
            "override-extension-function",
            "override",
            "new-each-time",
            "cache"
        ]
    ),
    syntax!("global-context-item", Declaration, [], ["as", "use"]),
    syntax!("if", Instruction, ["test"], []),
    syntax!("import", Declaration, ["href"], []),
    syntax!(
        "import-schema",
        Declaration,
        [],
        ["namespace", "schema-location"]
    ),
    syntax!("include", Declaration, ["href"], []),
    syntax!("iterate", Instruction, ["select"], []),
    syntax!(
        "key",
        Declaration,
        ["name", "match"],
        ["use", "composite", "collation"]
    ),
    syntax!("map", Instruction, [], []),
    syntax!("map-entry", Instruction, ["key"], ["select"]),
    syntax!("matching-substring", Other, [], []),
    syntax!("merge", Instruction, [], []),
    syntax!("merge-action", Other, [], []),
    syntax!(
        "merge-key",
        Other,
        [],
        [
            "select",
            "lang",
            "order",
            "collation",
            "case-order",
            "data-type"
        ]
    ),
    syntax!(
        "merge-source",
        Other,
        ["select"],
        [
            "name",
            "for-each-item",
            "for-each-source",
            "streamable",
            "use-accumulators",
            "sort-before-merge",
            "validation",
            "type"
        ]
    ),
    syntax!(
        "message",
        Instruction,
        [],
        ["select", "terminate", "error-code"]
    ),
    syntax!(
        "mode",
        Declaration,
        [],
        [
            "name",
            "streamable",
            "use-accumulators",
            "on-no-match",
            "on-multiple-match",
            "warning-on-no-match",
            "warning-on-multiple-match",
            "typed",
            "visibility"
        ]
    ),
    syntax!("namespace", Instruction, ["name"], ["select"]),
    syntax!(
        "namespace-alias",
        Declaration,
        ["stylesheet-prefix", "result-prefix"],
        []
    ),
    syntax!("next-iteration", Instruction, [], []),
    syntax!("next-match", Instruction, [], []),
    syntax!("non-matching-substring", Other, [], []),
    syntax!(
        "number",
        Instruction,
        [],
        [
            "value",
            "select",
            "level",
            "count",
            "from",
            "format",
            "lang",
            "letter-value",
            "ordinal",
            "start-at",
            "grouping-separator",
            "grouping-size"
        ]
    ),
    syntax!("on-completion", Other, [], ["select"]),
    syntax!("on-empty", Instruction, [], ["select"]),
    syntax!("on-non-empty", Instruction, [], ["select"]),
    syntax!("otherwise", Other, [], []),
    syntax!(
        "output",
        Declaration,
        [],
        [
            "name",
            "method",
            "allow-duplicate-names",
            "build-tree",
            "byte-order-mark",
            "cdata-section-elements",
            "doctype-public",
            "doctype-system",
            "encoding",
            "escape-uri-attributes",
            "html-version",
            "include-content-type",
            "indent",
            "item-separator",
            "json-node-output-method",
            "media-type",
            "normalization-form",
            "omit-xml-declaration",
            "parameter-document",
            "standalone",
            "suppress-indentation",
            "undeclare-prefixes",
            "use-character-maps",
            "version"
        ]
    ),
    syntax!("output-character", Other, ["character", "string"], []),
    syntax!("override", Other, [], []),
    syntax!(
        "package",
        Root,
        [],
        [
            "id",
            "name",
            "package-version",
            "input-type-annotations",
            "declared-modes"
        ]
    ),
    syntax!(
        "param",
        Declaration,
        ["name"],
        ["select", "as", "required", "tunnel", "static"]
    ),
    syntax!("perform-sort", Instruction, [], ["select"]),
    syntax!("preserve-space", Declaration, ["elements"], []),
    syntax!("processing-instruction", Instruction, ["name"], ["select"]),
    syntax!(
        "result-document",
        Instruction,
        [],
        [
            "format",
            "href",
            "validation",
            "type",
            "output-version",
            "method",
            "allow-duplicate-names",
            "build-tree",
            "byte-order-mark",
            "cdata-section-elements",
            "doctype-public",
            "doctype-system",
            "encoding",
            "escape-uri-attributes",
            "html-version",
            "include-content-type",
            "indent",
            "item-separator",
            "json-node-output-method",
            "media-type",
            "normalization-form",
            "omit-xml-declaration",
            "parameter-document",
            "standalone",
            "suppress-indentation",
            "undeclare-prefixes",
            "use-character-maps"
        ]
    ),
    syntax!("sequence", Instruction, [], ["select"]),
    syntax!(
        "sort",
        Other,
        [],
        [
            "select",
            "lang",
            "order",
            "collation",
            "stable",
            "case-order",
            "data-type"
        ]
    ),
    syntax!(
        "source-document",
        Instruction,
        ["href"],
        ["streamable", "use-accumulators", "validation", "type"]
    ),
    syntax!("strip-space", Declaration, ["elements"], []),
    syntax!("stylesheet", Root, [], ["id", "input-type-annotations"]),
    syntax!(
        "template",
        Declaration,
        [],
        ["match", "name", "priority", "mode", "as", "visibility"]
    ),
    syntax!("text", Instruction, [], ["disable-output-escaping"]),
    syntax!("transform", Root, [], ["id", "input-type-annotations"]),
    syntax!("try", Instruction, [], ["select", "rollback-output"]),
    syntax!("use-package", Declaration, ["name"], ["package-version"]),
    syntax!(
        "value-of",
        Instruction,
        [],
        ["select", "separator", "disable-output-escaping"]
    ),
    syntax!(
        "variable",
        Declaration,
        ["name"],
        ["select", "as", "static", "visibility"]
    ),
    syntax!("when", Other, ["test"], []),
    syntax!("where-populated", Instruction, [], []),
    syntax!("with-param", Other, ["name"], ["select", "as", "tunnel"]),
];

/// The standard attributes every XSLT element may carry, unprefixed
/// (section 3.5).
pub const STANDARD_ATTRIBUTES: &[&str] = &[
    "default-collation",
    "default-mode",
    "default-validation",
    "exclude-result-prefixes",
    "expand-text",
    "extension-element-prefixes",
    "use-when",
    "version",
    "xpath-default-namespace",
];

/// The syntax of `xsl:local`, if it is an XSLT 3.0 element.
#[must_use]
pub fn element(local: &str) -> Option<&'static ElementSyntax> {
    ELEMENTS.iter().find(|e| e.name == local)
}

/// The XSLT element a misspelt `xsl:local` likely meant, among those of
/// `role` (any role when `None`), for "did you mean" in messages.
#[must_use]
pub fn closest_element(local: &str, role: Option<Role>) -> Option<&'static str> {
    let names = ELEMENTS
        .iter()
        .filter(|e| {
            role.is_none_or(|r| e.role == r || (r == Role::Instruction && also_instruction(e.name)))
        })
        .map(|e| e.name);
    urdr_xq_syntax::suggest::closest(local, names)
}

/// " Did you mean xsl:…?" for a misspelt XSLT element, or nothing.
#[must_use]
pub fn element_suggestion(local: &str, role: Option<Role>) -> String {
    closest_element(local, role)
        .map(|n| format!(". Did you mean xsl:{n}?"))
        .unwrap_or_default()
}

/// How to declare an undeclared namespace prefix in a stylesheet, for
/// the message of `XPST0081`: `xmlns:` on `xsl:stylesheet`, with the
/// prefix's usual URI when it has one.
#[must_use]
pub fn declare_prefix_advice(prefix: &str) -> String {
    let uri = urdr_xq_analyze::well_known_namespace(prefix).unwrap_or("…its namespace URI…");
    format!(
        ". Declare it on xsl:stylesheet, or on an element around this one: xmlns:{prefix}=\"{uri}\""
    )
}

/// `xsl:variable` is an instruction too.
#[must_use]
pub fn also_instruction(local: &str) -> bool {
    local == "variable"
}

/// Whether `local` is a serialization attribute of `xsl:result-document`.
#[must_use]
pub fn is_serialization_attribute(local: &str) -> bool {
    SERIALIZATION.contains(&local)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sorted_and_unique() {
        for w in ELEMENTS.windows(2) {
            assert!(w[0].name < w[1].name, "{} then {}", w[0].name, w[1].name);
        }
    }

    #[test]
    fn lookups() {
        assert_eq!(element("template").map(|e| e.role), Some(Role::Declaration));
        assert_eq!(element("if").map(|e| e.required), Some(&["test"][..]));
        assert!(element("frobnicate").is_none());
        assert!(is_serialization_attribute("indent"));
    }
}
