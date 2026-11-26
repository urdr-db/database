//! Implementations of the built-in functions (P1-05).
//!
//! The evaluator evaluates the arguments of a call and passes them here
//! as sequences, with a [`Context`] for the parts of the dynamic context a
//! function may read. Each function applies the function conversion rules
//! to its own arguments (atomization, `xs:untypedAtomic` casts, numeric
//! promotion) through the helpers in this module.
//!
//! `fn:position` and `fn:last` read the focus and are evaluated by the
//! evaluator itself. A function that is not implemented yet raises
//! `urdr:NIMP0001`.

mod analyze;
mod arrays;
mod datetime;
mod deep_equal;
mod format_datetime;
mod format_number;
mod grouping;

pub use format_number::{DecimalFormat, format_number};
mod ietf_date;
mod json;
mod json_xml;

pub use json::{Fallback, parse_json};
pub use json_xml::{FN_NAMESPACE, json_to_xml, xml_to_json};
mod maps;
mod nodes;
mod number_words;
mod numeric;
mod parse;
mod picture;
mod sequences;
mod serialize;

pub use serialize::apply_options as apply_serialization_options;
mod strings;
mod time_zones;
mod tree;
mod urdr;
mod uri;
mod xsl_number;

pub use uri::{resolve_uri, valid_reference};

use std::sync::Arc;

use urdr_xdm::{AtomicType, AtomicValue, Item, Payload, Sequence, XdmError, XdmResult};
use urdr_xsd_types::{NoPrefixes, cast};

use urdr_collation::Collation;

use crate::signatures::{BuiltinFunction, Namespace};

pub use datetime::datetime_from_unix_nanos;
pub use deep_equal::{deep_equal, deep_equal_with};
pub use sequences::subsequence_bounds;

/// The parts of the dynamic context that built-in functions read.
pub trait Context {
    /// The implicit timezone, in minutes east of UTC.
    fn implicit_timezone(&self) -> i16;

    /// The current date and time, with the implicit timezone. It must
    /// stay the same for the whole query (`fn:current-dateTime`).
    ///
    /// # Errors
    /// When the time is not available, such as on a platform with no
    /// clock where the host gave none.
    fn current_datetime(&self) -> XdmResult<urdr_xdm::DateTime>;

    /// The default collation, which functions use when no collation
    /// argument is given. The codepoint collation unless the query
    /// declares another (`declare default collation`).
    fn default_collation(&self) -> Collation {
        Collation::codepoint()
    }

    /// The static base URI, if the query has one (`fn:static-base-uri`).
    fn static_base_uri(&self) -> Option<Arc<str>> {
        None
    }

    /// The collation an absolute `uri` names. By default the collations
    /// Urdr knows; a host may define more under its own URIs.
    ///
    /// # Errors
    /// For a URI that names no collation.
    fn collation(&self, uri: &str) -> Result<Collation, urdr_collation::CollationError> {
        Collation::from_uri(uri)
    }

    /// The default language (`fn:default-language`).
    fn default_language(&self) -> &str {
        "en"
    }

    /// Whether the query runs with XML 1.1 characters: C0 control
    /// characters other than NUL are then valid in strings
    /// (`fn:codepoints-to-string`), and `fn:parse-xml` reads XML 1.1
    /// documents. Off by default (XML 1.0).
    fn xml11(&self) -> bool {
        false
    }

    /// The value of the environment variable `name`, if the host makes
    /// it visible to queries (`fn:environment-variable`). By default no
    /// variable is visible, so a query cannot read the host's settings.
    fn environment_variable(&self, name: &str) -> Option<String> {
        let _ = name;
        None
    }

    /// The names of the environment variables queries may read
    /// (`fn:available-environment-variables`).
    fn environment_variable_names(&self) -> Vec<String> {
        Vec::new()
    }

    /// Receives the output of `fn:trace`. By default it is dropped.
    fn trace(&self, label: &str, value: &Sequence) {
        let _ = (label, value);
    }

