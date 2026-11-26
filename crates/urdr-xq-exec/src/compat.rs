//! XPath 1.0 compatibility mode: the rules a query follows when the host
//! runs it with [`DynamicContext::xpath1_compatibility`] set, as an XSLT
//! 1.0 stylesheet does.
//!
//! - Function arguments (XPath 3.1, section 3.1.5.2): where a function
//!   expects a single item, only the first item of the argument is passed;
//!   where it expects a string, the argument becomes `fn:string` of it;
//!   where it expects a number, `fn:number` of it, so an empty argument
//!   is `NaN` there.
//! - Arithmetic (section 3.5): each operand is its first atomic value,
//!   converted with `fn:number`; an empty operand makes the result `NaN`.
//! - General comparisons (section 3.7.2): a boolean operand turns the other
//!   operand into a boolean, `<`, `<=`, `>` and `>=` compare numbers, and a
//!   number compared with anything compares as a number.
//!
//! [`DynamicContext::xpath1_compatibility`]: crate::DynamicContext::xpath1_compatibility

use urdr_xdm::{AtomicType, AtomicValue, Item, Payload};
use urdr_xq_functions::BuiltinFunction;
use urdr_xq_plan::{Comparison, Span};
use urdr_xsd_types::NoPrefixes;

use crate::eval::{R, atomize, ebv};
use crate::{DynamicError, Items};

/// `fn:number` of one atomic value: the value as an `xs:double`, or `NaN`
/// when it cannot be cast to one.
pub(crate) fn number(a: &AtomicValue) -> AtomicValue {
    let d = urdr_xsd_types::cast(a, AtomicType::Double, &NoPrefixes)
        .ok()
        .and_then(|d| match d.payload() {
            Payload::Double(d) => Some(*d),
            _ => None,
        })
        .unwrap_or(f64::NAN);
    AtomicValue::double(d)
}

/// `fn:string` of an item, or of the empty sequence.
fn string(item: Option<&Item>, span: Span) -> R<AtomicValue> {
    let s = match item {
        None => String::new(),
        Some(Item::Node(n)) => n.string_value(),
        Some(Item::Atomic(a)) => urdr_xsd_types::to_string(a),
        Some(_) => {
            return Err(DynamicError::w3c(
                "FOTY0014",
                "fn:string is not defined for a function item, map or array",
                span,
            ));
        }
    };
    Ok(AtomicValue::string(s))
}

/// The first atomic value of an item, if it has one.
fn first_atom(item: Option<&Item>, span: Span) -> R<Option<AtomicValue>> {
    let Some(item) = item else {
        return Ok(None);
    };
    let mut v = Vec::new();
    atomize(item.clone(), &mut v, span)?;
    Ok(v.into_iter().next())
}

/// The arguments of a call of the built-in function `f`, converted by the
/// XPath 1.0 rules for the parameter types the function declares.
pub(crate) fn arguments(
    f: &BuiltinFunction,
    mut args: Vec<Vec<Item>>,
    span: Span,
) -> R<Vec<Vec<Item>>> {
    let Some((params, _)) = urdr_xq_functions::types::types(f, args.len()) else {
        return Ok(args);
    };
    for (arg, ty) in args.iter_mut().zip(params) {
        convert(arg, ty, span)?;
    }
    Ok(args)
}

/// Converts one argument for a parameter of type `ty`, written as the
/// function catalog writes it (`xs:string?`, `node()`, `item()*`).
fn convert(arg: &mut Vec<Item>, ty: &str, span: Span) -> R<()> {
    // A parameter that takes a sequence keeps the whole argument.
    if ty.ends_with('*') || ty.ends_with('+') {
        return Ok(());
    }
    let (base, optional) = match ty.strip_suffix('?') {
        Some(base) => (base, true),
        None => (ty, false),
    };
    arg.truncate(1);
    // `fn:number(())` is `NaN`, so an empty argument for a number is one
    // even where the parameter is optional: `round(())` is `NaN`.
    let numeric = matches!(base, "xs:double" | "xs:numeric");
    let missing = arg.is_empty() && (!optional || numeric);
    match base {
        "xs:string" => {
            let fits = matches!(arg.first(), Some(Item::Atomic(a))
                if a.type_annotation().is_subtype_of(AtomicType::String));
            if missing || (!arg.is_empty() && !fits) {
                *arg = vec![Item::Atomic(string(arg.first(), span)?)];
            }
        }
        "xs:double" | "xs:numeric" => {
            let fits = matches!(arg.first(), Some(Item::Atomic(a)) if a.is_numeric());
            if missing || (!arg.is_empty() && !fits) {
                let n = first_atom(arg.first(), span)?
                    .map_or_else(|| AtomicValue::double(f64::NAN), |a| number(&a));
                *arg = vec![Item::Atomic(n)];
            }
        }
        _ => {}
    }
    Ok(())
}

