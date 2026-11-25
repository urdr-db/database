//! Lexical spaces: parsing a string into a value of a built-in type
//! (XML Schema 1.1 Part 2, section 3), with the whitespace facet applied.

use std::sync::Arc;

use num_bigint::BigInt;
use urdr_xdm::{AtomicType, AtomicValue, DateTime, Decimal, Duration, Integer, Payload, QName};

use crate::facets;
use crate::{XdmError, XdmResult, invalid};

/// The `whiteSpace` facet: `replace` turns tabs and line ends into spaces,
/// `collapse` also trims and merges runs of spaces.
pub fn whitespace(ty: AtomicType, s: &str) -> std::borrow::Cow<'_, str> {
    match ty {
        AtomicType::String | AtomicType::UntypedAtomic => s.into(),
        AtomicType::NormalizedString => {
            if s.contains(['\t', '\n', '\r']) {
                s.replace(['\t', '\n', '\r'], " ").into()
            } else {
                s.into()
            }
        }
        _ => collapse(s),
    }
}

/// Trims spaces and merges runs of whitespace into one space.
pub fn collapse(s: &str) -> std::borrow::Cow<'_, str> {
    let ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r');
    let trimmed = s.trim_matches(ws);
    let simple = !trimmed.contains(['\t', '\n', '\r']) && !trimmed.contains("  ");
    if simple {
        return trimmed.into();
    }
    trimmed
        .split(ws)
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .into()
}

/// Resolves a namespace prefix for `xs:QName` values; `None` for the
/// default namespace.
pub trait PrefixResolver {
    /// The URI bound to `prefix`, or `None` if it is not bound. For the
    /// empty prefix, the default element namespace (or `Some("")` for none).
    fn resolve(&self, prefix: &str) -> Option<String>;
}

/// A resolver that knows only the `xml` prefix.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoPrefixes;

impl PrefixResolver for NoPrefixes {
    fn resolve(&self, prefix: &str) -> Option<String> {
        match prefix {
            "xml" => Some("http://www.w3.org/XML/1998/namespace".into()),
            "" => Some(String::new()),
            _ => None,
        }
    }
}