    /// The bytes of the resource at the absolute `uri`, if the host makes
    /// it available as it does to `fn:unparsed-text`. `fn:parse-xml`
    /// reads the external entities and DTD subset of the text it parses
    /// this way, so a string reaches no more than a query already can. By
    /// default there are no resources.
    fn resource_bytes(&self, uri: &str) -> Option<Vec<u8>> {
        let _ = uri;
        None
    }
}

/// The Unicode codepoint collation.
pub const CODEPOINT_COLLATION: &str = "http://www.w3.org/2005/xpath-functions/collation/codepoint";

/// Whether a function item for `f` with `arity` arguments keeps the
/// context it was made in: the focus, for a function that takes the
/// context item or reads the position, and the static context, for
/// `function-lookup#2`, `static-base-uri#0` and `resolve-uri#1`
/// (XPath 3.1, section 3.1.5.1: such a function item captures the
/// context of the reference).
#[must_use]
pub fn keeps_context(f: &BuiltinFunction, arity: usize) -> bool {
    takes_context_item(f, arity)
        || (f.namespace == Namespace::Fn
            && matches!(
                (f.local, arity),
                ("position" | "last" | "static-base-uri", 0)
                    | ("resolve-uri", 1)
                    | ("function-lookup", 2)
            ))
}

/// Whether the call `f` with `arity` arguments takes the context item as
/// an implicit last argument: `fn:string()` means `fn:string(.)`.
#[must_use]
pub fn takes_context_item(f: &BuiltinFunction, arity: usize) -> bool {
    if f.namespace != Namespace::Fn {
        return false;
    }
    match arity {
        0 => matches!(
            f.local,
            "string"
                | "string-length"
                | "normalize-space"
                | "data"
                | "name"
                | "local-name"
                | "namespace-uri"
                | "node-name"
                | "number"
                | "root"
                | "base-uri"
                | "document-uri"
                | "nilled"
                | "has-children"
                | "path"
                | "generate-id"
        ),
        1 => matches!(f.local, "id" | "idref" | "element-with-id" | "lang"),
        _ => false,
    }
}

/// Calls the built-in function `f` with evaluated arguments.
///
/// # Errors
/// The function's own errors, type errors (`XPTY0004`) for arguments
/// that do not convert to the declared types, and `NIMP0001` for a
/// function that is not implemented yet.
pub fn call(f: &BuiltinFunction, args: &[Sequence], cx: &dyn Context) -> XdmResult<Sequence> {
    let result = match f.namespace {
        Namespace::Fn => fn_namespace(f.local, args, cx),
        Namespace::Math => numeric::math(f.local, args),
        Namespace::Map => maps::call(f.local, args),
        Namespace::Array => arrays::call(f.local, args),
        Namespace::Urdr => urdr::call(f.local, args, cx),
        // The evaluator runs them: they need the query's state.
        Namespace::Ft | Namespace::Validate | Namespace::Xpath | Namespace::File => None,
    };
    result.unwrap_or_else(|| Err(not_implemented(f, args.len())))
}

fn not_implemented(f: &BuiltinFunction, arity: usize) -> XdmError {
    let prefix = match f.namespace {
        Namespace::Fn => "fn",
        Namespace::Math => "math",
        Namespace::Map => "map",
        Namespace::Array => "array",
        Namespace::Ft => "ft",
        Namespace::Validate => "validate",
        Namespace::Xpath => "xpath",
        Namespace::Urdr => "urdr",
        Namespace::File => "file",
    };
    XdmError::new(
        "NIMP0001",
        format!(
            "the function {prefix}:{}#{arity} is not implemented yet",
            f.local
        ),
    )
}

