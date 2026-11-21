//! Functions on sequences (Functions and Operators 3.1, sections 14.1
//! to 14.4).

use urdr_xdm::{AtomicType, AtomicValue, Item, Payload, Sequence, XdmError, XdmResult};
use urdr_xsd_types::{Comparison, NoPrefixes, cast};

use urdr_collation::Collation;

use super::{
    Context, atomize, boolean, collation, compare_with, integer, opt, required_double,
    required_integer,
};
use crate::ops::{ArithOp, arithmetic};

pub(super) fn call(
    local: &str,
    args: &[Sequence],
    cx: &dyn Context,
) -> Option<XdmResult<Sequence>> {
    let tz = cx.implicit_timezone();
    let a = &args[0];
    Some(match local {
        "empty" => Ok(boolean(a.is_empty())),
        "exists" => Ok(boolean(!a.is_empty())),
        "count" => Ok(integer(i64::try_from(a.len()).unwrap_or(i64::MAX))),
        "head" => Ok(a
            .get(0)
            .cloned()
            .map_or_else(Sequence::empty, Sequence::one)),
        "tail" => Ok(a.iter().skip(1).cloned().collect()),
        "reverse" => Ok(a.iter().rev().cloned().collect()),
        "unordered" => Ok(a.clone()),
        "data" => atomize(a).map(|v| v.into_iter().map(Item::Atomic).collect()),
        "exactly-one" => cardinality(a, a.len() == 1, "FORG0005", "exactly one item"),
        "zero-or-one" => cardinality(a, a.len() <= 1, "FORG0003", "at most one item"),
        "one-or-more" => cardinality(a, !a.is_empty(), "FORG0004", "at least one item"),
        "subsequence" => subsequence(args),
        "remove" => remove(args),
        "insert-before" => insert_before(args),
        "index-of" => collation(args.get(2), cx).and_then(|c| index_of(args, tz, &c)),
        "distinct-values" => collation(args.get(1), cx).and_then(|c| distinct_values(args, tz, &c)),
        "sum" => sum(args),
        "avg" => avg(a),
        "min" => collation(args.get(1), cx).and_then(|c| min_max(args, Comparison::Lt, tz, &c)),
        "max" => collation(args.get(1), cx).and_then(|c| min_max(args, Comparison::Gt, tz, &c)),
        _ => return None,
    })
}

fn cardinality(a: &Sequence, ok: bool, code: &'static str, what: &str) -> XdmResult<Sequence> {
    if ok {
        Ok(a.clone())
    } else {
        Err(XdmError::new(
            code,
            format!("the sequence must hold {what}, but it holds {}", a.len()),
        ))
    }
}

/// `fn:subsequence`: items at positions `p` with
/// `round(start) <= p < round(start) + round(length)`.
fn subsequence(args: &[Sequence]) -> XdmResult<Sequence> {
    let (start, end) = subsequence_bounds(&args[1], args.get(2))?;
    #[allow(clippy::cast_precision_loss)] // Positions beyond 2^53 are unreachable.
    Ok(args[0]
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            let p = (*i + 1) as f64;
            p >= start && p < end
        })
        .map(|(_, item)| item.clone())
        .collect())
}

/// The positions `fn:subsequence` keeps: `start <= p < end`, from its
/// second and third arguments. A caller that streams the input can stop
/// once `p >= end`.
///
/// # Errors
/// `XPTY0004` if an argument is not a number.
pub fn subsequence_bounds(start: &Sequence, length: Option<&Sequence>) -> XdmResult<(f64, f64)> {
    let start = round(required_double(start)?);
    let end = match length {
        Some(l) => start + round(required_double(l)?),
        None => f64::INFINITY,
    };
    Ok((start, end))
}

/// Rounds half up, as `fn:round` does for doubles.
fn round(d: f64) -> f64 {
    if d.is_finite() { (d + 0.5).floor() } else { d }
}

fn position(seq: &Sequence) -> XdmResult<i64> {
    required_integer(seq)
}

fn remove(args: &[Sequence]) -> XdmResult<Sequence> {
    let p = position(&args[1])?;
    Ok(args[0]
        .iter()
        .enumerate()
        .filter(|(i, _)| i64::try_from(*i + 1).ok() != Some(p))
        .map(|(_, item)| item.clone())
        .collect())
}

fn insert_before(args: &[Sequence]) -> XdmResult<Sequence> {
    let target = &args[0];
    let p = position(&args[1])?;
    let at = usize::try_from(p.max(1) - 1)
        .unwrap_or(usize::MAX)
        .min(target.len());
    let mut out: Vec<Item> = target.iter().take(at).cloned().collect();
    out.extend(args[2].iter().cloned());
    out.extend(target.iter().skip(at).cloned());
    Ok(Sequence::from(out))
}

fn is_nan(a: &AtomicValue) -> bool {
    match a.payload() {
        Payload::Double(d) => d.is_nan(),
        Payload::Float(f) => f.is_nan(),
        _ => false,
    }
}

/// `eq` with strings compared under collation `c`, false rather than an
/// error for values that cannot be compared.
fn equal_with(a: &AtomicValue, b: &AtomicValue, tz: i16, c: &Collation) -> bool {
    compare_with(a, b, Comparison::Eq, tz, c).unwrap_or(false)
}

/// Untyped values are compared as strings by `fn:index-of` and
/// `fn:distinct-values`.
fn as_string_if_untyped(a: AtomicValue) -> AtomicValue {
    if a.type_annotation() == AtomicType::UntypedAtomic {
        AtomicValue::string(a.as_str().unwrap_or_default())
    } else {
        a
    }
}

