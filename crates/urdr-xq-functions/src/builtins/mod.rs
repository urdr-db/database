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
        Namespace::Fn => fn_namespace(f, args, cx),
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

/// The parts of the `fn` namespace, in the order they are asked: each
/// answers the functions it has and gives `None` for every other name.
/// The parts after the first two read their first argument, so they are
/// not asked about a call without arguments.
const FN_PARTS: u8 = 15;

/// Asks one part of the `fn` namespace ([`FN_PARTS`]).
fn fn_part(
    part: u8,
    local: &str,
    args: &[Sequence],
    cx: &dyn Context,
) -> Option<XdmResult<Sequence>> {
    match part {
        0 => datetime::call(local, args, cx),
        1 => fn_core(local, args, cx),
        _ if args.is_empty() => None,
        2 => sequences::call(local, args, cx),
        3 => strings::call(local, args, cx),
        4 => numeric::call(local, args),
        5 => tree::call(local, args),
        6 => parse::call(local, args, cx),
        7 => nodes::call(local, args),
        8 => format_datetime::call(local, args),
        9 => format_number::call(local, args),
        10 => ietf_date::call(local, args),
        11 => json::call(local, args),
        12 => json_xml::call(local, args, cx),
        13 => uri::call(local, args),
        14 => serialize::call(local, args),
        _ => None,
    }
}

/// A function of the `fn` namespace: the first part that has it answers.
///
/// Asking the parts one after the other compares the name with every
/// name before the right one, some hundreds of instructions for a
/// function in a late part. So the part that answered a function called
/// with a number of arguments is remembered, by the function's position
/// ([`BuiltinFunction::index`]) and that number, and asked first the next
/// time.
///
/// That gives the answer of asking in order as long as no two parts
/// answer the same function with the same number of arguments, and as
/// long as a part decides by the name and that number alone, never by
/// what the arguments are. The test
/// `one_part_answers_a_function_whatever_its_arguments_are` checks both
/// for every function of the namespace. A remembered part that passes
/// after all only costs the time of asking it: the parts are then asked
/// in order as before.
fn fn_namespace(
    f: &BuiltinFunction,
    args: &[Sequence],
    cx: &dyn Context,
) -> Option<XdmResult<Sequence>> {
    /// Calls with more arguments than this are not remembered.
    const KEPT: usize = 8;
    static PARTS: std::sync::OnceLock<Box<[std::sync::atomic::AtomicU8]>> =
        std::sync::OnceLock::new();
    use std::sync::atomic::Ordering::Relaxed;

    let local = f.local;
    let remembered = match f.index() {
        Some(i) if args.len() < KEPT => PARTS
            .get_or_init(|| {
                (0..crate::signatures::FUNCTIONS.len() * KEPT)
                    .map(|_| std::sync::atomic::AtomicU8::new(u8::MAX))
                    .collect()
            })
            .get(i * KEPT + args.len()),
        _ => None,
    };
    if let Some(slot) = remembered {
        let part = slot.load(Relaxed);
        if part < FN_PARTS {
            if let Some(result) = fn_part(part, local, args, cx) {
                return Some(result);
            }
        }
    }
    for part in 0..FN_PARTS {
        if let Some(result) = fn_part(part, local, args, cx) {
            if let Some(slot) = remembered {
                slot.store(part, Relaxed);
            }
            return Some(result);
        }
    }
    None
}