/// Parses `s` as a value of `ty`. QNames are resolved with `prefixes`.
///
/// # Errors
/// `FORG0001` if `s` is not in the lexical space (or breaks a facet),
/// `FODT0001`/`FODT0002` for dates and durations out of range,
/// `FONS0004` for an unbound QName prefix, `XPST0080`/`XPTY0004` for
/// abstract types.
pub fn parse(ty: AtomicType, s: &str, prefixes: &dyn PrefixResolver) -> XdmResult<AtomicValue> {
    let s = whitespace(ty, s);
    let s: &str = &s;
    let payload = match ty.payload_kind() {
        urdr_xdm::PayloadKind::None => {
            return Err(XdmError::new(
                "XPST0080",
                format!("cannot construct a value of the abstract type {ty}"),
            ));
        }
        urdr_xdm::PayloadKind::String => {
            facets::check_string(ty, s)?;
            Payload::String(Arc::from(s))
        }
        urdr_xdm::PayloadKind::Boolean => Payload::Boolean(match s {
            "true" | "1" => true,
            "false" | "0" => false,
            _ => return Err(invalid(ty, s)),
        }),
        urdr_xdm::PayloadKind::Decimal => {
            Payload::Decimal(parse_decimal(s).ok_or_else(|| invalid(ty, s))?)
        }
        urdr_xdm::PayloadKind::Integer => {
            let i = parse_integer(s).ok_or_else(|| invalid(ty, s))?;
            facets::check_integer(ty, &i, s)?;
            Payload::Integer(i)
        }
        urdr_xdm::PayloadKind::Float => {
            Payload::Float(parse_float(s).ok_or_else(|| invalid(ty, s))?)
        }
        urdr_xdm::PayloadKind::Double => {
            Payload::Double(parse_double(s).ok_or_else(|| invalid(ty, s))?)
        }
        urdr_xdm::PayloadKind::Duration => Payload::Duration(parse_duration(ty, s)?),
        urdr_xdm::PayloadKind::DateTime => Payload::DateTime(parse_datetime(ty, s)?),
        urdr_xdm::PayloadKind::Binary => Payload::Binary(match ty {
            AtomicType::HexBinary => parse_hex(s).ok_or_else(|| invalid(ty, s))?,
            _ => parse_base64(s).ok_or_else(|| invalid(ty, s))?,
        }),
        urdr_xdm::PayloadKind::QName => Payload::QName(parse_qname(s, prefixes)?),
    };
    AtomicValue::new(ty, payload)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `xs:integer`: optional sign and decimal digits.
pub fn parse_integer(s: &str) -> Option<Integer> {
    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    if !digits(body) {
        return None;
    }
    if let Ok(v) = s.parse::<i64>() {
        return Some(Integer::from(v));
    }
    let big: BigInt = s.trim_start_matches('+').parse().ok()?;
    Some(Integer::from_bigint(big))
}

/// `xs:decimal`: optional sign, digits with an optional point; no exponent.
pub fn parse_decimal(s: &str) -> Option<Decimal> {
    let (negative, body) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    if int.is_empty() && frac.is_empty() {
        return None;
    }
    if !(int.is_empty() || digits(int)) || !(frac.is_empty() || digits(frac)) {
        return None;
    }
    let all = format!("{}{int}{frac}", if negative { "-" } else { "" });
    let mantissa = if all.trim_start_matches('-').is_empty() {
        Integer::ZERO
    } else {
        parse_integer(&all)?
    };
    let scale = u32::try_from(frac.len()).ok()?;
    Some(Decimal::new(mantissa, scale))
}

/// Checks the `xs:double`/`xs:float` grammar and returns the text for
/// Rust's parser, or `None`.
fn float_text(s: &str) -> Option<&str> {
    match s {
        "INF" | "+INF" | "-INF" | "NaN" => return Some(s),
        _ => {}
    }
    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (mant, exp) = match body.find(['e', 'E']) {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    if (int.is_empty() && frac.is_empty())
        || !(int.is_empty() || digits(int))
        || !(frac.is_empty() || digits(frac))
    {
        return None;
    }
    if let Some(e) = exp {
        if !digits(e.strip_prefix(['+', '-']).unwrap_or(e)) {
            return None;
        }
    }
    Some(s)
}

/// `xs:double`.
pub fn parse_double(s: &str) -> Option<f64> {
    match float_text(s)? {
        "INF" | "+INF" => Some(f64::INFINITY),
        "-INF" => Some(f64::NEG_INFINITY),
        "NaN" => Some(f64::NAN),
        t => t.parse().ok(),
    }
}

/// `xs:float`.
pub fn parse_float(s: &str) -> Option<f32> {
    match float_text(s)? {
        "INF" | "+INF" => Some(f32::INFINITY),
        "-INF" => Some(f32::NEG_INFINITY),
        "NaN" => Some(f32::NAN),
        t => t.parse().ok(),
    }
}

fn number<T: std::str::FromStr>(s: &str) -> Option<T> {
    if digits(s) { s.parse().ok() } else { None }
}

/// `xs:duration` and its two subtypes.
fn parse_duration(ty: AtomicType, s: &str) -> XdmResult<Duration> {
    let bad = || invalid(ty, s);
    let (negative, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s),
    };
    let body = body.strip_prefix('P').ok_or_else(bad)?;
    let (date, time) = match body.split_once('T') {
        Some((d, t)) => {
            if t.is_empty() {
                return Err(bad());
            }
            (d, Some(t))
        }
        None => (body, None),
    };
    let mut months: i128 = 0;
    let mut seconds: i128 = 0;
    let mut nanos: i128 = 0;
    let mut any = false;
    // Date part: nY nM nD in order.
    let mut rest = date;
    for (designator, factor) in [('Y', 12_i128), ('M', 1), ('D', 0)] {
        if let Some(i) = rest.find(designator) {
            let n: i128 = number(&rest[..i]).ok_or_else(bad)?;
            if designator == 'D' {
                seconds += n * 86_400;
            } else {
                months += n * factor;
            }
            rest = &rest[i + 1..];
            any = true;
        }
    }
    if !rest.is_empty() {
        return Err(bad());
    }
    if let Some(time) = time {
        let mut rest = time;
        let mut any_time = false;
        for (designator, factor) in [('H', 3_600_i128), ('M', 60)] {
            if let Some(i) = rest.find(designator) {
                let n: i128 = number(&rest[..i]).ok_or_else(bad)?;
                seconds += n * factor;
                rest = &rest[i + 1..];
                any_time = true;
            }
        }
        if let Some(body) = rest.strip_suffix('S') {
            let (int, frac) = body.split_once('.').unwrap_or((body, ""));
            if body.contains('.') && frac.is_empty() {
                return Err(bad());
            }
            let n: i128 = number(int).ok_or_else(bad)?;
            seconds += n;
            if !frac.is_empty() {
                if !digits(frac) {
                    return Err(bad());
                }
                let mut f = frac.to_owned();
                f.truncate(9);
                while f.len() < 9 {
                    f.push('0');
                }
                nanos = f.parse().map_err(|_| bad())?;
            }
            rest = "";
            any_time = true;
        }
        if !rest.is_empty() || !any_time {
            return Err(bad());
        }
        any = true;
    }
    if !any {
        return Err(bad());
    }
    match ty {
        AtomicType::YearMonthDuration
            if seconds != 0 || nanos != 0 || time.is_some() || date.contains('D') =>
        {
            return Err(bad());
        }
        AtomicType::DayTimeDuration if date.contains('Y') || date.contains('M') => {
            return Err(bad());
        }
        _ => {}
    }
    let sign = if negative { -1 } else { 1 };
    let overflow = || XdmError::new("FODT0002", format!("the duration '{s}' is too large"));
    let months = i64::try_from(months * sign).map_err(|_| overflow())?;
    let seconds = i64::try_from(seconds * sign).map_err(|_| overflow())?;
    let nanos = i64::try_from(nanos * sign).map_err(|_| overflow())?;
    Duration::new(months, seconds, nanos).ok_or_else(overflow)
}

/// Days in a month of the proleptic Gregorian calendar with a year zero.
pub fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            let leap =
                year.rem_euclid(4) == 0 && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0);
            if leap { 29 } else { 28 }
        }
    }
}

