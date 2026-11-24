//! Parameter and return types of the built-in functions, as written in
//! *XPath and XQuery Functions and Operators 3.1*.
//!
//! Generated from the specification's `function-catalog.xml` (W3C
//! `qtspecs` repository), like the table in [`crate::signatures`]. The
//! types are kept as the specification writes them; `none` is the return
//! type of `fn:error`, which never returns. They are used to decide
//! whether a function item matches a function type such as
//! `function(xs:string) as xs:integer`.

use crate::signatures::{BuiltinFunction, Namespace};

/// The parameter types and return type of the built-in function `f` with
/// `arity` arguments, or `None` for a function the 3.1 catalog does not
/// list (Urdr's own functions, and later versions').
#[must_use]
pub fn types(f: &BuiltinFunction, arity: usize) -> Option<(&'static [&'static str], &'static str)> {
    if f.namespace == Namespace::Fn && f.local == "concat" && arity >= 2 {
        return Some((&CONCAT_ARGS[..arity.min(CONCAT_ARGS.len())], "xs:string"))
            .filter(|(args, _)| args.len() == arity);
    }
    TYPES
        .binary_search_by(|(ns, local, args, _)| {
            (*ns, *local, args.len()).cmp(&(f.namespace, f.local, arity))
        })
        .ok()
        .map(|i| (TYPES[i].2, TYPES[i].3))
}

/// Enough `xs:anyAtomicType?` parameters for any call of `fn:concat`.
static CONCAT_ARGS: [&str; 64] = ["xs:anyAtomicType?"; 64];

type Entry = (
    Namespace,
    &'static str,
    &'static [&'static str],
    &'static str,
);

