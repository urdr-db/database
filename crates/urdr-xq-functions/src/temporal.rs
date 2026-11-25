//! Arithmetic on dates, times and durations (Functions and Operators 3.1,
//! sections 8.2 and 9.7): adding and subtracting durations, multiplying and
//! dividing them by numbers and by each other, adding durations to dates
//! and times, and subtracting dates and times from each other.
//!
//! [`crate::ops::arithmetic_with_timezone`] calls in here when an operand
//! is not a number.
//!
//! Durations are worked on as whole months (`xs:yearMonthDuration`) or as
//! nanoseconds (`xs:dayTimeDuration`). Dates and times are turned into a
//! count of nanoseconds since 0000-03-01 in their own local time, moved,
//! and turned back, so the timezone stays as it was.

use num_bigint::BigInt;
use urdr_xdm::datetime::{civil_from_days, days_from_civil};
use urdr_xdm::{AtomicType, AtomicValue, DateTime, Decimal, Duration, Integer, Payload};
use urdr_xdm::{XdmError, XdmResult};
use urdr_xsd_types::{days_in_month, parse_decimal};

use crate::ops::{ArithOp, decimal_div};

pub(crate) const NANOS_PER_SECOND: i128 = 1_000_000_000;
const NANOS_PER_DAY: i128 = 86_400 * NANOS_PER_SECOND;

/// An operand, sorted by what arithmetic it allows.
#[derive(Clone, Copy)]
enum Operand {
    /// `xs:yearMonthDuration`, in months.
    YearMonth(i64),
    /// `xs:dayTimeDuration`, in nanoseconds.
    DayTime(i128),
    /// `xs:dateTime` (or `xs:dateTimeStamp`).
    DateTime(DateTime),
    /// `xs:date`.
    Date(DateTime),
    /// `xs:time`.
    Time(DateTime),
    /// A number, promoted to `xs:double`.
    Number(f64),
    /// Anything else, including `xs:duration` itself.
    Other,
}

impl Operand {
    fn of(v: &AtomicValue) -> Operand {
        let ty = v.type_annotation();
        match v.payload() {
            Payload::Duration(d) if ty.is_subtype_of(AtomicType::YearMonthDuration) => {
                Operand::YearMonth(d.months())
            }
            Payload::Duration(d) if ty.is_subtype_of(AtomicType::DayTimeDuration) => {
                Operand::DayTime(duration_nanos(d))
            }
            Payload::DateTime(dt) => match ty.primitive() {
                AtomicType::DateTime => Operand::DateTime(*dt),
                AtomicType::Date => Operand::Date(*dt),
                AtomicType::Time => Operand::Time(*dt),
                _ => Operand::Other,
            },
            Payload::Double(d) => Operand::Number(*d),
            Payload::Float(f) => Operand::Number(f64::from(*f)),
            Payload::Integer(_) | Payload::Decimal(_) => {
                Operand::Number(urdr_xsd_types::to_string(v).parse().unwrap_or(f64::NAN))
            }
            _ => Operand::Other,
        }
    }
}

/// Whether `v` is a date, time or duration value.
pub(crate) fn is_temporal(v: &AtomicValue) -> bool {
    matches!(v.payload(), Payload::Duration(_) | Payload::DateTime(_))
}

/// The length of a day-time duration in nanoseconds.
pub(crate) fn duration_nanos(d: &Duration) -> i128 {
    i128::from(d.seconds()) * NANOS_PER_SECOND + i128::from(d.nanos())
}

fn type_error(op: ArithOp, a: &AtomicValue, b: &AtomicValue) -> XdmError {
    XdmError::new(
        "XPTY0004",
        format!(
            "'{}' is not defined for {} and {}",
            op.symbol(),
            a.type_annotation(),
            b.type_annotation()
        ),
    )
}

fn duration_overflow() -> XdmError {
    XdmError::new("FODT0002", "the duration is too long")
}

fn datetime_overflow() -> XdmError {
    XdmError::new("FODT0001", "the date is out of range")
}

/// `year` if a date can have it ([`DateTime::MAX_YEAR`]).
fn in_range(year: impl TryInto<i64>) -> XdmResult<i64> {
    year.try_into()
        .ok()
        .filter(|y: &i64| y.abs() <= DateTime::MAX_YEAR)
        .ok_or_else(datetime_overflow)
}