/// Splits a timezone (`Z`, `+hh:mm`, `-hh:mm`) off the end.
fn split_timezone(s: &str) -> Option<(&str, Option<i16>)> {
    if let Some(rest) = s.strip_suffix('Z') {
        return Some((rest, Some(0)));
    }
    if s.len() >= 6 {
        let (rest, tz) = s.split_at(s.len() - 6);
        let b = tz.as_bytes();
        if (b[0] == b'+' || b[0] == b'-') && b[3] == b':' {
            let h: i16 = number(&tz[1..3])?;
            let m: i16 = number(&tz[4..6])?;
            if m > 59 || h > 14 || (h == 14 && m != 0) {
                return None;
            }
            let minutes = h * 60 + m;
            return Some((rest, Some(if b[0] == b'-' { -minutes } else { minutes })));
        }
    }
    Some((s, None))
}

/// `-?YYYY` (at least four digits, no leading zero beyond four).
fn parse_year(s: &str) -> Option<i64> {
    let body = s.strip_prefix('-').unwrap_or(s);
    if body.len() < 4 || !digits(body) || (body.len() > 4 && body.starts_with('0')) {
        return None;
    }
    let y: i64 = s.parse().ok()?;
    (y.abs() <= DateTime::MAX_YEAR).then_some(y)
}

fn two(s: &str) -> Option<u8> {
    if s.len() == 2 { number(s) } else { None }
}