fn fn_namespace(local: &str, args: &[Sequence], cx: &dyn Context) -> Option<XdmResult<Sequence>> {
    if let Some(result) = datetime::call(local, args, cx) {
        return Some(result);
    }
    let tz = cx.implicit_timezone();
    Some(match local {
        "true" => Ok(boolean(true)),
        "false" => Ok(boolean(false)),
        "not" => ebv(&args[0]).map(|b| boolean(!b)),
        "boolean" => ebv(&args[0]).map(boolean),
        "deep-equal" => collation(args.get(2), cx)
            .and_then(|c| deep_equal_with(&args[0], &args[1], tz, &c))
            .map(boolean),
        "default-collation" if args.is_empty() => Ok(Sequence::one(AtomicValue::string(
            cx.default_collation().uri(),
        ))),
        "default-language" if args.is_empty() => cast(
            &AtomicValue::string(cx.default_language()),
            AtomicType::Language,
            &NoPrefixes,
        )
        .map(Sequence::one),
        "static-base-uri" if args.is_empty() => Ok(opt(cx
            .static_base_uri()
            .map(|u| AtomicValue::any_uri(u.to_string())))),
        "available-environment-variables" if args.is_empty() => Ok(cx
            .environment_variable_names()
            .into_iter()
            .map(|n| Item::Atomic(AtomicValue::string(n)))
            .collect::<Vec<_>>()
            .into()),
        "environment-variable" => required_string(&args[0])
            .map(|n| opt(cx.environment_variable(&n).map(AtomicValue::string))),
        "trace" => trace(args, cx),
        "analyze-string" => analyze::analyze_string(args),
        _ if args.is_empty() => return None,
        _ => {
            return sequences::call(local, args, cx)
                .or_else(|| strings::call(local, args, cx))
                .or_else(|| numeric::call(local, args))
                .or_else(|| tree::call(local, args))
                .or_else(|| parse::call(local, args, cx))
                .or_else(|| nodes::call(local, args))
                .or_else(|| format_datetime::call(local, args))
                .or_else(|| format_number::call(local, args))
                .or_else(|| ietf_date::call(local, args))
                .or_else(|| json::call(local, args))
                .or_else(|| json_xml::call(local, args, cx))
                .or_else(|| uri::call(local, args))
                .or_else(|| serialize::call(local, args));
        }
    })
}

/// `fn:trace($value, $label?)`: hands the value to the host and
/// returns it unchanged.
fn trace(args: &[Sequence], cx: &dyn Context) -> XdmResult<Sequence> {
    let label = match args.get(1) {
        Some(l) => required_string(l)?.to_string(),
        None => String::new(),
    };
    cx.trace(&label, &args[0]);
    Ok(args[0].clone())
}

// ---- results ----

pub(crate) fn boolean(b: bool) -> Sequence {
    Sequence::one(AtomicValue::boolean(b))
}

pub(crate) fn string(s: impl Into<Arc<str>>) -> Sequence {
    Sequence::one(AtomicValue::string(s))
}

pub(crate) fn integer(n: i64) -> Sequence {
    Sequence::one(AtomicValue::integer(n))
}

pub(crate) fn opt(v: Option<AtomicValue>) -> Sequence {
    v.map_or_else(Sequence::empty, Sequence::one)
}

// ---- argument conversion ----

pub(crate) fn type_error(message: impl Into<String>) -> XdmError {
    XdmError::new("XPTY0004", message)
}

/// Atomizes one item. A node gives its typed value: `xs:untypedAtomic`
/// in an untyped tree, the values of its type in a validated one.
pub(crate) fn atomize_item(item: &Item, out: &mut Vec<AtomicValue>) -> XdmResult<()> {
    match item {
        Item::Atomic(a) => out.push(a.clone()),
        Item::Node(n) => match n.typed_value() {
            Some(values) => out.extend(values),
            None => {
                return Err(XdmError::new(
                    "FOTY0012",
                    "an element whose type allows only child elements has no typed value",
                ));
            }
        },
        Item::Array(a) => {
            for member in a.members() {
                for i in member.iter() {
                    atomize_item(i, out)?;
                }
            }
        }
        Item::Map(_) | Item::Function(_) => {
            return Err(XdmError::new(
                "FOTY0013",
                "a function item or map cannot be atomized",
            ));
        }
    }
    Ok(())
}