/// Sorted by namespace, local name and arity.
static TYPES: &[Entry] = &[
    (
        Namespace::Fn,
        "QName",
        &["xs:string?", "xs:string"],
        "xs:QName",
    ),
    (Namespace::Fn, "abs", &["xs:numeric?"], "xs:numeric?"),
    (
        Namespace::Fn,
        "adjust-date-to-timezone",
        &["xs:date?"],
        "xs:date?",
    ),
    (
        Namespace::Fn,
        "adjust-date-to-timezone",
        &["xs:date?", "xs:dayTimeDuration?"],
        "xs:date?",
    ),
    (
        Namespace::Fn,
        "adjust-dateTime-to-timezone",
        &["xs:dateTime?"],
        "xs:dateTime?",
    ),
    (
        Namespace::Fn,
        "adjust-dateTime-to-timezone",
        &["xs:dateTime?", "xs:dayTimeDuration?"],
        "xs:dateTime?",
    ),
    (
        Namespace::Fn,
        "adjust-time-to-timezone",
        &["xs:time?"],
        "xs:time?",
    ),
    (
        Namespace::Fn,
        "adjust-time-to-timezone",
        &["xs:time?", "xs:dayTimeDuration?"],
        "xs:time?",
    ),
    (
        Namespace::Fn,
        "analyze-string",
        &["xs:string?", "xs:string"],
        "element(fn:analyze-string-result)",
    ),
    (
        Namespace::Fn,
        "analyze-string",
        &["xs:string?", "xs:string", "xs:string"],
        "element(fn:analyze-string-result)",
    ),
    (
        Namespace::Fn,
        "available-environment-variables",
        &[],
        "xs:string*",
    ),
    (
        Namespace::Fn,
        "avg",
        &["xs:anyAtomicType*"],
        "xs:anyAtomicType?",
    ),
    (Namespace::Fn, "base-uri", &[], "xs:anyURI?"),
    (Namespace::Fn, "base-uri", &["node()?"], "xs:anyURI?"),
    (Namespace::Fn, "boolean", &["item()*"], "xs:boolean"),
    (Namespace::Fn, "ceiling", &["xs:numeric?"], "xs:numeric?"),
    (
        Namespace::Fn,
        "codepoint-equal",
        &["xs:string?", "xs:string?"],
        "xs:boolean?",
    ),
    (
        Namespace::Fn,
        "codepoints-to-string",
        &["xs:integer*"],
        "xs:string",
    ),
    (Namespace::Fn, "collection", &[], "item()*"),
    (Namespace::Fn, "collection", &["xs:string?"], "item()*"),
    (
        Namespace::Fn,
        "compare",
        &["xs:string?", "xs:string?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "compare",
        &["xs:string?", "xs:string?", "xs:string"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "contains",
        &["xs:string?", "xs:string?"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "contains",
        &["xs:string?", "xs:string?", "xs:string"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "contains-token",
        &["xs:string*", "xs:string"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "contains-token",
        &["xs:string*", "xs:string", "xs:string"],
        "xs:boolean",
    ),
    (Namespace::Fn, "count", &["item()*"], "xs:integer"),
    (Namespace::Fn, "current-date", &[], "xs:date"),
    (Namespace::Fn, "current-dateTime", &[], "xs:dateTimeStamp"),
    (Namespace::Fn, "current-time", &[], "xs:time"),
    (Namespace::Fn, "data", &[], "xs:anyAtomicType*"),
    (Namespace::Fn, "data", &["item()*"], "xs:anyAtomicType*"),
    (
        Namespace::Fn,
        "dateTime",
        &["xs:date?", "xs:time?"],
        "xs:dateTime?",
    ),
    (Namespace::Fn, "day-from-date", &["xs:date?"], "xs:integer?"),
    (
        Namespace::Fn,
        "day-from-dateTime",
        &["xs:dateTime?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "days-from-duration",
        &["xs:duration?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "deep-equal",
        &["item()*", "item()*"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "deep-equal",
        &["item()*", "item()*", "xs:string"],
        "xs:boolean",
    ),
    (Namespace::Fn, "default-collation", &[], "xs:string"),
    (Namespace::Fn, "default-language", &[], "xs:language"),
    (
        Namespace::Fn,
        "distinct-values",
        &["xs:anyAtomicType*"],
        "xs:anyAtomicType*",
    ),
    (
        Namespace::Fn,
        "distinct-values",
        &["xs:anyAtomicType*", "xs:string"],
        "xs:anyAtomicType*",
    ),
    (Namespace::Fn, "doc", &["xs:string?"], "document-node()?"),
    (
        Namespace::Fn,
        "doc-available",
        &["xs:string?"],
        "xs:boolean",
    ),
    (Namespace::Fn, "document-uri", &[], "xs:anyURI?"),
    (Namespace::Fn, "document-uri", &["node()?"], "xs:anyURI?"),
    (
        Namespace::Fn,
        "element-with-id",
        &["xs:string*"],
        "element()*",
    ),
    (
        Namespace::Fn,
        "element-with-id",
        &["xs:string*", "node()"],
        "element()*",
    ),
    (Namespace::Fn, "empty", &["item()*"], "xs:boolean"),
    (
        Namespace::Fn,
        "encode-for-uri",
        &["xs:string?"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "ends-with",
        &["xs:string?", "xs:string?"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "ends-with",
        &["xs:string?", "xs:string?", "xs:string"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "environment-variable",
        &["xs:string"],
        "xs:string?",
    ),
    (Namespace::Fn, "error", &[], "none"),
    (Namespace::Fn, "error", &["xs:QName?"], "none"),
    (Namespace::Fn, "error", &["xs:QName?", "xs:string"], "none"),
    (
        Namespace::Fn,
        "error",
        &["xs:QName?", "xs:string", "item()*"],
        "none",
    ),
    (
        Namespace::Fn,
        "escape-html-uri",
        &["xs:string?"],
        "xs:string",
    ),
    (Namespace::Fn, "exactly-one", &["item()*"], "item()"),
    (Namespace::Fn, "exists", &["item()*"], "xs:boolean"),
    (Namespace::Fn, "false", &[], "xs:boolean"),
    (
        Namespace::Fn,
        "filter",
        &["item()*", "function(item()) as xs:boolean"],
        "item()*",
    ),
    (Namespace::Fn, "floor", &["xs:numeric?"], "xs:numeric?"),
    (
        Namespace::Fn,
        "fold-left",
        &["item()*", "item()*", "function(item()*, item()) as item()*"],
        "item()*",
    ),
    (
        Namespace::Fn,
        "fold-right",
        &["item()*", "item()*", "function(item(), item()*) as item()*"],
        "item()*",
    ),
    (
        Namespace::Fn,
        "for-each",
        &["item()*", "function(item()) as item()*"],
        "item()*",
    ),
    (
        Namespace::Fn,
        "for-each-pair",
        &["item()*", "item()*", "function(item(), item()) as item()*"],
        "item()*",
    ),
    (
        Namespace::Fn,
        "format-date",
        &["xs:date?", "xs:string"],
        "xs:string?",
    ),
    (
        Namespace::Fn,
        "format-date",
        &[
            "xs:date?",
            "xs:string",
            "xs:string?",
            "xs:string?",
            "xs:string?",
        ],
        "xs:string?",
    ),
    (
        Namespace::Fn,
        "format-dateTime",
        &["xs:dateTime?", "xs:string"],
        "xs:string?",
    ),
    (
        Namespace::Fn,
        "format-dateTime",
        &[
            "xs:dateTime?",
            "xs:string",
            "xs:string?",
            "xs:string?",
            "xs:string?",
        ],
        "xs:string?",
    ),
    (
        Namespace::Fn,
        "format-integer",
        &["xs:integer?", "xs:string"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "format-integer",
        &["xs:integer?", "xs:string", "xs:string?"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "format-number",
        &["xs:numeric?", "xs:string"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "format-number",
        &["xs:numeric?", "xs:string", "xs:string?"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "format-time",
        &["xs:time?", "xs:string"],
        "xs:string?",
    ),
    (
        Namespace::Fn,
        "format-time",
        &[
            "xs:time?",
            "xs:string",
            "xs:string?",
            "xs:string?",
            "xs:string?",
        ],
        "xs:string?",
    ),
    (
        Namespace::Fn,
        "function-arity",
        &["function(*)"],
        "xs:integer",
    ),
    (
        Namespace::Fn,
        "function-lookup",
        &["xs:QName", "xs:integer"],
        "function(*)?",
    ),
    (
        Namespace::Fn,
        "function-name",
        &["function(*)"],
        "xs:QName?",
    ),
    (Namespace::Fn, "generate-id", &[], "xs:string"),
    (Namespace::Fn, "generate-id", &["node()?"], "xs:string"),
    (Namespace::Fn, "has-children", &[], "xs:boolean"),
    (Namespace::Fn, "has-children", &["node()?"], "xs:boolean"),
    (Namespace::Fn, "head", &["item()*"], "item()?"),
    (
        Namespace::Fn,
        "hours-from-dateTime",
        &["xs:dateTime?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "hours-from-duration",
        &["xs:duration?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "hours-from-time",
        &["xs:time?"],
        "xs:integer?",
    ),
    (Namespace::Fn, "id", &["xs:string*"], "element()*"),
    (Namespace::Fn, "id", &["xs:string*", "node()"], "element()*"),
    (Namespace::Fn, "idref", &["xs:string*"], "node()*"),
    (Namespace::Fn, "idref", &["xs:string*", "node()"], "node()*"),
    (
        Namespace::Fn,
        "implicit-timezone",
        &[],
        "xs:dayTimeDuration",
    ),
    (
        Namespace::Fn,
        "in-scope-prefixes",
        &["element()"],
        "xs:string*",
    ),
    (
        Namespace::Fn,
        "index-of",
        &["xs:anyAtomicType*", "xs:anyAtomicType"],
        "xs:integer*",
    ),
    (
        Namespace::Fn,
        "index-of",
        &["xs:anyAtomicType*", "xs:anyAtomicType", "xs:string"],
        "xs:integer*",
    ),
    (Namespace::Fn, "innermost", &["node()*"], "node()*"),
    (
        Namespace::Fn,
        "insert-before",
        &["item()*", "xs:integer", "item()*"],
        "item()*",
    ),
    (Namespace::Fn, "iri-to-uri", &["xs:string?"], "xs:string"),
    (Namespace::Fn, "json-doc", &["xs:string?"], "item()?"),
    (
        Namespace::Fn,
        "json-doc",
        &["xs:string?", "map(*)"],
        "item()?",
    ),
    (
        Namespace::Fn,
        "json-to-xml",
        &["xs:string?"],
        "document-node()?",
    ),
    (
        Namespace::Fn,
        "json-to-xml",
        &["xs:string?", "map(*)"],
        "document-node()?",
    ),
    (Namespace::Fn, "lang", &["xs:string?"], "xs:boolean"),
    (
        Namespace::Fn,
        "lang",
        &["xs:string?", "node()"],
        "xs:boolean",
    ),
    (Namespace::Fn, "last", &[], "xs:integer"),
    (
        Namespace::Fn,
        "load-xquery-module",
        &["xs:string"],
        "map(*)",
    ),
    (
        Namespace::Fn,
        "load-xquery-module",
        &["xs:string", "map(*)"],
        "map(*)",
    ),
    (Namespace::Fn, "local-name", &[], "xs:string"),
    (Namespace::Fn, "local-name", &["node()?"], "xs:string"),
    (
        Namespace::Fn,
        "local-name-from-QName",
        &["xs:QName?"],
        "xs:NCName?",
    ),
    (Namespace::Fn, "lower-case", &["xs:string?"], "xs:string"),
    (
        Namespace::Fn,
        "matches",
        &["xs:string?", "xs:string"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "matches",
        &["xs:string?", "xs:string", "xs:string"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "max",
        &["xs:anyAtomicType*"],
        "xs:anyAtomicType?",
    ),
    (
        Namespace::Fn,
        "max",
        &["xs:anyAtomicType*", "xs:string"],
        "xs:anyAtomicType?",
    ),
    (
        Namespace::Fn,
        "min",
        &["xs:anyAtomicType*"],
        "xs:anyAtomicType?",
    ),
    (
        Namespace::Fn,
        "min",
        &["xs:anyAtomicType*", "xs:string"],
        "xs:anyAtomicType?",
    ),
    (
        Namespace::Fn,
        "minutes-from-dateTime",
        &["xs:dateTime?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "minutes-from-duration",
        &["xs:duration?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "minutes-from-time",
        &["xs:time?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "month-from-date",
        &["xs:date?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "month-from-dateTime",
        &["xs:dateTime?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "months-from-duration",
        &["xs:duration?"],
        "xs:integer?",
    ),
    (Namespace::Fn, "name", &[], "xs:string"),
    (Namespace::Fn, "name", &["node()?"], "xs:string"),
    (Namespace::Fn, "namespace-uri", &[], "xs:anyURI"),
    (Namespace::Fn, "namespace-uri", &["node()?"], "xs:anyURI"),
    (
        Namespace::Fn,
        "namespace-uri-for-prefix",
        &["xs:string?", "element()"],
        "xs:anyURI?",
    ),
    (
        Namespace::Fn,
        "namespace-uri-from-QName",
        &["xs:QName?"],
        "xs:anyURI?",
    ),
    (Namespace::Fn, "nilled", &[], "xs:boolean?"),
    (Namespace::Fn, "nilled", &["node()?"], "xs:boolean?"),
    (Namespace::Fn, "node-name", &[], "xs:QName?"),
    (Namespace::Fn, "node-name", &["node()?"], "xs:QName?"),
    (Namespace::Fn, "normalize-space", &[], "xs:string"),
    (
        Namespace::Fn,
        "normalize-space",
        &["xs:string?"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "normalize-unicode",
        &["xs:string?"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "normalize-unicode",
        &["xs:string?", "xs:string"],
        "xs:string",
    ),
    (Namespace::Fn, "not", &["item()*"], "xs:boolean"),
    (Namespace::Fn, "number", &[], "xs:double"),
    (Namespace::Fn, "number", &["xs:anyAtomicType?"], "xs:double"),
    (Namespace::Fn, "one-or-more", &["item()*"], "item()+"),
    (Namespace::Fn, "outermost", &["node()*"], "node()*"),
    (Namespace::Fn, "parse-json", &["xs:string?"], "item()?"),
    (
        Namespace::Fn,
        "parse-json",
        &["xs:string?", "map(*)"],
        "item()?",
    ),
    (
        Namespace::Fn,
        "parse-xml",
        &["xs:string?"],
        "document-node(element(*))?",
    ),
    (
        Namespace::Fn,
        "parse-xml-fragment",
        &["xs:string?"],
        "document-node()?",
    ),
    (Namespace::Fn, "path", &[], "xs:string?"),
    (Namespace::Fn, "path", &["node()?"], "xs:string?"),
    (Namespace::Fn, "position", &[], "xs:integer"),
    (
        Namespace::Fn,
        "prefix-from-QName",
        &["xs:QName?"],
        "xs:NCName?",
    ),
    (
        Namespace::Fn,
        "random-number-generator",
        &[],
        "map(xs:string, item())",
    ),
    (
        Namespace::Fn,
        "random-number-generator",
        &["xs:anyAtomicType?"],
        "map(xs:string, item())",
    ),
    (
        Namespace::Fn,
        "remove",
        &["item()*", "xs:integer"],
        "item()*",
    ),
    (
        Namespace::Fn,
        "replace",
        &["xs:string?", "xs:string", "xs:string"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "replace",
        &["xs:string?", "xs:string", "xs:string", "xs:string"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "resolve-QName",
        &["xs:string?", "element()"],
        "xs:QName?",
    ),
    (Namespace::Fn, "resolve-uri", &["xs:string?"], "xs:anyURI?"),
    (
        Namespace::Fn,
        "resolve-uri",
        &["xs:string?", "xs:string"],
        "xs:anyURI?",
    ),
    (Namespace::Fn, "reverse", &["item()*"], "item()*"),
    (Namespace::Fn, "root", &[], "node()"),
    (Namespace::Fn, "root", &["node()?"], "node()?"),
    (Namespace::Fn, "round", &["xs:numeric?"], "xs:numeric?"),
    (
        Namespace::Fn,
        "round",
        &["xs:numeric?", "xs:integer"],
        "xs:numeric?",
    ),
    (
        Namespace::Fn,
        "round-half-to-even",
        &["xs:numeric?"],
        "xs:numeric?",
    ),
    (
        Namespace::Fn,
        "round-half-to-even",
        &["xs:numeric?", "xs:integer"],
        "xs:numeric?",
    ),
    (
        Namespace::Fn,
        "seconds-from-dateTime",
        &["xs:dateTime?"],
        "xs:decimal?",
    ),
    (
        Namespace::Fn,
        "seconds-from-duration",
        &["xs:duration?"],
        "xs:decimal?",
    ),
    (
        Namespace::Fn,
        "seconds-from-time",
        &["xs:time?"],
        "xs:decimal?",
    ),
    (Namespace::Fn, "serialize", &["item()*"], "xs:string"),
    (
        Namespace::Fn,
        "serialize",
        &["item()*", "item()?"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "starts-with",
        &["xs:string?", "xs:string?"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "starts-with",
        &["xs:string?", "xs:string?", "xs:string"],
        "xs:boolean",
    ),
    (Namespace::Fn, "static-base-uri", &[], "xs:anyURI?"),
    (Namespace::Fn, "string", &[], "xs:string"),
    (Namespace::Fn, "string", &["item()?"], "xs:string"),
    (
        Namespace::Fn,
        "string-join",
        &["xs:anyAtomicType*"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "string-join",
        &["xs:anyAtomicType*", "xs:string"],
        "xs:string",
    ),
    (Namespace::Fn, "string-length", &[], "xs:integer"),
    (
        Namespace::Fn,
        "string-length",
        &["xs:string?"],
        "xs:integer",
    ),
    (
        Namespace::Fn,
        "string-to-codepoints",
        &["xs:string?"],
        "xs:integer*",
    ),
    (
        Namespace::Fn,
        "subsequence",
        &["item()*", "xs:double"],
        "item()*",
    ),
    (
        Namespace::Fn,
        "subsequence",
        &["item()*", "xs:double", "xs:double"],
        "item()*",
    ),
    (
        Namespace::Fn,
        "substring",
        &["xs:string?", "xs:double"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "substring",
        &["xs:string?", "xs:double", "xs:double"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "substring-after",
        &["xs:string?", "xs:string?"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "substring-after",
        &["xs:string?", "xs:string?", "xs:string"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "substring-before",
        &["xs:string?", "xs:string?"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "substring-before",
        &["xs:string?", "xs:string?", "xs:string"],
        "xs:string",
    ),
    (
        Namespace::Fn,
        "sum",
        &["xs:anyAtomicType*"],
        "xs:anyAtomicType",
    ),
    (
        Namespace::Fn,
        "sum",
        &["xs:anyAtomicType*", "xs:anyAtomicType?"],
        "xs:anyAtomicType?",
    ),
    (Namespace::Fn, "tail", &["item()*"], "item()*"),
    (
        Namespace::Fn,
        "timezone-from-date",
        &["xs:date?"],
        "xs:dayTimeDuration?",
    ),
    (
        Namespace::Fn,
        "timezone-from-dateTime",
        &["xs:dateTime?"],
        "xs:dayTimeDuration?",
    ),
    (
        Namespace::Fn,
        "timezone-from-time",
        &["xs:time?"],
        "xs:dayTimeDuration?",
    ),
    (Namespace::Fn, "tokenize", &["xs:string?"], "xs:string*"),
    (
        Namespace::Fn,
        "tokenize",
        &["xs:string?", "xs:string"],
        "xs:string*",
    ),
    (
        Namespace::Fn,
        "tokenize",
        &["xs:string?", "xs:string", "xs:string"],
        "xs:string*",
    ),
    (Namespace::Fn, "trace", &["item()*"], "item()*"),
    (Namespace::Fn, "trace", &["item()*", "xs:string"], "item()*"),
    (Namespace::Fn, "transform", &["map(*)"], "map(*)"),
    (
        Namespace::Fn,
        "translate",
        &["xs:string?", "xs:string", "xs:string"],
        "xs:string",
    ),
    (Namespace::Fn, "true", &[], "xs:boolean"),
    (Namespace::Fn, "unordered", &["item()*"], "item()*"),
    (
        Namespace::Fn,
        "unparsed-text",
        &["xs:string?"],
        "xs:string?",
    ),
    (
        Namespace::Fn,
        "unparsed-text",
        &["xs:string?", "xs:string"],
        "xs:string?",
    ),
    (
        Namespace::Fn,
        "unparsed-text-available",
        &["xs:string?"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "unparsed-text-available",
        &["xs:string?", "xs:string"],
        "xs:boolean",
    ),
    (
        Namespace::Fn,
        "unparsed-text-lines",
        &["xs:string?"],
        "xs:string*",
    ),
    (
        Namespace::Fn,
        "unparsed-text-lines",
        &["xs:string?", "xs:string"],
        "xs:string*",
    ),
    (Namespace::Fn, "upper-case", &["xs:string?"], "xs:string"),
    (Namespace::Fn, "uri-collection", &[], "xs:anyURI*"),
    (
        Namespace::Fn,
        "uri-collection",
        &["xs:string?"],
        "xs:anyURI*",
    ),
    (
        Namespace::Fn,
        "year-from-date",
        &["xs:date?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "year-from-dateTime",
        &["xs:dateTime?"],
        "xs:integer?",
    ),
    (
        Namespace::Fn,
        "years-from-duration",
        &["xs:duration?"],
        "xs:integer?",
    ),
    (Namespace::Fn, "zero-or-one", &["item()*"], "item()?"),
    (Namespace::Math, "acos", &["xs:double?"], "xs:double?"),
    (Namespace::Math, "asin", &["xs:double?"], "xs:double?"),
    (Namespace::Math, "atan", &["xs:double?"], "xs:double?"),
    (
        Namespace::Math,
        "atan2",
        &["xs:double", "xs:double"],
        "xs:double",
    ),
    (Namespace::Math, "cos", &["xs:double?"], "xs:double?"),
    (Namespace::Math, "exp", &["xs:double?"], "xs:double?"),
    (Namespace::Math, "exp10", &["xs:double?"], "xs:double?"),
    (Namespace::Math, "log", &["xs:double?"], "xs:double?"),
    (Namespace::Math, "log10", &["xs:double?"], "xs:double?"),
    (Namespace::Math, "pi", &[], "xs:double"),
    (
        Namespace::Math,
        "pow",
        &["xs:double?", "xs:numeric"],
        "xs:double?",
    ),
    (Namespace::Math, "sin", &["xs:double?"], "xs:double?"),
    (Namespace::Math, "sqrt", &["xs:double?"], "xs:double?"),
    (Namespace::Math, "tan", &["xs:double?"], "xs:double?"),
    (Namespace::Map, "keys", &["map(*)"], "xs:anyAtomicType*"),
    (
        Namespace::Array,
        "append",
        &["array(*)", "item()*"],
        "array(*)",
    ),
    (
        Namespace::Array,
        "filter",
        &["array(*)", "function(item()*) as xs:boolean"],
        "array(*)",
    ),
    (
        Namespace::Array,
        "fold-left",
        &[
            "array(*)",
            "item()*",
            "function(item()*, item()*) as item()*",
        ],
        "item()*",
    ),
    (
        Namespace::Array,
        "fold-right",
        &[
            "array(*)",
            "item()*",
            "function(item()*, item()*) as item()*",
        ],
        "item()*",
    ),
    (
        Namespace::Array,
        "for-each",
        &["array(*)", "function(item()*) as item()*"],
        "array(*)",
    ),
    (
        Namespace::Array,
        "for-each-pair",
        &[
            "array(*)",
            "array(*)",
            "function(item()*, item()*) as item()*",
        ],
        "array(*)",
    ),
    (
        Namespace::Array,
        "get",
        &["array(*)", "xs:integer"],
        "item()*",
    ),
    (Namespace::Array, "head", &["array(*)"], "item()*"),
    (
        Namespace::Array,
        "insert-before",
        &["array(*)", "xs:integer", "item()*"],
        "array(*)",
    ),
    (Namespace::Array, "join", &["array(*)*"], "array(*)"),
    (
        Namespace::Array,
        "remove",
        &["array(*)", "xs:integer*"],
        "array(*)",
    ),
    (Namespace::Array, "reverse", &["array(*)"], "array(*)"),
    (Namespace::Array, "size", &["array(*)"], "xs:integer"),
    (
        Namespace::Array,
        "subarray",
        &["array(*)", "xs:integer"],
        "array(*)",
    ),
    (
        Namespace::Array,
        "subarray",
        &["array(*)", "xs:integer", "xs:integer"],
        "array(*)",
    ),
    (Namespace::Array, "tail", &["array(*)"], "array(*)"),
    (Namespace::Xpath, "evaluate", &["xs:string"], "item()*"),
    (
        Namespace::Xpath,
        "evaluate",
        &["xs:string", "map(*)"],
        "item()*",
    ),
    (
        Namespace::Urdr,
        "analyze-string",
        &["xs:string?", "xs:string"],
        "element(fn:analyze-string-result)",
    ),
    (
        Namespace::Urdr,
        "analyze-string",
        &["xs:string?", "xs:string", "xs:string"],
        "element(fn:analyze-string-result)",
    ),
    (
        Namespace::Urdr,
        "unparsed-entity-public-id",
        &["xs:string", "node()"],
        "xs:string",
    ),
    (
        Namespace::Urdr,
        "unparsed-entity-uri",
        &["xs:string", "node()"],
        "xs:anyURI",
    ),
    (
        Namespace::Urdr,
        "validate",
        &["node()", "xs:string"],
        "node()",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lookup;
    use urdr_xq_syntax::Version;

    #[test]
    fn table_is_sorted_and_names_exist() {
        for w in TYPES.windows(2) {
            assert!((w[0].0, w[0].1, w[0].2.len()) < (w[1].0, w[1].1, w[1].2.len()));
        }
        for (ns, local, args, _) in TYPES {
            let f = lookup(ns.uri(), local, Version::V4_0).expect(local);
            assert!(f.accepts(args.len()), "{local}#{}", args.len());
        }
    }

    #[test]
    fn looks_up_by_arity() {
        let fn_ns = Namespace::Fn.uri();
        let name = lookup(fn_ns, "name", Version::V3_1).expect("built in");
        assert_eq!(types(name, 1), Some((&["node()?"][..], "xs:string")));
        let concat = lookup(fn_ns, "concat", Version::V3_1).expect("built in");
        assert_eq!(types(concat, 3).expect("typed").0.len(), 3);
    }
}