/// An `xs:dayTimeDuration` of `nanos` nanoseconds.
pub(crate) fn day_time(nanos: i128) -> XdmResult<AtomicValue> {
    let seconds = i64::try_from(nanos / NANOS_PER_SECOND).map_err(|_| duration_overflow())?;
    // The remainder is below one second in magnitude, so it fits.
    let rest = i64::try_from(nanos % NANOS_PER_SECOND).map_err(|_| duration_overflow())?;
    let d = Duration::new(0, seconds, rest).ok_or_else(duration_overflow)?;
    AtomicValue::new(AtomicType::DayTimeDuration, Payload::Duration(d))
}

/// An `xs:yearMonthDuration` of `months` months.
fn year_month(months: i128) -> XdmResult<AtomicValue> {
    let months = i64::try_from(months).map_err(|_| duration_overflow())?;
    let d = Duration::new(months, 0, 0).ok_or_else(duration_overflow)?;
    AtomicValue::new(AtomicType::YearMonthDuration, Payload::Duration(d))
}

fn date_value(ty: AtomicType, v: DateTime) -> XdmResult<AtomicValue> {
    AtomicValue::new(ty, Payload::DateTime(v))
}

/// `a op b` where at least one operand is a date, time or duration and
/// numeric promotion has already turned untyped values into doubles.
///
/// # Errors
/// `XPTY0004` for operand types the operator does not accept, `FODT0001`
/// and `FODT0002` for results out of range, `FOCA0005` for a NaN factor,
/// and `FOAR0001` for dividing by a zero-length duration.
pub(crate) fn arithmetic(
    op: ArithOp,
    a: &AtomicValue,
    b: &AtomicValue,
    implicit_timezone: i16,
) -> XdmResult<AtomicValue> {
    use Operand as O;
    let (x, y) = (Operand::of(a), Operand::of(b));
    match (op, x, y) {
        // Durations with durations.
        (ArithOp::Add, O::YearMonth(m), O::YearMonth(n)) => {
            year_month(i128::from(m) + i128::from(n))
        }
        (ArithOp::Sub, O::YearMonth(m), O::YearMonth(n)) => {
            year_month(i128::from(m) - i128::from(n))
        }
        (ArithOp::Add, O::DayTime(m), O::DayTime(n)) => day_time(m + n),
        (ArithOp::Sub, O::DayTime(m), O::DayTime(n)) => day_time(m - n),
        (ArithOp::Div, O::YearMonth(m), O::YearMonth(n)) => ratio(i128::from(m), i128::from(n)),
        (ArithOp::Div, O::DayTime(m), O::DayTime(n)) => ratio(m, n),
        // Durations with numbers.
        (ArithOp::Mul, O::YearMonth(m), O::Number(f))
        | (ArithOp::Mul, O::Number(f), O::YearMonth(m)) => {
            year_month(scale_months(m, factor(f)?, false)?)
        }
        (ArithOp::Div, O::YearMonth(m), O::Number(f)) => {
            year_month(scale_months(m, divisor(f)?, true)?)
        }
        (ArithOp::Mul, O::DayTime(n), O::Number(f))
        | (ArithOp::Mul, O::Number(f), O::DayTime(n)) => {
            day_time(scale_nanos(n, factor(f)?, false)?)
        }
        (ArithOp::Div, O::DayTime(n), O::Number(f)) => day_time(scale_nanos(n, divisor(f)?, true)?),
        // Dates and times with durations.
        (ArithOp::Add, O::DateTime(v), O::YearMonth(m))
        | (ArithOp::Add, O::YearMonth(m), O::DateTime(v)) => {
            date_value(AtomicType::DateTime, add_months(v, i128::from(m))?)
        }
        (ArithOp::Sub, O::DateTime(v), O::YearMonth(m)) => {
            date_value(AtomicType::DateTime, add_months(v, -i128::from(m))?)
        }
        (ArithOp::Add, O::Date(v), O::YearMonth(m))
        | (ArithOp::Add, O::YearMonth(m), O::Date(v)) => {
            date_value(AtomicType::Date, add_months(v, i128::from(m))?)
        }
        (ArithOp::Sub, O::Date(v), O::YearMonth(m)) => {
            date_value(AtomicType::Date, add_months(v, -i128::from(m))?)
        }
        (ArithOp::Add, O::DateTime(v), O::DayTime(n))
        | (ArithOp::Add, O::DayTime(n), O::DateTime(v)) => {
            date_value(AtomicType::DateTime, add_nanos(v, n)?)
        }
        (ArithOp::Sub, O::DateTime(v), O::DayTime(n)) => {
            date_value(AtomicType::DateTime, add_nanos(v, -n)?)
        }
        (ArithOp::Add, O::Date(v), O::DayTime(n)) | (ArithOp::Add, O::DayTime(n), O::Date(v)) => {
            date_value(AtomicType::Date, date_part(add_nanos(v, n)?))
        }
        (ArithOp::Sub, O::Date(v), O::DayTime(n)) => {
            date_value(AtomicType::Date, date_part(add_nanos(v, -n)?))
        }
        (ArithOp::Add, O::Time(v), O::DayTime(n)) | (ArithOp::Add, O::DayTime(n), O::Time(v)) => {
            date_value(AtomicType::Time, time_part(add_nanos(v, n)?))
        }
        (ArithOp::Sub, O::Time(v), O::DayTime(n)) => {
            date_value(AtomicType::Time, time_part(add_nanos(v, -n)?))
        }
        // Dates and times with each other.
        (ArithOp::Sub, O::DateTime(v), O::DateTime(w))
        | (ArithOp::Sub, O::Date(v), O::Date(w))
        | (ArithOp::Sub, O::Time(v), O::Time(w)) => {
            day_time(instant_nanos(&v, implicit_timezone) - instant_nanos(&w, implicit_timezone))
        }
        _ => Err(type_error(op, a, b)),
    }
}