/// `hh:mm:ss(.s+)?`, with `24:00:00` allowed (returned as hour 24).
fn parse_time(s: &str) -> Option<(u8, u8, u8, u32)> {
    let (hms, frac) = match s.split_once('.') {
        Some((a, f)) => {
            if !digits(f) {
                return None;
            }
            (a, Some(f))
        }
        None => (s, None),
    };
    let mut parts = hms.split(':');
    let h = two(parts.next()?)?;
    let m = two(parts.next()?)?;
    let sec = two(parts.next()?)?;
    if parts.next().is_some() || m > 59 || sec > 59 {
        return None;
    }
    let mut nanos = 0;
    if let Some(f) = frac {
        let mut f = f.to_owned();
        f.truncate(9);
        while f.len() < 9 {
            f.push('0');
        }
        nanos = f.parse().ok()?;
    }
    if h > 24 || (h == 24 && (m != 0 || sec != 0 || nanos != 0)) {
        return None;
    }
    Some((h, m, sec, nanos))
}

/// If the year field at the start of `s` is well formed but too large to
/// represent, returns `s` with that year replaced by `2000`, so the rest of
/// the value can still be checked: a valid rest makes the value
/// `FODT0001` (out of range), an invalid one `FORG0001`.
fn overflowing_year(s: &str) -> Option<String> {
    let body = s.strip_prefix('-').unwrap_or(s);
    let end = body
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(body.len());
    let year = &body[..end];
    let too_large = year.parse::<i64>().map_or(true, |y| y > DateTime::MAX_YEAR);
    (year.len() > 4 && !year.starts_with('0') && too_large).then(|| format!("2000{}", &body[end..]))
}

/// Every date/time type.
fn parse_datetime(ty: AtomicType, s: &str) -> XdmResult<DateTime> {
    let bad = || invalid(ty, s);
    let has_year = matches!(
        ty,
        AtomicType::DateTime
            | AtomicType::DateTimeStamp
            | AtomicType::Date
            | AtomicType::GYearMonth
            | AtomicType::GYear
    );
    if let Some(rest) = overflowing_year(s).filter(|_| has_year) {
        parse_datetime(ty, &rest).map_err(|_| bad())?;
        return Err(XdmError::new(
            "FODT0001",
            format!("year out of range in {s:?}"),
        ));
    }
    let (body, timezone) = split_timezone(s).ok_or_else(bad)?;
    let mut v = DateTime {
        timezone,
        ..DateTime::REFERENCE
    };
    let date = |v: &mut DateTime, d: &str| -> Option<()> {
        let (ys, rest) = d.rsplit_once('-').and_then(|(a, day)| {
            let (y, m) = a.rsplit_once('-')?;
            Some((y, (m, day)))
        })?;
        v.year = parse_year(ys)?;
        v.month = two(rest.0)?;
        v.day = two(rest.1)?;
        if !(1..=12).contains(&v.month) || v.day == 0 || v.day > days_in_month(v.year, v.month) {
            return None;
        }
        Some(())
    };
    match ty {
        AtomicType::DateTime | AtomicType::DateTimeStamp => {
            let (d, t) = body.split_once('T').ok_or_else(bad)?;
            date(&mut v, d).ok_or_else(bad)?;
            let (h, m, sec, n) = parse_time(t).ok_or_else(bad)?;
            v.hour = h;
            v.minute = m;
            v.second = sec;
            v.nanosecond = n;
            if h == 24 {
                v.hour = 0;
                v = add_days(v, 1).ok_or_else(|| XdmError::new("FODT0001", "date overflow"))?;
            }
            if ty == AtomicType::DateTimeStamp && v.timezone.is_none() {
                return Err(bad());
            }
        }
        AtomicType::Date => {
            date(&mut v, body).ok_or_else(bad)?;
        }
        AtomicType::Time => {
            let (h, m, sec, n) = parse_time(body).ok_or_else(bad)?;
            v.hour = if h == 24 { 0 } else { h };
            v.minute = m;
            v.second = sec;
            v.nanosecond = n;
        }
        AtomicType::GYearMonth => {
            let (y, m) = body.rsplit_once('-').ok_or_else(bad)?;
            v.year = parse_year(y).ok_or_else(bad)?;
            v.month = two(m).filter(|m| (1..=12).contains(m)).ok_or_else(bad)?;
            v.day = 1;
        }
        AtomicType::GYear => {
            v.year = parse_year(body).ok_or_else(bad)?;
            v.month = 1;
            v.day = 1;
        }
        AtomicType::GMonthDay => {
            let rest = body.strip_prefix("--").ok_or_else(bad)?;
            let (m, d) = rest.split_once('-').ok_or_else(bad)?;
            v.month = two(m).filter(|m| (1..=12).contains(m)).ok_or_else(bad)?;
            v.day = two(d).ok_or_else(bad)?;
            if v.day == 0 || v.day > days_in_month(2000, v.month) {
                return Err(bad());
            }
        }
        AtomicType::GDay => {
            let d = body.strip_prefix("---").ok_or_else(bad)?;
            v.day = two(d).filter(|d| (1..=31).contains(d)).ok_or_else(bad)?;
        }
        AtomicType::GMonth => {
            let m = body.strip_prefix("--").ok_or_else(bad)?;
            v.month = two(m).filter(|m| (1..=12).contains(m)).ok_or_else(bad)?;
        }
        _ => return Err(bad()),
    }
    Ok(v)
}

