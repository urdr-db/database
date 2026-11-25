//! Casting between built-in atomic types (Functions and Operators 3.1,
//! section 19).

use num_bigint::BigInt;
use urdr_xdm::{AtomicType, AtomicValue, DateTime, Decimal, Duration, Integer, Payload};

use crate::canonical::to_string;
use crate::lexical::{PrefixResolver, parse, parse_integer};
use crate::{XdmError, XdmResult, facets};

fn not_allowed(from: AtomicType, to: AtomicType) -> XdmError {
    XdmError::new("XPTY0004", format!("{from} cannot be cast to {to}"))
}

/// Casts `value` to `target`. QNames cast from strings are resolved with
/// `prefixes`.
///
/// # Errors
/// `XPTY0004` if the cast is not allowed between the types, `FORG0001`
/// if the value does not fit the target, `FOCA0002` for NaN or infinity
/// to a decimal or integer, `XPST0080` for an abstract target, and the
/// errors of [`parse`] for casts from strings.
pub fn cast(
    value: &AtomicValue,
    target: AtomicType,
    prefixes: &dyn PrefixResolver,
) -> XdmResult<AtomicValue> {
    let source = value.type_annotation();
    if matches!(target, AtomicType::AnyAtomicType | AtomicType::Notation) {
        return Err(XdmError::new(
            "XPST0080",
            format!("cannot cast to the abstract type {target}"),
        ));
    }
    if source == target {
        return Ok(value.clone());
    }
    let sp = source.primitive();
    let tp = target.primitive();
    if matches!(sp, AtomicType::String | AtomicType::UntypedAtomic) {
        let s = value.as_str().unwrap_or_default();
        return parse(target, s, prefixes);
    }
    if matches!(tp, AtomicType::String | AtomicType::UntypedAtomic) {
        let s = to_string(value);
        return parse(target, &s, prefixes);
    }
    let payload = match (value.payload(), tp) {
        // Numbers and booleans.
        (p, AtomicType::Double) => {
            Payload::Double(to_double(p).ok_or_else(|| not_allowed(source, target))?)
        }
        (p, AtomicType::Float) => {
            Payload::Float(to_float(p).ok_or_else(|| not_allowed(source, target))?)
        }
        (p, AtomicType::Decimal) if target.is_subtype_of(AtomicType::Integer) => {
            let i = to_integer(p, source, target)?;
            facets::check_integer(target, &i, &i.to_string())?;
            Payload::Integer(i)
        }
        (p, AtomicType::Decimal) => Payload::Decimal(to_decimal(p, source, target)?),
        (p, AtomicType::Boolean) => Payload::Boolean(match p {
            Payload::Boolean(b) => *b,
            Payload::Integer(i) => !i.is_zero(),
            Payload::Decimal(d) => d.signum() != 0,
            Payload::Float(f) => !(*f == 0.0 || f.is_nan()),
            Payload::Double(d) => !(*d == 0.0 || d.is_nan()),
            _ => return Err(not_allowed(source, target)),
        }),
        // Durations.
        (Payload::Duration(d), AtomicType::Duration) => Payload::Duration(match target {
            AtomicType::YearMonthDuration => {
                Duration::new(d.months(), 0, 0).unwrap_or(Duration::ZERO)
            }
            AtomicType::DayTimeDuration => {
                Duration::new(0, d.seconds(), i64::from(d.nanos())).unwrap_or(Duration::ZERO)
            }
            _ => *d,
        }),
        // Dates and times.
        (Payload::DateTime(v), _) if tp.payload_kind() == urdr_xdm::PayloadKind::DateTime => {
            Payload::DateTime(
                convert_datetime(*v, sp, target).ok_or_else(|| not_allowed(source, target))?,
            )
        }
        (Payload::Binary(b), AtomicType::HexBinary | AtomicType::Base64Binary)
            if matches!(sp, AtomicType::HexBinary | AtomicType::Base64Binary) =>
        {
            Payload::Binary(b.clone())
        }
        (Payload::String(s), AtomicType::AnyUri) => Payload::String(s.clone()),
        // A NOTATION casts to xs:QName (Functions and Operators 3.1,
        // section 19.1.2); casts to NOTATION types need a schema type.
        (Payload::QName(q), AtomicType::QName)
            if matches!(sp, AtomicType::QName | AtomicType::Notation) =>
        {
            Payload::QName(q.clone())
        }
        _ => return Err(not_allowed(source, target)),
    };
    let result = AtomicValue::new(target, payload).map_err(|_| not_allowed(source, target))?;
    if target == AtomicType::DateTimeStamp {
        if let Payload::DateTime(v) = result.payload() {
            if v.timezone.is_none() {
                return Err(XdmError::new(
                    "FORG0001",
                    "an xs:dateTimeStamp needs a timezone",
                ));
            }
        }
    }
    Ok(result)
}

