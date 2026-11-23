//! Functions on dates, times and durations (Functions and Operators 3.1,
//! sections 8.3, 9.4 to 9.6 and 15.3): the component functions such as
//! `fn:year-from-date`, the timezone adjustments, `fn:dateTime`, and the
//! current date, time and implicit timezone.

use urdr_xdm::{AtomicType, AtomicValue, DateTime, Decimal, Integer, Payload, Sequence};
use urdr_xdm::{XdmError, XdmResult};
use urdr_xsd_types::{NoPrefixes, cast};

use super::{Context, atomize, opt, type_error};
use crate::temporal::{self, NANOS_PER_SECOND};

pub(super) fn call(
    local: &str,
    args: &[Sequence],
    cx: &dyn Context,
) -> Option<XdmResult<Sequence>> {
    use AtomicType as T;
    let tz = cx.implicit_timezone();
    Some(match local {
        "current-dateTime" => cx
            .current_datetime()
            .map(|now| Sequence::one(datetime(T::DateTimeStamp, now))),
        "current-date" => cx
            .current_datetime()
            .map(|now| Sequence::one(datetime(T::Date, temporal::date_part(now)))),
        "current-time" => cx
            .current_datetime()
            .map(|now| Sequence::one(datetime(T::Time, temporal::time_part(now)))),
        "implicit-timezone" => temporal::day_time(minutes_nanos(tz)).map(Sequence::one),
        _ if args.is_empty() => return None,
        "years-from-duration" => duration_part(&args[0], |m, _, _| m / 12),
        "months-from-duration" => duration_part(&args[0], |m, _, _| m % 12),
        "days-from-duration" => duration_part(&args[0], |_, s, _| s / 86_400),
        "hours-from-duration" => duration_part(&args[0], |_, s, _| s % 86_400 / 3_600),
        "minutes-from-duration" => duration_part(&args[0], |_, s, _| s % 3_600 / 60),
        "seconds-from-duration" => opt_typed(&args[0], T::Duration).map(|v| {
            opt(v.map(|v| match v.payload() {
                Payload::Duration(d) => seconds(d.seconds() % 60, i64::from(d.nanos())),
                _ => AtomicValue::integer(0),
            }))
        }),
        "year-from-dateTime" => component(&args[0], T::DateTime, |v| int(v.year)),
        "month-from-dateTime" => component(&args[0], T::DateTime, |v| int(v.month)),
        "day-from-dateTime" => component(&args[0], T::DateTime, |v| int(v.day)),
        "hours-from-dateTime" => component(&args[0], T::DateTime, |v| int(v.hour)),
        "minutes-from-dateTime" => component(&args[0], T::DateTime, |v| int(v.minute)),
        "seconds-from-dateTime" => component(&args[0], T::DateTime, second_value),
        "timezone-from-dateTime" => timezone_of(&args[0], T::DateTime),
        "year-from-date" => component(&args[0], T::Date, |v| int(v.year)),
        "month-from-date" => component(&args[0], T::Date, |v| int(v.month)),
        "day-from-date" => component(&args[0], T::Date, |v| int(v.day)),
        "timezone-from-date" => timezone_of(&args[0], T::Date),
        "hours-from-time" => component(&args[0], T::Time, |v| int(v.hour)),
        "minutes-from-time" => component(&args[0], T::Time, |v| int(v.minute)),
        "seconds-from-time" => component(&args[0], T::Time, second_value),
        "timezone-from-time" => timezone_of(&args[0], T::Time),
        "adjust-dateTime-to-timezone" => adjust(args, T::DateTime, tz),
        "adjust-date-to-timezone" => adjust(args, T::Date, tz),
        "adjust-time-to-timezone" => adjust(args, T::Time, tz),
        "dateTime" if args.len() == 2 => combine(&args[0], &args[1]),
        _ => return None,
    })
}

/// The date and time `nanos` nanoseconds after 1970-01-01T00:00:00Z, as
/// local time in `timezone` (minutes east of UTC), with that timezone.
/// The evaluator uses this to turn the system clock into the value of
/// `fn:current-dateTime`.
///
/// # Errors
/// `FODT0001` for an instant outside the years an `i32` can hold.
pub fn datetime_from_unix_nanos(nanos: i128, timezone: i16) -> XdmResult<DateTime> {
    let epoch = i128::from(urdr_xdm::datetime::days_from_civil(1970, 1, 1));
    let local = epoch * 86_400 * NANOS_PER_SECOND + nanos + minutes_nanos(timezone);
    temporal::from_local_nanos(local, Some(timezone))
}

fn minutes_nanos(minutes: i16) -> i128 {
    i128::from(minutes) * 60 * NANOS_PER_SECOND
}

fn datetime(ty: AtomicType, v: DateTime) -> AtomicValue {
    // Every date/time type uses the DateTime payload.
    AtomicValue::new(ty, Payload::DateTime(v)).unwrap_or_else(|_| AtomicValue::integer(0))
}

fn int(n: impl Into<i64>) -> AtomicValue {
    AtomicValue::integer(n.into())
}

