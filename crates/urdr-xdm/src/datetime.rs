//! Date, time and duration values.
//!
//! One [`DateTime`] structure carries every date/time type (`xs:dateTime`,
//! `xs:date`, `xs:time`, `xs:gYear` and the other Gregorian types). The atomic
//! value's type annotation says which fields are meaningful; fields a type does
//! not carry hold the reference values of the XPath comparison rules
//! (year 1972, month 12, day 31, time 00:00:00), so values of the same type can be
//! compared field by field. Lexical parsing and validation live in `urdr-xsd-types`.

use std::fmt;

/// Nanoseconds per second.
const NANOS_PER_SECOND: i64 = 1_000_000_000;

/// A date/time value with an optional timezone.
///
/// Fractional seconds are kept to nanosecond precision, which XPath allows as an
/// implementation-defined limit (the minimum is milliseconds).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct DateTime {
    /// Year; negative for years BCE (XSD 1.1 has a year zero, meaning 1 BCE).
    /// Within `-MAX_YEAR..=MAX_YEAR`.
    pub year: i64,
    /// Month, 1 to 12.
    pub month: u8,
    /// Day of the month, 1 to 31.
    pub day: u8,
    /// Hour, 0 to 23.
    pub hour: u8,
    /// Minute, 0 to 59.
    pub minute: u8,
    /// Whole seconds, 0 to 59.
    pub second: u8,
    /// Fraction of the second in nanoseconds, 0 to 999 999 999.
    pub nanosecond: u32,
    /// Timezone offset from UTC in minutes (-840 to 840), or `None` when absent.
    pub timezone: Option<i16>,
}

impl DateTime {
    /// The largest year a value can have, and the negative of the
    /// smallest: 2^32 - 1, which keeps [`instant`](Self::instant)'s
    /// seconds well inside an `i64`. XSD asks for at least four digits;
    /// the XSLT 3.0 tests assume years past 2^32 are not supported.
    pub const MAX_YEAR: i64 = 4_294_967_295;

    /// The XPath reference value, `1972-12-31T00:00:00` without a timezone.
    pub const REFERENCE: DateTime = DateTime {
        year: 1972,
        month: 12,
        day: 31,
        hour: 0,
        minute: 0,
        second: 0,
        nanosecond: 0,
        timezone: None,
    };

    /// Seconds since 0000-03-01T00:00:00Z in the proleptic Gregorian calendar,
    /// adjusted to UTC with the value's own timezone (or with `default_tz`
    /// minutes when it has none), plus the nanosecond fraction.
    ///
    /// Two values with timezones denote the same instant exactly when their
    /// results are equal.
    pub fn instant(&self, default_tz: i16) -> (i64, u32) {
        let days = days_from_civil(self.year, self.month, self.day);
        let tz = i64::from(self.timezone.unwrap_or(default_tz));
        let secs = days * 86_400
            + i64::from(self.hour) * 3_600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
            - tz * 60;
        (secs, self.nanosecond)
    }
}

/// Days from 0000-03-01 to the given proleptic Gregorian date, using Howard
/// Hinnant's `days_from_civil` algorithm. Works for any year within
/// [`DateTime::MAX_YEAR`].
#[must_use]
pub fn days_from_civil(year: i64, month: u8, day: u8) -> i64 {
    let m = i64::from(month);
    let y = if m <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe
}

/// The proleptic Gregorian date (year, month, day) `days` days after
/// 0000-03-01: the inverse of [`days_from_civil`].
#[must_use]
pub fn civil_from_days(days: i64) -> (i64, u8, u8) {
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    // The ranges above keep month in 1..=12 and day in 1..=31.
    (year, month as u8, day as u8)
}

impl fmt::Debug for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )?;
        if self.nanosecond != 0 {
            write!(f, ".{:09}", self.nanosecond)?;
        }
        match self.timezone {
            None => Ok(()),
            Some(0) => f.write_str("Z"),
            Some(tz) => {
                let sign = if tz < 0 { '-' } else { '+' };
                let tz = tz.unsigned_abs();
                write!(f, "{sign}{:02}:{:02}", tz / 60, tz % 60)
            }
        }
    }
}