fn index_of(args: &[Sequence], tz: i16, c: &Collation) -> XdmResult<Sequence> {
    let search = super::required_atomic(&args[1]).map(as_string_if_untyped)?;
    let mut out = Vec::new();
    for (i, a) in atomize(&args[0])?.into_iter().enumerate() {
        if equal_with(&as_string_if_untyped(a), &search, tz, c) {
            out.push(Item::Atomic(AtomicValue::integer(
                i64::try_from(i + 1).unwrap_or(i64::MAX),
            )));
        }
    }
    Ok(Sequence::from(out))
}

fn distinct_values(args: &[Sequence], tz: i16, c: &Collation) -> XdmResult<Sequence> {
    let mut seen: Vec<AtomicValue> = Vec::new();
    for a in atomize(&args[0])? {
        let a = as_string_if_untyped(a);
        let dup = seen
            .iter()
            .any(|s| (is_nan(s) && is_nan(&a)) || equal_with(s, &a, tz, c));
        if !dup {
            seen.push(a);
        }
    }
    Ok(seen.into_iter().map(Item::Atomic).collect())
}

/// The values of an aggregate: untyped values become doubles.
fn aggregate_values(seq: &Sequence) -> XdmResult<Vec<AtomicValue>> {
    atomize(seq)?
        .into_iter()
        .map(|a| {
            if a.type_annotation() == AtomicType::UntypedAtomic {
                cast(&a, AtomicType::Double, &NoPrefixes)
            } else {
                Ok(a)
            }
        })
        .collect()
}

fn not_summable() -> XdmError {
    XdmError::new("FORG0006", "the values cannot be added together")
}

fn total(values: &[AtomicValue]) -> XdmResult<Option<AtomicValue>> {
    let mut iter = values.iter();
    let Some(first) = iter.next() else {
        return Ok(None);
    };
    // Only the two ordered duration types can be added; xs:duration
    // itself cannot (FORG0006).
    let duration = matches!(
        first.type_annotation(),
        t if t.is_subtype_of(AtomicType::YearMonthDuration)
            || t.is_subtype_of(AtomicType::DayTimeDuration)
    );
    if !first.is_numeric() && !duration {
        return Err(not_summable());
    }
    let mut acc = first.clone();
    for v in iter {
        acc = arithmetic(ArithOp::Add, &acc, v).map_err(|e| {
            if e.code() == "XPTY0004" {
                not_summable()
            } else {
                e
            }
        })?;
    }
    Ok(Some(acc))
}

fn sum(args: &[Sequence]) -> XdmResult<Sequence> {
    let values = aggregate_values(&args[0])?;
    match total(&values)? {
        Some(t) => Ok(Sequence::one(t)),
        None => match args.get(1) {
            Some(zero) => Ok(zero.clone()),
            None => Ok(integer(0)),
        },
    }
}

fn avg(a: &Sequence) -> XdmResult<Sequence> {
    let values = aggregate_values(a)?;
    let Some(t) = total(&values)? else {
        return Ok(Sequence::empty());
    };
    let n = AtomicValue::integer(i64::try_from(values.len()).unwrap_or(i64::MAX));
    arithmetic(ArithOp::Div, &t, &n).map(Sequence::one)
}

fn numeric_rank(a: &AtomicValue) -> u8 {
    match a.payload() {
        Payload::Integer(_) => 0,
        Payload::Decimal(_) => 1,
        Payload::Float(_) => 2,
        _ => 3,
    }
}

/// `fn:min` and `fn:max`: `better` is `Lt` for the minimum.
fn min_max(args: &[Sequence], better: Comparison, tz: i16, c: &Collation) -> XdmResult<Sequence> {
    let values = aggregate_values(&args[0])?;
    let incomparable = || XdmError::new("FORG0006", "the values cannot be compared");
    let mut best: Option<AtomicValue> = None;
    let mut top_rank = 0;
    let mut nan = None;
    // Values that are all xs:anyURI keep that type; mixed with strings
    // they become strings (Functions and Operators 3.1, section 14.4.4).
    let all_uris = values
        .iter()
        .all(|v| v.type_annotation().is_subtype_of(AtomicType::AnyUri));
    for v in values {
        let v = if v.type_annotation().is_subtype_of(AtomicType::AnyUri) && !all_uris {
            AtomicValue::string(v.as_str().unwrap_or_default())
        } else {
            v
        };
        if v.is_numeric() {
            top_rank = top_rank.max(numeric_rank(&v));
            if is_nan(&v) {
                nan.get_or_insert_with(|| v.clone());
            }
        }
        best = Some(match best {
            None => {
                // A lone value must still be of an ordered type.
                compare_with(&v, &v, better, tz, c).map_err(|_| incomparable())?;
                v
            }
            Some(b) => {
                if compare_with(&v, &b, better, tz, c).map_err(|_| incomparable())? {
                    v
                } else {
                    b
                }
            }
        });
    }
    let Some(best) = best else {
        return Ok(Sequence::empty());
    };
    if best.is_numeric() {
        let target = match nan.as_ref().map_or(top_rank, numeric_rank).max(top_rank) {
            0 => AtomicType::Integer,
            1 => AtomicType::Decimal,
            2 => AtomicType::Float,
            _ => AtomicType::Double,
        };
        let result = nan.unwrap_or(best);
        if numeric_rank(&result) < numeric_rank_of(target) {
            return cast(&result, target, &NoPrefixes).map(Sequence::one);
        }
        return Ok(Sequence::one(result));
    }
    Ok(opt(Some(best)))
}

fn numeric_rank_of(t: AtomicType) -> u8 {
    match t {
        AtomicType::Integer => 0,
        AtomicType::Decimal => 1,
        AtomicType::Float => 2,
        _ => 3,
    }
}