/// Atomizes a sequence.
pub(crate) fn atomize(seq: &Sequence) -> XdmResult<Vec<AtomicValue>> {
    let mut out = Vec::with_capacity(seq.len());
    for i in seq.iter() {
        atomize_item(i, &mut out)?;
    }
    Ok(out)
}

/// An `xs:anyAtomicType?` argument.
pub(crate) fn opt_atomic(seq: &Sequence) -> XdmResult<Option<AtomicValue>> {
    // The usual argument, one atomic value, needs no list.
    if let [Item::Atomic(a)] = seq.as_slice() {
        return Ok(Some(a.clone()));
    }
    let mut v = atomize(seq)?;
    if v.len() > 1 {
        return Err(type_error("an argument holds more than one item"));
    }
    Ok(v.pop())
}

pub(crate) fn is_stringish(a: &AtomicValue) -> bool {
    matches!(
        a.type_annotation().primitive(),
        AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyUri
    )
}

/// An `xs:string?` argument.
pub(crate) fn opt_string(seq: &Sequence) -> XdmResult<Option<Arc<str>>> {
    match opt_atomic(seq)? {
        None => Ok(None),
        Some(a) if is_stringish(&a) => match a.payload() {
            Payload::String(s) => Ok(Some(Arc::clone(s))),
            _ => Ok(Some(Arc::from(""))),
        },
        Some(a) => Err(type_error(format!(
            "expected a string, got {}",
            a.type_annotation()
        ))),
    }
}

/// An `xs:string?` argument with the empty sequence read as `""`.
pub(crate) fn string_or_empty(seq: &Sequence) -> XdmResult<Arc<str>> {
    Ok(opt_string(seq)?.unwrap_or_else(|| Arc::from("")))
}

/// An `xs:string` argument.
pub(crate) fn required_string(seq: &Sequence) -> XdmResult<Arc<str>> {
    opt_string(seq)?.ok_or_else(|| type_error("an argument is an empty sequence"))
}

/// An `xs:anyAtomicType` argument (exactly one).
pub(crate) fn required_atomic(seq: &Sequence) -> XdmResult<AtomicValue> {
    opt_atomic(seq)?.ok_or_else(|| type_error("an argument is an empty sequence"))
}

/// A numeric value after the function conversion rules: untyped values
/// become `xs:double`; anything else that is not a number is a type error.
pub(crate) fn numeric_value(a: AtomicValue) -> XdmResult<AtomicValue> {
    if a.type_annotation() == AtomicType::UntypedAtomic {
        cast(&a, AtomicType::Double, &NoPrefixes)
    } else if a.is_numeric() {
        Ok(a)
    } else {
        Err(type_error(format!(
            "expected a number, got {}",
            a.type_annotation()
        )))
    }
}

/// An `xs:numeric?` argument.
pub(crate) fn opt_numeric(seq: &Sequence) -> XdmResult<Option<AtomicValue>> {
    opt_atomic(seq)?.map(numeric_value).transpose()
}

/// A number as a double.
pub(crate) fn to_double(a: &AtomicValue) -> f64 {
    match a.payload() {
        Payload::Double(d) => *d,
        Payload::Float(f) => f64::from(*f),
        Payload::Integer(_) | Payload::Decimal(_) => {
            urdr_xsd_types::to_string(a).parse().unwrap_or(f64::NAN)
        }
        _ => f64::NAN,
    }
}

/// An `xs:double` argument (numbers are promoted).
pub(crate) fn required_double(seq: &Sequence) -> XdmResult<f64> {
    let a = required_atomic(seq)?;
    Ok(to_double(&numeric_value(a)?))
}

/// An `xs:integer` argument.
pub(crate) fn required_integer(seq: &Sequence) -> XdmResult<i64> {
    let a = required_atomic(seq)?;
    let a = if a.type_annotation() == AtomicType::UntypedAtomic {
        cast(&a, AtomicType::Integer, &NoPrefixes)?
    } else {
        a
    };
    match a.payload() {
        Payload::Integer(i) => i
            .to_i64()
            .ok_or_else(|| XdmError::new("FOAR0002", "the integer is too large")),
        _ => Err(type_error(format!(
            "expected an integer, got {}",
            a.type_annotation()
        ))),
    }
}