/// The functions of the `fn` namespace that have no part of their own.
fn fn_core(local: &str, args: &[Sequence], cx: &dyn Context) -> Option<XdmResult<Sequence>> {
    Some(match local {
        "true" => Ok(boolean(true)),
        "false" => Ok(boolean(false)),
        "not" => ebv(&args[0]).map(|b| boolean(!b)),
        "boolean" => ebv(&args[0]).map(boolean),
        "deep-equal" => collation(args.get(2), cx)
            .and_then(|c| deep_equal_with(&args[0], &args[1], cx.implicit_timezone(), &c))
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
        _ => return None,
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

/// A number as a double: an integer or a decimal as the double nearest
/// to it.
pub(crate) fn to_double(a: &AtomicValue) -> f64 {
    match a.payload() {
        Payload::Double(d) => *d,
        Payload::Float(f) => f64::from(*f),
        // An integer of 64 bits is rounded to the nearest double by the
        // conversion itself, as reading its digits rounds it.
        #[allow(clippy::cast_precision_loss)]
        Payload::Integer(i) if i.to_i64().is_some() => i.to_i64().unwrap_or_default() as f64,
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

/// How two atomic values stand to each other under `lt` and `gt`, with
/// strings (and untyped and URI values) ordered by `collation`: one answer
/// where [`compare_with`] would be asked twice, for sorting. `None` when
/// neither is less than the other and they are not equal, as with `NaN`.
///
/// # Errors
/// `XPTY0004` for values that cannot be compared with `lt`.
pub fn ordering_with(
    a: &AtomicValue,
    b: &AtomicValue,
    implicit_timezone: i16,
    collation: &Collation,
) -> XdmResult<Option<std::cmp::Ordering>> {
    if collation.is_codepoint() || !(is_stringish(a) && is_stringish(b)) {
        return urdr_xsd_types::ordering(a, b, implicit_timezone);
    }
    Ok(Some(collation.compare(
        a.as_str().unwrap_or_default(),
        b.as_str().unwrap_or_default(),
    )))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signatures::FUNCTIONS;
    use urdr_xq_syntax::Version;

    /// A context with the defaults and no clock.
    struct Plain;

    impl Context for Plain {
        fn implicit_timezone(&self) -> i16 {
            0
        }

        fn current_datetime(&self) -> XdmResult<urdr_xdm::DateTime> {
            Err(XdmError::new("FOER0000", "this test has no clock"))
        }
    }

    /// An integer becomes the double its digits read as, also where no
    /// double is equal to it.
    #[test]
    fn an_integer_is_the_double_its_digits_read_as() {
        let near = |n: i64| [n - 2, n - 1, n, n + 1, n + 2];
        let small = [0, 1, -1, 7, 1_000_000, i64::MAX, i64::MIN, i64::MAX - 1];
        let wide = [1_i64 << 53, 1 << 54, (1 << 60) + (1 << 7), -(1 << 53)];
        for n in small.into_iter().chain(wide.into_iter().flat_map(near)) {
            let read: f64 = n.to_string().parse().unwrap_or(f64::NAN);
            let got = to_double(&AtomicValue::integer(n));
            assert_eq!(got.to_bits(), read.to_bits(), "{n}");
        }
        // Beyond 64 bits, and a decimal.
        let big = urdr_xdm::Integer::from(u64::MAX).mul(&urdr_xdm::Integer::from(1000_i64));
        assert_eq!(
            to_double(&AtomicValue::integer(big)),
            18_446_744_073_709_551_615_000.0
        );
        let half = cast(
            &AtomicValue::string("2.5"),
            AtomicType::Decimal,
            &NoPrefixes,
        );
        assert_eq!(half.as_ref().map(to_double).ok(), Some(2.5));
        assert!(to_double(&AtomicValue::string("1")).is_nan());
    }

    /// One answer of [`ordering_with`] says what `lt` and `gt` say between
    /// them, under the codepoint collation and under one that folds case.
    #[test]
    #[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    fn an_ordering_is_what_lt_and_gt_say_under_a_collation() {
        use std::cmp::Ordering;
        use urdr_xsd_types::Comparison;
        let folding = Collation::from_uri(
            "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive",
        )
        .unwrap();
        let values = [
            AtomicValue::string("a"),
            AtomicValue::string("B"),
            AtomicValue::string("b"),
            AtomicValue::string(""),
            AtomicValue::untyped("A"),
            AtomicValue::integer(1),
            AtomicValue::integer(2),
            AtomicValue::double(f64::NAN),
        ];
        for collation in [&Collation::codepoint(), &folding] {
            for a in &values {
                for b in &values {
                    let lt = compare_with(a, b, Comparison::Lt, 0, collation);
                    let gt = compare_with(a, b, Comparison::Gt, 0, collation);
                    match ordering_with(a, b, 0, collation) {
                        Ok(order) => {
                            assert_eq!(lt.unwrap(), order == Some(Ordering::Less));
                            assert_eq!(gt.unwrap(), order == Some(Ordering::Greater));
                        }
                        Err(e) => {
                            assert_eq!(lt.unwrap_err().code(), e.code());
                            assert_eq!(gt.unwrap_err().code(), e.code());
                        }
                    }
                }
            }
        }
        let (small, large) = (AtomicValue::string("b"), AtomicValue::string("B"));
        assert_eq!(
            ordering_with(&small, &large, 0, &folding).unwrap(),
            Some(Ordering::Equal)
        );
        assert_eq!(
            ordering_with(&small, &large, 0, &Collation::codepoint()).unwrap(),
            Some(Ordering::Greater)
        );
    }

    /// The parts of the `fn` namespace that answer `local` for `args`.
    fn answering(local: &str, args: &[Sequence]) -> Vec<u8> {
        (0..FN_PARTS)
            .filter(|part| fn_part(*part, local, args, &Plain).is_some())
            .collect()
    }

    /// [`fn_namespace`] asks the part it remembers for a function before
    /// the others. That is the answer of asking in order only if one part
    /// at most answers a function with a number of arguments, and the
    /// same part whatever the arguments are.
    #[test]
    fn one_part_answers_a_function_whatever_its_arguments_are() {
        let shapes = [
            Sequence::empty(),
            Sequence::one(AtomicValue::string("a")),
            Sequence::one(AtomicValue::integer(1)),
            Sequence::from(vec![
                Item::Atomic(AtomicValue::string("a")),
                Item::Atomic(AtomicValue::string("b")),
            ]),
        ];
        let mut answered = 0;
        for f in FUNCTIONS.iter().filter(|f| f.namespace == Namespace::Fn) {
            let mut arities = f.arities_in(Version::V4_0);
            if let Some(from) = f.variadic_from() {
                arities.extend(from..from + 3);
            }
            for arity in arities {
                let mut parts: Option<Vec<u8>> = None;
                for shape in &shapes {
                    let args = vec![shape.clone(); arity];
                    let now = answering(f.local, &args);
                    assert!(
                        now.len() <= 1,
                        "fn:{}#{arity} is answered by the parts {now:?}",
                        f.local
                    );
                    if let Some(before) = &parts {
                        assert_eq!(
                            before, &now,
                            "fn:{}#{arity} is answered by another part for {shape:?}",
                            f.local
                        );
                    }
                    answered += now.len();
                    parts = Some(now);
                }
            }
        }
        // The library has most of the namespace; the evaluator answers
        // the rest (`fn:doc`, `fn:for-each`).
        assert!(answered > 4 * 150, "{answered}");
    }

    /// The evaluator takes a call whose declared result is one item at
    /// most as a single value, so no function may give more than its
    /// type allows, whatever it is given.
    #[test]
    fn a_function_gives_no_more_than_its_type_allows() {
        let shapes = [
            Sequence::empty(),
            Sequence::one(AtomicValue::string("a")),
            Sequence::one(AtomicValue::integer(1)),
            Sequence::from(vec![
                Item::Atomic(AtomicValue::string("a")),
                Item::Atomic(AtomicValue::string("b")),
            ]),
            Sequence::from(vec![
                Item::Atomic(AtomicValue::integer(1)),
                Item::Atomic(AtomicValue::integer(2)),
            ]),
        ];
        let mut answered = 0;
        for f in FUNCTIONS.iter() {
            for arity in f.arities_in(Version::V4_0) {
                let Some((_, result)) = crate::types::types(f, arity) else {
                    continue;
                };
                if result.ends_with(['*', '+']) {
                    continue;
                }
                for shape in &shapes {
                    if let Ok(given) = call(f, &vec![shape.clone(); arity], &Plain) {
                        answered += 1;
                        assert!(
                            given.len() <= 1,
                            "{}#{arity} is {result} and gave {} items for {shape:?}",
                            f.local,
                            given.len()
                        );
                    }
                }
            }
        }
        assert!(answered > 300, "{answered}");
    }

    /// What [`fn_namespace`] gives does not depend on what was called
    /// before: every function is asked for twice over, in two orders, and
    /// answers as the parts asked in order do.
    #[test]
    fn a_remembered_part_gives_what_asking_in_order_gives() {
        let arg = Sequence::one(AtomicValue::string("a"));
        let calls: Vec<(&BuiltinFunction, Vec<Sequence>)> = FUNCTIONS
            .iter()
            .filter(|f| f.namespace == Namespace::Fn)
            .flat_map(|f| {
                f.arities_in(Version::V4_0)
                    .into_iter()
                    .map(move |arity| (f, arity))
            })
            .map(|(f, arity)| (f, vec![arg.clone(); arity]))
            .collect();
        let in_order = |f: &BuiltinFunction, args: &[Sequence]| {
            (0..FN_PARTS).find_map(|part| fn_part(part, f.local, args, &Plain))
        };
        let shown = |r: Option<XdmResult<Sequence>>| match r {
            None => "none".to_owned(),
            // A node is a new one each time it is built.
            Some(Ok(v)) => v
                .iter()
                .map(|item| match item {
                    Item::Atomic(a) => format!("{a:?}"),
                    Item::Node(_) => "node".to_owned(),
                    _ => "item".to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" "),
            Some(Err(e)) => format!("error {e:?}"),
        };
        for turn in 0..2 {
            let forward = calls.iter();
            let order: Vec<_> = if turn == 0 {
                forward.collect()
            } else {
                forward.rev().collect()
            };
            for (f, args) in order {
                assert_eq!(
                    shown(fn_namespace(f, args, &Plain)),
                    shown(in_order(f, args)),
                    "fn:{}#{}",
                    f.local,
                    args.len()
                );
            }
        }
    }
}
