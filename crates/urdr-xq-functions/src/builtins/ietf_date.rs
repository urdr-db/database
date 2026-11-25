//! `fn:parse-ietf-date` (Functions and Operators 3.1, section 9.9.1):
//! reads dates as HTTP and e-mail headers write them, such as
//! `Wed, 06 Jun 1994 07:29:35 GMT` or `Sun Nov  6 08:49:37 1994`, into an
//! `xs:dateTime` in UTC.

use urdr_xdm::{AtomicType, AtomicValue, DateTime, Payload, Sequence, XdmError, XdmResult};
use urdr_xsd_types::days_in_month;

use super::opt_string;
use crate::temporal;

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    if local != "parse-ietf-date" {
        return None;
    }
    Some(opt_string(&args[0]).and_then(|s| match s {
        None => Ok(Sequence::empty()),
        Some(s) => parse(&s).map(Sequence::one),
    }))
}

fn invalid(s: &str) -> XdmError {
    XdmError::new("FORG0010", format!("{s:?} is not a valid IETF date"))
}

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const DAY_NAMES: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// A cursor over the input.
struct Input<'a> {
    s: &'a [u8],
    at: usize,
}

impl Input<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    /// Skips whitespace; returns whether there was any.
    fn space(&mut self) -> bool {
        let start = self.at;
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
        self.at > start
    }

    /// Up to `max` ASCII digits, at least `min`.
    fn digits(&mut self, min: usize, max: usize) -> Option<(u32, usize)> {
        let start = self.at;
        let mut v: u32 = 0;
        while self.at - start < max {
            match self.peek() {
                Some(d @ b'0'..=b'9') => {
                    v = v * 10 + u32::from(d - b'0');
                    self.at += 1;
                }
                _ => break,
            }
        }
        let n = self.at - start;
        if n < min {
            self.at = start;
            return None;
        }
        Some((v, n))
    }

    /// A run of ASCII letters, lower-cased.
    fn word(&mut self) -> String {
        let start = self.at;
        while self.peek().is_some_and(|b| b.is_ascii_alphabetic()) {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.s[start..self.at]).to_ascii_lowercase()
    }

    /// `dsep ::= S | (S? "-" S?)`
    fn dsep(&mut self) -> bool {
        let spaced = self.space();
        if self.eat(b'-') {
            self.space();
            return true;
        }
        spaced
    }
}

fn month(word: &str) -> Option<u8> {
    MONTHS
        .iter()
        .position(|m| *m == word)
        .and_then(|i| u8::try_from(i + 1).ok())
}

struct Time {
    hour: u32,
    minute: u32,
    second: u32,
    nanos: u32,
    tz: i32,
}

/// `time ::= hours ":" minutes (":" seconds)? (S? timezone)?`
fn time(p: &mut Input<'_>) -> Option<Time> {
    let (hour, _) = p.digits(1, 2)?;
    if !p.eat(b':') {
        return None;
    }
    let (minute, _) = p.digits(2, 2)?;
    let (mut second, mut nanos) = (0, 0);
    if p.eat(b':') {
        second = p.digits(2, 2)?.0;
        if p.eat(b'.') {
            let start = p.at;
            p.digits(1, usize::MAX)?;
            let frac = std::str::from_utf8(&p.s[start..p.at]).ok()?;
            let mut f: String = frac.chars().take(9).collect();
            while f.len() < 9 {
                f.push('0');
            }
            nanos = f.parse().ok()?;
        }
    }
    let save = p.at;
    p.space();
    let tz = match timezone(p) {
        Some(tz) => tz,
        None => {
            p.at = save;
            0
        }
    };
    Some(Time {
        hour,
        minute,
        second,
        nanos,
        tz,
    })
}

fn tz_name(name: &str) -> Option<i32> {
    Some(
        match name {
            "ut" | "utc" | "gmt" => 0,
            "edt" => -4,
            "est" | "cdt" => -5,
            "cst" | "mdt" => -6,
            "mst" | "pdt" => -7,
            "pst" => -8,
            _ => return None,
        } * 60,
    )
}

/// `timezone ::= tzname | tzoffset (S? "(" S? tzname S? ")")?`, in minutes.
fn timezone(p: &mut Input<'_>) -> Option<i32> {
    match p.peek()? {
        b'+' | b'-' => {
            let negative = p.peek() == Some(b'-');
            p.at += 1;
            // tzhours ::= digit digit?; ":"?; tzminutes ::= digit digit,
            // so "-500" is five hours and "-0500" too.
            let (run, n) = p.digits(1, 4)?;
            let (h, m) = match n {
                1 | 2 if p.eat(b':') => (run, p.digits(2, 2).map_or(0, |(m, _)| m)),
                1 | 2 => (run, 0),
                _ => (run / 100, run % 100),
            };
            if m > 59 || h > 14 || h == 14 && m != 0 {
                return None;
            }
            let save = p.at;
            p.space();
            if p.eat(b'(') {
                p.space();
                tz_name(&p.word())?;
                p.space();
                if !p.eat(b')') {
                    return None;
                }
            } else {
                p.at = save;
            }
            let minutes = i32::try_from(h * 60 + m).ok()?;
            Some(if negative { -minutes } else { minutes })
        }
        b if b.is_ascii_alphabetic() => {
            let save = p.at;
            let name = p.word();
            match tz_name(&name) {
                Some(tz) => Some(tz),
                None => {
                    p.at = save;
                    None
                }
            }
        }
        _ => None,
    }
}

