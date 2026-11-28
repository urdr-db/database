//! Value comparison of atomic values: `eq`, `ne`, `lt`, `le`, `gt`, `ge`
//! (XPath 3.1, section 3.7.1, and the `op:*-equal`, `op:*-less-than`
//! functions of Functions and Operators 3.1).

use std::cmp::Ordering;

use urdr_xdm::{AtomicType, AtomicValue, Payload};

use crate::cast::{to_double, to_float};
use crate::{XdmError, XdmResult};

/// A value comparison operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparison {
    /// `eq`
    Eq,
    /// `ne`
    Ne,
    /// `lt`
    Lt,
    /// `le`
    Le,
    /// `gt`
    Gt,
    /// `ge`
    Ge,
}

impl Comparison {
    fn holds(self, o: Option<Ordering>) -> bool {
        match (self, o) {
            (Comparison::Ne, o) => o != Some(Ordering::Equal),
            (_, None) => false,
            (Comparison::Eq, Some(o)) => o == Ordering::Equal,
            (Comparison::Lt, Some(o)) => o == Ordering::Less,
            (Comparison::Le, Some(o)) => o != Ordering::Greater,
            (Comparison::Gt, Some(o)) => o == Ordering::Greater,
            (Comparison::Ge, Some(o)) => o != Ordering::Less,
        }
    }

    fn is_equality(self) -> bool {
        matches!(self, Comparison::Eq | Comparison::Ne)
    }
}

fn incomparable(a: &AtomicValue, b: &AtomicValue, op: Comparison) -> XdmError {
    XdmError::new(
        "XPTY0004",
        format!(
            "{} and {} cannot be compared with {op:?}",
            a.type_annotation(),
            b.type_annotation()
        ),
    )
}

/// Compares two atomic values. `xs:untypedAtomic` is compared as
/// `xs:string`; strings use codepoint order. Dates and times without a
/// timezone take `implicit_timezone` (minutes east of UTC).
///
/// # Errors
/// `XPTY0004` if the types cannot be compared with `op`.
pub fn compare(
    a: &AtomicValue,
    b: &AtomicValue,
    op: Comparison,
    implicit_timezone: i16,
) -> XdmResult<bool> {
    let ordering = order(a, b, op, implicit_timezone)?;
    Ok(op.holds(ordering))
}

/// How two atomic values stand to each other under `lt` and `gt`: one
/// answer where [`compare`] would be asked twice, for sorting. `None` when
/// neither is less than the other and they are not equal, as with `NaN`.
/// Strings use codepoint order; dates and times without a timezone take
/// `implicit_timezone` (minutes east of UTC).
///
/// # Errors
/// `XPTY0004` if the types cannot be compared with `lt`.
pub fn ordering(
    a: &AtomicValue,
    b: &AtomicValue,
    implicit_timezone: i16,
) -> XdmResult<Option<Ordering>> {
    order(a, b, Comparison::Lt, implicit_timezone)
}

fn stringish(t: AtomicType) -> bool {
    matches!(
        t.primitive(),
        AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyUri
    )
}

fn order(a: &AtomicValue, b: &AtomicValue, op: Comparison, tz: i16) -> XdmResult<Option<Ordering>> {
    let (ta, tb) = (a.type_annotation(), b.type_annotation());
    if a.is_numeric() && b.is_numeric() {
        return Ok(numeric_order(a.payload(), b.payload()));
    }
    if stringish(ta) && stringish(tb) {
        return Ok(Some(
            a.as_str()
                .unwrap_or_default()
                .cmp(b.as_str().unwrap_or_default()),
        ));
    }
    match (a.payload(), b.payload()) {
        (Payload::Boolean(x), Payload::Boolean(y)) => Ok(Some(x.cmp(y))),
        (Payload::Duration(x), Payload::Duration(y)) => {
            if op.is_equality() {
                return Ok(Some(if x == y {
                    Ordering::Equal
                } else {
                    Ordering::Less
                }));
            }
            match (ta, tb) {
                (AtomicType::YearMonthDuration, AtomicType::YearMonthDuration) => {
                    Ok(Some(x.months().cmp(&y.months())))
                }
                (AtomicType::DayTimeDuration, AtomicType::DayTimeDuration) => Ok(Some(
                    (x.seconds(), x.nanos()).cmp(&(y.seconds(), y.nanos())),
                )),
                _ => Err(incomparable(a, b, op)),
            }
        }
        (Payload::DateTime(x), Payload::DateTime(y)) => {
            let (pa, pb) = (ta.primitive(), tb.primitive());
            if pa != pb {
                return Err(incomparable(a, b, op));
            }
            let ordered = matches!(
                pa,
                AtomicType::DateTime | AtomicType::Date | AtomicType::Time
            );
            if !op.is_equality() && !ordered {
                return Err(incomparable(a, b, op));
            }
            Ok(Some(x.instant(tz).cmp(&y.instant(tz))))
        }
        (Payload::Binary(x), Payload::Binary(y)) if ta.primitive() == tb.primitive() => {
            Ok(Some(x.cmp(y)))
        }
        (Payload::QName(x), Payload::QName(y))
            if op.is_equality() && ta.primitive() == tb.primitive() =>
        {
            Ok(Some(if x == y {
                Ordering::Equal
            } else {
                Ordering::Less
            }))
        }
        _ => Err(incomparable(a, b, op)),
    }
}

/// Numeric comparison with XPath type promotion: integers and decimals
/// compare exactly; with a float or double both sides are promoted.
fn numeric_order(a: &Payload, b: &Payload) -> Option<Ordering> {
    let exact = |p: &Payload| match p {
        Payload::Integer(i) => Some(urdr_xdm::Decimal::from(i.clone())),
        Payload::Decimal(d) => Some(d.clone()),
        _ => None,
    };
    if let (Some(x), Some(y)) = (exact(a), exact(b)) {
        return Some(x.cmp(&y));
    }
    let is_double = |p: &Payload| matches!(p, Payload::Double(_));
    if is_double(a) || is_double(b) {
        let (x, y) = (to_double(a)?, to_double(b)?);
        return x.partial_cmp(&y);
    }
    let (x, y) = (to_float(a)?, to_float(b)?);
    x.partial_cmp(&y)
}