/// The collation a function uses: its collation argument if given, else
/// the default collation. `FOCH0002` for a URI that names no collation
/// Urdr knows (codepoint, HTML ASCII case-insensitive, UCA and Urdr's
/// fold collation) or the host defines ([`Context::collation`]).
pub(crate) fn collation(arg: Option<&Sequence>, cx: &dyn Context) -> XdmResult<Collation> {
    let Some(arg) = arg else {
        return Ok(cx.default_collation());
    };
    let uri = required_string(arg)?;
    match cx.collation(&uri) {
        Ok(c) => Ok(c),
        // A relative URI names a collation relative to the static base URI.
        Err(e) => cx
            .static_base_uri()
            .and_then(|base| resolve_uri(&uri, &base).ok())
            .filter(|resolved| *resolved != *uri)
            .and_then(|resolved| cx.collation(&resolved).ok())
            .ok_or_else(|| XdmError::new(e.code(), e.to_string())),
    }
}

/// Compares two atomic values as `eq`, `lt` and the other value
/// comparisons do, with strings (and untyped and URI values) compared
/// under `collation` (XPath 3.1, section 3.7.1).
///
/// # Errors
/// `XPTY0004` for values that cannot be compared.
pub fn compare_with(
    a: &AtomicValue,
    b: &AtomicValue,
    op: urdr_xsd_types::Comparison,
    implicit_timezone: i16,
    collation: &Collation,
) -> XdmResult<bool> {
    use std::cmp::Ordering;
    use urdr_xsd_types::Comparison as C;
    if collation.is_codepoint() || !(is_stringish(a) && is_stringish(b)) {
        return urdr_xsd_types::compare(a, b, op, implicit_timezone);
    }
    let o = collation.compare(
        a.as_str().unwrap_or_default(),
        b.as_str().unwrap_or_default(),
    );
    Ok(match op {
        C::Eq => o == Ordering::Equal,
        C::Ne => o != Ordering::Equal,
        C::Lt => o == Ordering::Less,
        C::Le => o != Ordering::Greater,
        C::Gt => o == Ordering::Greater,
        C::Ge => o != Ordering::Less,
    })
}

/// The string value of an item (`fn:string`).
pub(crate) fn string_value(item: &Item) -> XdmResult<String> {
    match item {
        Item::Atomic(a) => Ok(urdr_xsd_types::to_string(a)),
        Item::Node(n) => Ok(n.string_value()),
        _ => Err(XdmError::new(
            "FOTY0014",
            "a function item has no string value",
        )),
    }
}

/// The string form of an atomic value.
pub(crate) fn atomic_string(a: &AtomicValue) -> String {
    match a.payload() {
        Payload::String(s) => s.to_string(),
        _ => urdr_xsd_types::to_string(a),
    }
}

/// The effective boolean value of a sequence (XPath 3.1, section 2.4.3).
///
/// # Errors
/// `FORG0006` where the effective boolean value is not defined.
pub fn ebv(seq: &Sequence) -> XdmResult<bool> {
    let undefined = || {
        XdmError::new(
            "FORG0006",
            "the effective boolean value is not defined for this sequence",
        )
    };
    let Some(first) = seq.get(0) else {
        return Ok(false);
    };
    let a = match first {
        Item::Node(_) => return Ok(true),
        Item::Atomic(a) => a,
        _ => return Err(undefined()),
    };
    if seq.len() > 1 {
        return Err(undefined());
    }
    match a.payload() {
        Payload::Boolean(b) => Ok(*b),
        Payload::String(s) if is_stringish(a) => Ok(!s.is_empty()),
        Payload::Integer(_) | Payload::Decimal(_) | Payload::Float(_) | Payload::Double(_) => {
            let d = to_double(a);
            Ok(d != 0.0 && !d.is_nan())
        }
        _ => Err(undefined()),
    }
}