/// `whole + nanos / 10^9` as an `xs:decimal`.
fn seconds(whole: i64, nanos: i64) -> AtomicValue {
    let total = i128::from(whole) * NANOS_PER_SECOND + i128::from(nanos);
    let mantissa = Integer::from_bigint(num_bigint::BigInt::from(total));
    AtomicValue::decimal(Decimal::new(mantissa, 9))
}

fn second_value(v: &DateTime) -> AtomicValue {
    seconds(i64::from(v.second), i64::from(v.nanosecond))
}

/// An argument of type `ty?` after the function conversion rules: an
/// untyped value is cast to `ty`, a value of `ty` or a subtype passes,
/// anything else is a type error.
pub(super) fn opt_typed(seq: &Sequence, ty: AtomicType) -> XdmResult<Option<AtomicValue>> {
    let mut values = atomize(seq)?;
    if values.len() > 1 {
        return Err(type_error("an argument holds more than one item"));
    }
    let Some(v) = values.pop() else {
        return Ok(None);
    };
    let given = v.type_annotation();
    if given == AtomicType::UntypedAtomic {
        return cast(&v, ty, &NoPrefixes).map(Some);
    }
    if given.is_subtype_of(ty) {
        return Ok(Some(v));
    }
    Err(type_error(format!("expected {ty}, got {given}")))
}

fn opt_datetime(seq: &Sequence, ty: AtomicType) -> XdmResult<Option<DateTime>> {
    Ok(opt_typed(seq, ty)?.and_then(|v| match v.payload() {
        Payload::DateTime(d) => Some(*d),
        _ => None,
    }))
}

fn duration_part(seq: &Sequence, f: impl Fn(i64, i64, i32) -> i64) -> XdmResult<Sequence> {
    let v = opt_typed(seq, AtomicType::Duration)?;
    Ok(opt(v.and_then(|v| match v.payload() {
        Payload::Duration(d) => Some(int(f(d.months(), d.seconds(), d.nanos()))),
        _ => None,
    })))
}

fn component(
    seq: &Sequence,
    ty: AtomicType,
    f: impl Fn(&DateTime) -> AtomicValue,
) -> XdmResult<Sequence> {
    Ok(opt(opt_datetime(seq, ty)?.map(|v| f(&v))))
}

fn timezone_of(seq: &Sequence, ty: AtomicType) -> XdmResult<Sequence> {
    match opt_datetime(seq, ty)?.and_then(|v| v.timezone) {
        Some(tz) => temporal::day_time(minutes_nanos(tz)).map(Sequence::one),
        None => Ok(Sequence::empty()),
    }
}

/// A timezone given as an `xs:dayTimeDuration`, in minutes.
///
/// # Errors
/// `FODT0003` unless it is a whole number of minutes from -14 to +14 hours.
fn timezone_minutes(v: &AtomicValue) -> XdmResult<i16> {
    let invalid = || {
        XdmError::new(
            "FODT0003",
            format!("{} is not a valid timezone", urdr_xsd_types::to_string(v)),
        )
    };
    let Payload::Duration(d) = v.payload() else {
        return Err(invalid());
    };
    if d.nanos() != 0 || d.seconds() % 60 != 0 || d.seconds().abs() > 14 * 3_600 {
        return Err(invalid());
    }
    i16::try_from(d.seconds() / 60).map_err(|_| invalid())
}

/// `fn:adjust-dateTime-to-timezone` and its date and time variants.
fn adjust(args: &[Sequence], ty: AtomicType, implicit: i16) -> XdmResult<Sequence> {
    let Some(v) = opt_datetime(&args[0], ty)? else {
        return Ok(Sequence::empty());
    };
    let target = match args.get(1) {
        None => Some(implicit),
        Some(arg) => match opt_typed(arg, AtomicType::DayTimeDuration)? {
            None => None,
            Some(d) => Some(timezone_minutes(&d)?),
        },
    };
    let adjusted = match (v.timezone, target) {
        (_, None) => DateTime {
            timezone: None,
            ..v
        },
        (None, Some(t)) => DateTime {
            timezone: Some(t),
            ..v
        },
        (Some(from), Some(to)) => {
            let shift = minutes_nanos(to) - minutes_nanos(from);
            temporal::from_local_nanos(temporal::local_nanos(&v) + shift, Some(to))?
        }
    };
    let adjusted = match ty {
        AtomicType::Date => temporal::date_part(adjusted),
        AtomicType::Time => temporal::time_part(adjusted),
        _ => adjusted,
    };
    Ok(Sequence::one(datetime(ty, adjusted)))
}

/// `fn:dateTime($date, $time)`.
fn combine(date: &Sequence, time: &Sequence) -> XdmResult<Sequence> {
    let (Some(d), Some(t)) = (
        opt_datetime(date, AtomicType::Date)?,
        opt_datetime(time, AtomicType::Time)?,
    ) else {
        return Ok(Sequence::empty());
    };
    let timezone = match (d.timezone, t.timezone) {
        (Some(a), Some(b)) if a != b => {
            return Err(XdmError::new(
                "FORG0008",
                "the date and the time have different timezones",
            ));
        }
        (a, b) => a.or(b),
    };
    Ok(Sequence::one(datetime(
        AtomicType::DateTime,
        DateTime {
            hour: t.hour,
            minute: t.minute,
            second: t.second,
            nanosecond: t.nanosecond,
            timezone,
            ..d
        },
    )))
}
