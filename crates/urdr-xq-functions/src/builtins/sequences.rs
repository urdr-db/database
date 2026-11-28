//! Functions on sequences (Functions and Operators 3.1, sections 14.1
//! to 14.4).

use std::collections::HashMap;

use urdr_xdm::{AtomicType, AtomicValue, Item, MapKey, Payload, Sequence, XdmError, XdmResult};
use urdr_xsd_types::{Comparison, NoPrefixes, cast};

use urdr_collation::Collation;

use super::grouping::Loose;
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

/// Up to this many values `fn:distinct-values` compares each with each;
/// a table costs more than it saves for so few.
const FEW_VALUES: usize = 8;

/// Whether `a` is a value `fn:distinct-values` has already, among `seen`.
fn is_among(seen: &[AtomicValue], a: &AtomicValue, tz: i16, c: &Collation) -> bool {
    seen.iter()
        .any(|s| (is_nan(s) && is_nan(a)) || equal_with(s, a, tz, c))
}

/// `fn:distinct-values`: the first of each run of values that are equal
/// (`eq`, with `NaN` equal to itself and an untyped value a string), in
/// the order they come in.
///
/// With the codepoint collation the values are looked up in a table by
/// their map key, so the work grows with the number of values and not
/// with its square. A map key is the same equality except between a
/// decimal or integer and a float or double, and between a date or time
/// with a timezone and one without ([`Loose`]): a value of such a kind
/// that the table does not have is compared with the kept values of the
/// other kind. With another collation, and for a few values, each value
/// is compared with each one kept.
fn distinct_values(args: &[Sequence], tz: i16, c: &Collation) -> XdmResult<Sequence> {
    let values = atomize(&args[0])?;
    let mut seen: Vec<AtomicValue> = Vec::new();
    if values.len() <= FEW_VALUES || !c.is_codepoint() {
        for a in values {
            let a = as_string_if_untyped(a);
            let dup = seen
                .iter()
                .any(|s| (is_nan(s) && is_nan(&a)) || equal_with(s, &a, tz, c));
            if !dup {
                seen.push(a);
            }
        }
        return Ok(seen.into_iter().map(Item::Atomic).collect());
    }
    // For each map key met: the place in `seen` of the value it equals.
    let mut index: HashMap<MapKey, usize> = HashMap::new();
    // The places in `seen` of the values of each loose kind.
    let mut loose: [Vec<usize>; 4] = Default::default();
    for a in values {
        let a = as_string_if_untyped(a);
        let kind = Loose::of(&a);
        let key = MapKey::new(a);
        let a = key.value();
        if let Some(&at) = index.get(&key) {
            // The same map key is the same value, but for a number that
            // was filed under a value of the other kind it equals: what
            // that one equals, this one may not.
            let same = seen
                .get(at)
                .is_some_and(|s| (is_nan(s) && is_nan(a)) || equal_with(s, a, tz, c));
            if !same && !is_among(&seen, a, tz, c) {
                if let Some(k) = kind {
                    loose[k as usize].push(seen.len());
                }
                seen.push(a.clone());
            }
            continue;
        }
        let equal = kind.and_then(|k| {
            loose[k.other() as usize]
                .iter()
                .copied()
                .find(|&i| seen.get(i).is_some_and(|s| equal_with(s, a, tz, c)))
        });
        let at = equal.unwrap_or_else(|| {
            if let Some(k) = kind {
                loose[k as usize].push(seen.len());
            }
            seen.push(a.clone());
            seen.len() - 1
        });
        index.insert(key, at);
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use super::*;

    fn typed(text: &str, to: AtomicType) -> AtomicValue {
        cast(&AtomicValue::string(text), to, &NoPrefixes).unwrap()
    }

    /// `fn:distinct-values` as it is defined: each value compared with
    /// each one kept.
    fn one_by_one(values: &[AtomicValue], tz: i16) -> Vec<AtomicValue> {
        let c = Collation::codepoint();
        let mut seen: Vec<AtomicValue> = Vec::new();
        for a in values {
            let a = as_string_if_untyped(a.clone());
            if !is_among(&seen, &a, tz, &c) {
                seen.push(a);
            }
        }
        seen
    }

    fn distinct(values: &[AtomicValue], tz: i16) -> Vec<AtomicValue> {
        let sequence: Sequence = values.iter().cloned().map(Item::Atomic).collect();
        distinct_values(&[sequence], tz, &Collation::codepoint())
            .unwrap()
            .iter()
            .map(|item| match item {
                Item::Atomic(a) => a.clone(),
                _ => panic!("an atomic value"),
            })
            .collect()
    }

    /// The same values of the same types, in the same order.
    fn same(a: &[AtomicValue], b: &[AtomicValue]) -> bool {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(a, b)| format!("{a:?}") == format!("{b:?}"))
    }

    /// Values of every kind, among them the ones that are equal without
    /// being the same map key and the ones that are not equal to
    /// themselves or to anything.
    fn mixed() -> Vec<AtomicValue> {
        use AtomicType as T;
        let mut values = Vec::new();
        for (text, to) in [
            ("1", T::Integer),
            ("1.0", T::Decimal),
            ("1", T::Double),
            ("1", T::Float),
            ("1", T::String),
            ("1", T::UntypedAtomic),
            ("0.1", T::Decimal),
            ("0.1", T::Double),
            ("0.1", T::Float),
            ("0.100000001490116119384765625", T::Decimal),
            ("0.100000001490116119384765625", T::Double),
            ("0.1000000000000000055511151231257827", T::Decimal),
            ("NaN", T::Double),
            ("NaN", T::Float),
            ("INF", T::Double),
            ("-INF", T::Float),
            ("0", T::Double),
            ("-0", T::Double),
            ("0", T::Integer),
            ("9007199254740993", T::Integer),
            ("9007199254740992", T::Double),
            ("9007199254740992", T::Integer),
            ("a", T::String),
            ("a", T::AnyUri),
            ("a", T::UntypedAtomic),
            ("A", T::String),
            ("", T::String),
            ("true", T::Boolean),
            ("true", T::String),
            ("2026-11-28", T::Date),
            ("2026-11-28Z", T::Date),
            ("2026-11-28+01:00", T::Date),
            ("2026-11-28T00:00:00", T::DateTime),
            ("2026-11-28T00:00:00Z", T::DateTime),
            ("2026-11-28T01:00:00+01:00", T::DateTime),
            ("12:00:00", T::Time),
            ("12:00:00Z", T::Time),
            ("2026", T::GYear),
            ("P0M", T::YearMonthDuration),
            ("PT0S", T::DayTimeDuration),
            ("P1M", T::Duration),
            ("P1M", T::YearMonthDuration),
            ("PT60S", T::DayTimeDuration),
            ("PT1M", T::Duration),
            ("00ff", T::HexBinary),
            ("AP8=", T::Base64Binary),
        ] {
            values.push(typed(text, to));
        }
        values
    }

    #[test]
    fn many_values_are_found_as_few_are() {
        let mixed = mixed();
        assert!(mixed.len() > FEW_VALUES);
        // In every rotation and in reverse: which of two equal values is
        // kept, and which values a number is compared with, depend on
        // the order.
        for tz in [0, 60, -300] {
            for start in 0..mixed.len() {
                let mut values = mixed.clone();
                values.rotate_left(start);
                let (a, b) = (distinct(&values, tz), one_by_one(&values, tz));
                assert!(same(&a, &b), "from {start}: {a:#?}\n{b:#?}");
                values.reverse();
                assert!(
                    same(&distinct(&values, tz), &one_by_one(&values, tz)),
                    "to {start}"
                );
                // Each value twice, and all of them again.
                let twice: Vec<_> = values
                    .iter()
                    .flat_map(|v| [v.clone(), v.clone()])
                    .chain(values.iter().cloned())
                    .collect();
                assert!(same(&distinct(&twice, tz), &one_by_one(&twice, tz)));
            }
        }
    }

    #[test]
    fn many_distinct_values_stay_distinct() {
        // Strings, numbers and untyped values that repeat with a period,
        // so each kind has many distinct values and many repeats.
        let mut values = Vec::new();
        for i in 0..6000_i64 {
            values.push(AtomicValue::string(format!("d0e{}", i % 1500)));
            values.push(AtomicValue::integer(i % 700));
            values.push(typed(&format!("u{}", i % 300), AtomicType::UntypedAtomic));
        }
        let found = distinct(&values, 0);
        assert_eq!(found.len(), 1500 + 700 + 300);
        assert!(same(&found, &one_by_one(&values, 0)));
    }

    #[test]
    fn another_collation_compares_as_before() {
        let c = Collation::codepoint();
        let few: Sequence = ["b", "a", "b"]
            .into_iter()
            .map(|s| Item::Atomic(AtomicValue::string(s)))
            .collect();
        assert_eq!(distinct_values(&[few], 0, &c).unwrap().len(), 2);
        assert_eq!(
            distinct_values(&[Sequence::empty()], 0, &c).unwrap().len(),
            0
        );
    }
}