/// A duration: a number of months and a number of seconds, both with the same sign.
///
/// `xs:yearMonthDuration` uses only months and `xs:dayTimeDuration` only seconds;
/// `xs:duration` may use both. The value is normalized so that the nanosecond
/// part has the same sign as the seconds and is below one second in magnitude.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Duration {
    months: i64,
    seconds: i64,
    nanos: i32,
}

impl Duration {
    /// The zero-length duration.
    pub const ZERO: Duration = Duration {
        months: 0,
        seconds: 0,
        nanos: 0,
    };

    /// Creates a duration from months, seconds and nanoseconds. Nanoseconds are
    /// carried into seconds first. Returns `None` if the months and the resulting
    /// seconds have different signs, or the seconds overflow an `i64`.
    pub fn new(months: i64, seconds: i64, nanos: i64) -> Option<Duration> {
        let total = i128::from(seconds) * i128::from(NANOS_PER_SECOND) + i128::from(nanos);
        let seconds = i64::try_from(total / i128::from(NANOS_PER_SECOND)).ok()?;
        let nanos = (total % i128::from(NANOS_PER_SECOND)) as i32;
        let signs = [months.signum(), seconds.signum(), i64::from(nanos.signum())];
        if signs.contains(&1) && signs.contains(&-1) {
            return None;
        }
        Some(Duration {
            months,
            seconds,
            nanos,
        })
    }

    /// The month component.
    pub fn months(&self) -> i64 {
        self.months
    }

    /// The whole-second component.
    pub fn seconds(&self) -> i64 {
        self.seconds
    }

    /// The nanosecond component, with the same sign as the seconds.
    pub fn nanos(&self) -> i32 {
        self.nanos
    }

    /// Returns `true` if the duration is negative.
    pub fn is_negative(&self) -> bool {
        self.months < 0 || self.seconds < 0 || self.nanos < 0
    }
}

impl fmt::Debug for Duration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Duration({} months, {}.{:09} s)",
            self.months,
            self.seconds,
            self.nanos.unsigned_abs()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(y: i64, mo: u8, d: u8, h: u8, tz: Option<i16>) -> DateTime {
        DateTime {
            year: y,
            month: mo,
            day: d,
            hour: h,
            timezone: tz,
            ..DateTime::REFERENCE
        }
    }

    #[test]
    fn instants_compare_across_timezones() {
        let a = dt(2000, 1, 1, 0, Some(0));
        let b = dt(1999, 12, 31, 23, Some(-60));
        assert_eq!(a.instant(0), b.instant(0));
        assert_ne!(a.instant(0), dt(2000, 1, 1, 0, Some(60)).instant(0));
    }

    #[test]
    fn days_are_contiguous_over_leap_days() {
        let feb28 = days_from_civil(2000, 2, 28);
        assert_eq!(days_from_civil(2000, 2, 29), feb28 + 1);
        assert_eq!(days_from_civil(2000, 3, 1), feb28 + 2);
        assert_eq!(
            days_from_civil(1900, 3, 1),
            days_from_civil(1900, 2, 28) + 1
        );
        assert_eq!(days_from_civil(0, 3, 1), 0);
        assert_eq!(days_from_civil(1, 3, 1), 365);
    }

    #[test]
    fn civil_round_trips() {
        for days in [
            -1_000_000, -146_097, -1, 0, 1, 59, 60, 365, 730_000, 5_000_000,
        ] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days, "{days}");
        }
        assert_eq!(civil_from_days(0), (0, 3, 1));
        assert_eq!(civil_from_days(-1), (0, 2, 29));
    }

    #[test]
    fn duration_signs() {
        assert!(Duration::new(1, -1, 0).is_none());
        let d = Duration::new(0, 1, -500_000_000).expect("valid");
        assert_eq!((d.seconds(), d.nanos()), (0, 500_000_000));
        let n = Duration::new(-1, -2, -3).expect("valid");
        assert!(n.is_negative());
    }
}