/// Nanoseconds since 0000-03-01T00:00:00Z, with `default_tz` for a value
/// without a timezone.
pub(crate) fn instant_nanos(v: &DateTime, default_tz: i16) -> i128 {
    let (secs, nanos) = v.instant(default_tz);
    i128::from(secs) * NANOS_PER_SECOND + i128::from(nanos)
}

/// Nanoseconds since 0000-03-01T00:00:00 in the value's own local time.
pub(crate) fn local_nanos(v: &DateTime) -> i128 {
    let days = days_from_civil(v.year, v.month, v.day);
    let secs = i128::from(v.hour) * 3_600 + i128::from(v.minute) * 60 + i128::from(v.second);
    i128::from(days) * NANOS_PER_DAY + secs * NANOS_PER_SECOND + i128::from(v.nanosecond)
}

/// The value `nanos` local nanoseconds after 0000-03-01T00:00:00, with
/// timezone `timezone`.
pub(crate) fn from_local_nanos(nanos: i128, timezone: Option<i16>) -> XdmResult<DateTime> {
    let days = i64::try_from(nanos.div_euclid(NANOS_PER_DAY)).map_err(|_| datetime_overflow())?;
    let rest = nanos.rem_euclid(NANOS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let secs = rest / NANOS_PER_SECOND;
    // Each field is in range by construction: rest is below one day.
    let field = |n: i128| u8::try_from(n).map_err(|_| datetime_overflow());
    Ok(DateTime {
        year: in_range(year)?,
        month,
        day,
        hour: field(secs / 3_600)?,
        minute: field(secs / 60 % 60)?,
        second: field(secs % 60)?,
        nanosecond: u32::try_from(rest % NANOS_PER_SECOND).map_err(|_| datetime_overflow())?,
        timezone,
    })
}

/// `v` moved by `nanos` nanoseconds of local time.
fn add_nanos(v: DateTime, nanos: i128) -> XdmResult<DateTime> {
    from_local_nanos(local_nanos(&v) + nanos, v.timezone)
}

/// `v` moved by `months` months; a day past the end of the new month
/// becomes its last day (`2000-03-31` plus one month is `2000-04-30`).
fn add_months(v: DateTime, months: i128) -> XdmResult<DateTime> {
    let total = i128::from(v.year) * 12 + i128::from(v.month) - 1 + months;
    let year = in_range(total.div_euclid(12))?;
    // rem_euclid(12) + 1 is in 1..=12.
    let month = u8::try_from(total.rem_euclid(12) + 1).map_err(|_| datetime_overflow())?;
    let day = v.day.min(days_in_month(year, month));
    Ok(DateTime {
        year,
        month,
        day,
        ..v
    })
}

/// The date of `v`, with the time fields at midnight.
pub(crate) fn date_part(v: DateTime) -> DateTime {
    DateTime {
        hour: 0,
        minute: 0,
        second: 0,
        nanosecond: 0,
        ..v
    }
}

/// The time of `v`, on the reference date.
pub(crate) fn time_part(v: DateTime) -> DateTime {
    DateTime {
        year: DateTime::REFERENCE.year,
        month: DateTime::REFERENCE.month,
        day: DateTime::REFERENCE.day,
        ..v
    }
}

/// `m / n` as an `xs:decimal`, for dividing one duration by another.
fn ratio(m: i128, n: i128) -> XdmResult<AtomicValue> {
    let d = |v: i128| Decimal::from(Integer::from_bigint(BigInt::from(v)));
    if n == 0 {
        return Err(XdmError::new(
            "FOAR0001",
            "division by a zero-length duration",
        ));
    }
    Ok(AtomicValue::decimal(decimal_div(&d(m), &d(n))?))
}

/// The decimal a finite double stands for: the shortest decimal that
/// reads back as the same double, so `2.3` is 2.3 and not the binary
/// value just below it.
fn shortest_decimal(f: f64) -> Option<Decimal> {
    parse_decimal(&format!("{f}"))
}

/// A factor to multiply a duration by, as a decimal.
fn factor(f: f64) -> XdmResult<Decimal> {
    if f.is_nan() {
        return Err(XdmError::new(
            "FOCA0005",
            "a duration cannot be multiplied by NaN",
        ));
    }
    if f.is_infinite() {
        return Err(duration_overflow());
    }
    shortest_decimal(f).ok_or_else(duration_overflow)
}

/// A divisor to divide a duration by, as an exact decimal; `None` for an
/// infinite divisor, which gives a zero-length duration.
fn divisor(f: f64) -> XdmResult<Option<Decimal>> {
    if f.is_nan() {
        return Err(XdmError::new(
            "FOCA0005",
            "a duration cannot be divided by NaN",
        ));
    }
    if f == 0.0 {
        return Err(XdmError::new(
            "FODT0002",
            "a duration cannot be divided by zero",
        ));
    }
    if f.is_infinite() {
        return Ok(None);
    }
    Ok(shortest_decimal(f))
}

/// `value * d` (or `value / d` when `divide`), rounded to the nearest whole
/// unit with halves rounded up, as `fn:round` does.
fn scale(value: i128, d: &Decimal, divide: bool) -> XdmResult<i128> {
    let mantissa = d.mantissa().to_bigint();
    let power = num_traits::pow(BigInt::from(10u8), d.scale() as usize);
    let (num, den) = if divide {
        (BigInt::from(value) * power, mantissa)
    } else {
        (BigInt::from(value) * mantissa, power)
    };
    let (num, den) = if den < BigInt::from(0) {
        (-num, -den)
    } else {
        (num, den)
    };
    // floor((2 * num + den) / (2 * den)) rounds half up.
    let n = BigInt::from(2) * num + &den;
    let d2 = BigInt::from(2) * den;
    let mut q = &n / &d2;
    if (&n % &d2) != BigInt::from(0) && n < BigInt::from(0) {
        q -= 1;
    }
    i128::try_from(q).map_err(|_| duration_overflow())
}

fn scale_months(months: i64, d: impl Into<Option<Decimal>>, divide: bool) -> XdmResult<i128> {
    match d.into() {
        Some(d) => scale(i128::from(months), &d, divide),
        None => Ok(0),
    }
}

fn scale_nanos(nanos: i128, d: impl Into<Option<Decimal>>, divide: bool) -> XdmResult<i128> {
    match d.into() {
        Some(d) => scale(nanos, &d, divide),
        None => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use urdr_xsd_types::{NoPrefixes, parse, to_string};

    fn v(ty: AtomicType, s: &str) -> AtomicValue {
        parse(ty, s, &NoPrefixes).expect("valid literal")
    }

    fn run(op: ArithOp, a: &AtomicValue, b: &AtomicValue) -> String {
        match arithmetic(op, a, b, 0) {
            Ok(r) => format!("{} {}", r.type_annotation(), to_string(&r)),
            Err(e) => e.code().to_string(),
        }
    }

    #[test]
    fn months_clamp_to_month_end() {
        let d = v(AtomicType::Date, "2000-03-31");
        let m = v(AtomicType::YearMonthDuration, "P1M");
        assert_eq!(run(ArithOp::Add, &d, &m), "xs:date 2000-04-30");
        let leap = v(AtomicType::DateTime, "2000-02-29T12:00:00Z");
        let y = v(AtomicType::YearMonthDuration, "P1Y");
        assert_eq!(
            run(ArithOp::Add, &leap, &y),
            "xs:dateTime 2001-02-28T12:00:00Z"
        );
        assert_eq!(run(ArithOp::Sub, &d, &m), "xs:date 2000-02-29");
    }

    #[test]
    fn years_past_four_billion_stay_in_range() {
        let d = v(AtomicType::DateTime, "2008-05-12T12:59:00");
        let y = v(AtomicType::YearMonthDuration, "P4026720960Y");
        assert_eq!(
            run(ArithOp::Add, &d, &y),
            "xs:dateTime 4026722968-05-12T12:59:00"
        );
        let far = v(AtomicType::YearMonthDuration, "P99999999999Y");
        assert_eq!(run(ArithOp::Add, &d, &far), "FODT0001");
        let day = v(AtomicType::DayTimeDuration, "P1D");
        let last = v(AtomicType::Date, "99999999999-12-31");
        assert_eq!(run(ArithOp::Add, &last, &day), "FODT0001");
    }

    #[test]
    fn day_time_moves_dates_and_wraps_times() {
        let t = v(AtomicType::Time, "23:30:00+01:00");
        let h = v(AtomicType::DayTimeDuration, "PT1H");
        assert_eq!(run(ArithOp::Add, &t, &h), "xs:time 00:30:00+01:00");
        let d = v(AtomicType::Date, "2000-01-01");
        assert_eq!(run(ArithOp::Sub, &d, &h), "xs:date 1999-12-31");
        assert_eq!(run(ArithOp::Add, &h, &d), "xs:date 2000-01-01");
    }

    #[test]
    fn subtracting_instants() {
        let a = v(AtomicType::DateTime, "2000-10-30T06:12:00-05:00");
        let b = v(AtomicType::DateTime, "1999-11-28T09:00:00Z");
        assert_eq!(run(ArithOp::Sub, &a, &b), "xs:dayTimeDuration P337DT2H12M");
        let t = v(AtomicType::Time, "11:12:00Z");
        let u = v(AtomicType::Time, "04:00:00-05:00");
        assert_eq!(run(ArithOp::Sub, &t, &u), "xs:dayTimeDuration PT2H12M");
    }

    #[test]
    fn scaling_durations() {
        let ym = v(AtomicType::YearMonthDuration, "P2Y11M");
        assert_eq!(
            run(ArithOp::Mul, &ym, &AtomicValue::double(2.3)),
            "xs:yearMonthDuration P6Y9M"
        );
        assert_eq!(
            run(ArithOp::Div, &ym, &AtomicValue::double(1.5)),
            "xs:yearMonthDuration P1Y11M"
        );
        let dt = v(AtomicType::DayTimeDuration, "PT2H10M");
        assert_eq!(
            run(ArithOp::Mul, &AtomicValue::double(2.1), &dt),
            "xs:dayTimeDuration PT4H33M"
        );
        assert_eq!(
            run(ArithOp::Div, &dt, &AtomicValue::double(0.0)),
            "FODT0002"
        );
        assert_eq!(
            run(ArithOp::Mul, &dt, &AtomicValue::double(f64::NAN)),
            "FOCA0005"
        );
        let a = v(AtomicType::DayTimeDuration, "P2DT53M11S");
        let b = v(AtomicType::DayTimeDuration, "P1DT10H");
        assert_eq!(run(ArithOp::Div, &a, &b), "xs:decimal 1.437834967320261437");
        let c = v(AtomicType::YearMonthDuration, "P3Y4M");
        let d = v(AtomicType::YearMonthDuration, "-P1Y4M");
        assert_eq!(run(ArithOp::Div, &c, &d), "xs:decimal -2.5");
    }

    #[test]
    fn mixed_types_are_rejected() {
        let d = v(AtomicType::Duration, "P1D");
        let t = v(AtomicType::Time, "10:00:00");
        let ym = v(AtomicType::YearMonthDuration, "P1M");
        assert_eq!(run(ArithOp::Add, &d, &d), "XPTY0004");
        assert_eq!(run(ArithOp::Add, &t, &ym), "XPTY0004");
        assert_eq!(run(ArithOp::Add, &t, &t), "XPTY0004");
        assert_eq!(run(ArithOp::Mod, &ym, &ym), "XPTY0004");
    }
}