/// A two- or four-digit year; two digits mean 19xx.
fn year(p: &mut Input<'_>) -> Option<i32> {
    let (y, n) = p.digits(2, 4)?;
    match n {
        2 => i32::try_from(1900 + y).ok(),
        4 => i32::try_from(y).ok(),
        _ => None,
    }
}

fn parse(s: &str) -> XdmResult<AtomicValue> {
    parse_inner(s).ok_or_else(|| invalid(s))?
}

fn parse_inner(s: &str) -> Option<XdmResult<AtomicValue>> {
    let mut p = Input {
        s: s.as_bytes(),
        at: 0,
    };
    p.space();
    // An optional day name, then an optional comma, then space.
    let save = p.at;
    let word = p.word();
    if DAYS.contains(&word.as_str()) || DAY_NAMES.contains(&word.as_str()) {
        p.eat(b',');
        if !p.space() {
            return None;
        }
    } else {
        p.at = save;
    }
    let (y, m, d, t);
    if p.peek().is_some_and(|b| b.is_ascii_digit()) {
        // daynum dsep monthname dsep year S time
        d = p.digits(1, 2)?.0;
        if !p.dsep() {
            return None;
        }
        m = month(&p.word())?;
        if !p.dsep() {
            return None;
        }
        y = year(&mut p)?;
        if !p.space() {
            return None;
        }
        t = time(&mut p)?;
    } else {
        m = month(&p.word())?;
        if !p.dsep() {
            return None;
        }
        d = p.digits(1, 2)?.0;
        let after_day = p.at;
        // monthname dsep daynum dsep year S time, or asctime:
        // monthname dsep daynum S time S year.
        let dated = (|| {
            if !p.dsep() {
                return None;
            }
            let y = year(&mut p)?;
            if !p.space() {
                return None;
            }
            Some((y, time(&mut p)?))
        })();
        match dated {
            Some((yy, tt)) => {
                y = yy;
                t = tt;
            }
            None => {
                p.at = after_day;
                if !p.space() {
                    return None;
                }
                t = time(&mut p)?;
                if !p.space() {
                    return None;
                }
                y = year(&mut p)?;
            }
        }
    }
    p.space();
    if p.at != p.s.len() {
        return None;
    }
    Some(build(y, m, d, &t))
}

fn build(year: i32, month: u8, day: u32, t: &Time) -> XdmResult<AtomicValue> {
    let bad = || XdmError::new("FORG0010", "the IETF date is out of range");
    let day = u8::try_from(day).map_err(|_| bad())?;
    if day == 0 || day > days_in_month(i64::from(year), month) {
        return Err(bad());
    }
    let midnight = t.hour == 24 && t.minute == 0 && t.second == 0 && t.nanos == 0;
    if (t.hour > 23 && !midnight) || t.minute > 59 || t.second > 59 {
        return Err(bad());
    }
    let local = DateTime {
        year: i64::from(year),
        month,
        day,
        hour: 0,
        minute: 0,
        second: 0,
        nanosecond: t.nanos,
        timezone: Some(0),
    };
    // Shift the wall-clock time by its offset to get UTC.
    let secs = i128::from(t.hour) * 3_600 + i128::from(t.minute) * 60 + i128::from(t.second)
        - i128::from(t.tz) * 60;
    let nanos = temporal::local_nanos(&local) + secs * temporal::NANOS_PER_SECOND;
    let v = temporal::from_local_nanos(nanos, Some(0))?;
    AtomicValue::new(AtomicType::DateTime, Payload::DateTime(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> String {
        match parse(s) {
            Ok(v) => urdr_xsd_types::to_string(&v),
            Err(e) => e.code().to_owned(),
        }
    }

    #[test]
    fn header_dates() {
        assert_eq!(p("Wed, 06 Jun 1994 07:29:35 GMT"), "1994-06-06T07:29:35Z");
        assert_eq!(p("Wed, 6 Jun 94 07:29:35 GMT"), "1994-06-06T07:29:35Z");
        assert_eq!(p("Wed Jun 06 11:54:45 EST 2013"), "2013-06-06T16:54:45Z");
        assert_eq!(p("Sunday, 06-Nov-94 08:49:37 GMT"), "1994-11-06T08:49:37Z");
        assert_eq!(p("Wed, 6 Jun 94 07:29:35 +0500"), "1994-06-06T02:29:35Z");
        assert_eq!(
            p("  Jun 6 1994 07:29 -05:00 (EST) "),
            "1994-06-06T12:29:00Z"
        );
        assert_eq!(p("Wed, 30 Feb 1994 07:29:35 GMT"), "FORG0010");
        assert_eq!(p("6 June 1994 07:29:35"), "FORG0010");
    }
}