/// Whether [`cast`] would succeed.
#[must_use]
pub fn castable(value: &AtomicValue, target: AtomicType, prefixes: &dyn PrefixResolver) -> bool {
    cast(value, target, prefixes).is_ok()
}

pub(crate) fn to_double(p: &Payload) -> Option<f64> {
    Some(match p {
        Payload::Double(d) => *d,
        Payload::Float(f) => f64::from(*f),
        Payload::Decimal(d) => d.to_string().parse().ok()?,
        Payload::Integer(i) => i.to_string().parse().ok()?,
        Payload::Boolean(b) => f64::from(u8::from(*b)),
        _ => return None,
    })
}

pub(crate) fn to_float(p: &Payload) -> Option<f32> {
    Some(match p {
        Payload::Float(f) => *f,
        #[allow(clippy::cast_possible_truncation)]
        Payload::Double(d) => *d as f32,
        Payload::Decimal(d) => d.to_string().parse().ok()?,
        Payload::Integer(i) => i.to_string().parse().ok()?,
        Payload::Boolean(b) => f32::from(u8::from(*b)),
        _ => return None,
    })
}

fn nan_error(target: AtomicType) -> XdmError {
    XdmError::new(
        "FOCA0002",
        format!("NaN or infinity cannot be cast to {target}"),
    )
}

fn to_decimal(p: &Payload, source: AtomicType, target: AtomicType) -> XdmResult<Decimal> {
    match p {
        Payload::Decimal(d) => Ok(d.clone()),
        Payload::Integer(i) => Ok(Decimal::from(i.clone())),
        Payload::Boolean(b) => Ok(Decimal::from(i64::from(*b))),
        // The exact value of the binary number: decimals keep every
        // digit, so nothing is lost (F&O 3.1, section 19.1.2.3).
        Payload::Double(d) => Decimal::from_f64_exact(*d).ok_or_else(|| nan_error(target)),
        Payload::Float(f) => {
            Decimal::from_f64_exact(f64::from(*f)).ok_or_else(|| nan_error(target))
        }
        _ => Err(not_allowed(source, target)),
    }
}

fn to_integer(p: &Payload, source: AtomicType, target: AtomicType) -> XdmResult<Integer> {
    let truncate = |d: &Decimal| -> Integer {
        if d.is_integer() {
            return d.mantissa().clone();
        }
        let ten = num_traits::pow(BigInt::from(10u8), d.scale() as usize);
        Integer::from_bigint(d.mantissa().to_bigint() / ten)
    };
    match p {
        Payload::Integer(i) => Ok(i.clone()),
        Payload::Decimal(d) => Ok(truncate(d)),
        Payload::Boolean(b) => Ok(Integer::from(i64::from(*b))),
        Payload::Double(d) if d.is_finite() => {
            parse_integer(&format!("{:.0}", d.trunc())).ok_or_else(|| nan_error(target))
        }
        Payload::Float(f) if f.is_finite() => {
            parse_integer(&format!("{:.0}", f.trunc())).ok_or_else(|| nan_error(target))
        }
        Payload::Double(_) | Payload::Float(_) => Err(nan_error(target)),
        _ => Err(not_allowed(source, target)),
    }
}

/// Date/time conversions: `dateTime` and `date` to their parts, `date`
/// to `dateTime`. Other pairs are not allowed.
fn convert_datetime(v: DateTime, from: AtomicType, to: AtomicType) -> Option<DateTime> {
    let base = DateTime {
        timezone: v.timezone,
        ..DateTime::REFERENCE
    };
    let date_like = matches!(from, AtomicType::DateTime | AtomicType::Date);
    Some(match to {
        AtomicType::DateTime | AtomicType::DateTimeStamp if date_like => {
            if from == AtomicType::Date {
                DateTime {
                    hour: 0,
                    minute: 0,
                    second: 0,
                    nanosecond: 0,
                    ..v
                }
            } else {
                v
            }
        }
        AtomicType::Date if date_like => DateTime {
            hour: 0,
            minute: 0,
            second: 0,
            nanosecond: 0,
            ..v
        },
        AtomicType::Time if from == AtomicType::DateTime => DateTime {
            hour: v.hour,
            minute: v.minute,
            second: v.second,
            nanosecond: v.nanosecond,
            ..base
        },
        AtomicType::GYearMonth if date_like => DateTime {
            year: v.year,
            month: v.month,
            day: 1,
            ..base
        },
        AtomicType::GYear if date_like => DateTime {
            year: v.year,
            month: 1,
            day: 1,
            ..base
        },
        AtomicType::GMonthDay if date_like => DateTime {
            month: v.month,
            day: v.day,
            ..base
        },
        AtomicType::GDay if date_like => DateTime { day: v.day, ..base },
        AtomicType::GMonth if date_like => DateTime {
            month: v.month,
            ..base
        },
        _ if from == to => v,
        _ => return None,
    })
}