/// The date `days` days after `v` (time fields unchanged).
pub fn add_days(v: DateTime, days: i64) -> Option<DateTime> {
    let mut year = v.year;
    let mut month = v.month;
    let mut day = i64::from(v.day) + days;
    while day > i64::from(days_in_month(year, month)) {
        day -= i64::from(days_in_month(year, month));
        month += 1;
        if month > 12 {
            month = 1;
            year += 1;
        }
    }
    while day < 1 {
        month -= 1;
        if month == 0 {
            month = 12;
            year -= 1;
        }
        day += i64::from(days_in_month(year, month));
    }
    Some(DateTime {
        year: (year.abs() <= DateTime::MAX_YEAR).then_some(year)?,
        month,
        day: u8::try_from(day).ok()?,
        ..v
    })
}

fn parse_hex(s: &str) -> Option<Arc<[u8]>> {
    if s.len() % 2 != 0 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()
        .map(Arc::from)
}

fn b64_value(c: u8) -> Option<u8> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    })
}

/// `xs:base64Binary` (XML Schema 1.1, 3.3.17): groups of four characters,
/// single spaces allowed between characters, strict padding.
fn parse_base64(s: &str) -> Option<Arc<[u8]>> {
    let chars: Vec<u8> = s.bytes().filter(|b| *b != b' ').collect();
    if s.contains("  ") || chars.len() % 4 != 0 {
        return None;
    }
    let pad = chars.iter().rev().take_while(|b| **b == b'=').count();
    if pad > 2 || chars[..chars.len() - pad].contains(&b'=') {
        return None;
    }
    let mut out = Vec::with_capacity(chars.len() / 4 * 3);
    let data = &chars[..chars.len() - pad];
    let values: Vec<u8> = data.iter().map(|c| b64_value(*c)).collect::<Option<_>>()?;
    // The character before padding must not carry bits that are dropped.
    if let Some(last) = values.last() {
        if (pad == 1 && last & 0b11 != 0) || (pad == 2 && last & 0b1111 != 0) {
            return None;
        }
    }
    let mut acc: u32 = 0;
    let mut bits = 0;
    for v in values {
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(Arc::from(out))
}

/// `xs:QName`: `prefix:local` or `local`, resolved with `prefixes`.
pub fn parse_qname(s: &str, prefixes: &dyn PrefixResolver) -> XdmResult<QName> {
    let (prefix, local) = match s.split_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, s),
    };
    if !facets::is_ncname(local) || prefix.is_some_and(|p| !facets::is_ncname(p)) {
        return Err(invalid(AtomicType::QName, s));
    }
    let uri = match prefixes.resolve(prefix.unwrap_or("")) {
        Some(u) => u,
        None => {
            return Err(XdmError::new(
                "FONS0004",
                format!("the prefix '{}' is not bound", prefix.unwrap_or("")),
            ));
        }
    };
    Ok(QName::new(Some(&uri), prefix, local))
}