/// One operand of an arithmetic expression: its first atomic value,
/// converted to `xs:double` unless it is a double, a duration, a date or a
/// time already. `None` for an empty operand, which makes the result `NaN`.
pub(crate) fn arithmetic_operand(items: Items<'_>, span: Span) -> R<Option<AtomicValue>> {
    let mut v = Vec::new();
    for item in items {
        atomize(item?, &mut v, span)?;
        if !v.is_empty() {
            break;
        }
    }
    Ok(v.into_iter().next().map(|a| {
        if matches!(
            a.type_annotation().primitive(),
            AtomicType::Boolean
                | AtomicType::String
                | AtomicType::Decimal
                | AtomicType::Float
                | AtomicType::UntypedAtomic
        ) {
            number(&a)
        } else {
            a
        }
    }))
}

/// A general comparison by the XPath 1.0 rules. `compare` is the value
/// comparison the general comparison applies to each pair of values, and
/// `prefixes` the namespaces an untyped value compared with an `xs:QName`
/// is cast with.
pub(crate) fn general_comparison(
    c: Comparison,
    left: Vec<Item>,
    right: Vec<Item>,
    span: Span,
    prefixes: &dyn urdr_xsd_types::PrefixResolver,
    compare: impl Fn(&AtomicValue, &AtomicValue) -> R<bool>,
) -> R<bool> {
    let single_boolean =
        |v: &[Item]| matches!(v, [Item::Atomic(a)] if a.type_annotation() == AtomicType::Boolean);
    // A boolean operand makes the comparison one of booleans.
    let (left, right) = if single_boolean(&left) || single_boolean(&right) {
        let as_boolean = |v: Vec<Item>| -> R<Vec<AtomicValue>> {
            let b = ebv(Box::new(v.into_iter().map(Ok)), span)?;
            Ok(vec![AtomicValue::boolean(b)])
        };
        (as_boolean(left)?, as_boolean(right)?)
    } else {
        let atoms = |v: Vec<Item>| -> R<Vec<AtomicValue>> {
            let mut out = Vec::new();
            for item in v {
                atomize(item, &mut out, span)?;
            }
            Ok(out)
        };
        (atoms(left)?, atoms(right)?)
    };
    let ordering = matches!(
        c,
        Comparison::Lt | Comparison::Le | Comparison::Gt | Comparison::Ge
    );
    for l in &left {
        for r in &right {
            let (a, b) = pair(l, r, ordering, prefixes, span)?;
            if compare(&a, &b)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The two values a general comparison compares, after the XPath 1.0
/// conversions.
fn pair(
    l: &AtomicValue,
    r: &AtomicValue,
    ordering: bool,
    prefixes: &dyn urdr_xsd_types::PrefixResolver,
    span: Span,
) -> R<(AtomicValue, AtomicValue)> {
    let untyped = |a: &AtomicValue| a.type_annotation() == AtomicType::UntypedAtomic;
    let string_typed = |a: &AtomicValue| a.type_annotation().is_subtype_of(AtomicType::String);
    if ordering || l.is_numeric() || r.is_numeric() {
        return Ok((number(l), number(r)));
    }
    if string_typed(l) || string_typed(r) || (untyped(l) && untyped(r)) {
        let s = |a: &AtomicValue| AtomicValue::string(urdr_xsd_types::to_string(a));
        return Ok((s(l), s(r)));
    }
    let cast = |a: &AtomicValue, other: &AtomicValue| -> R<AtomicValue> {
        urdr_xsd_types::cast(a, other.type_annotation().primitive(), prefixes)
            .map_err(|e| DynamicError::from_xdm(&e, span))
    };
    match (untyped(l), untyped(r)) {
        (true, false) => Ok((cast(l, r)?, r.clone())),
        (false, true) => Ok((l.clone(), cast(r, l)?)),
        _ => Ok((l.clone(), r.clone())),
    }
}
