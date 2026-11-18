//! The string value of an atomic value: the result of casting it to
//! `xs:string` (Functions and Operators 3.1, section 19.1.2.2), which for
//! most types is the canonical lexical form.

use std::fmt::Write;

use urdr_xdm::{AtomicType, AtomicValue, DateTime, Duration, Payload};

/// The string value of `v`.
#[must_use]
pub fn to_string(v: &AtomicValue) -> String {
    match v.payload() {
        Payload::String(s) => s.to_string(),
        Payload::Boolean(b) => b.to_string(),
        Payload::Decimal(d) => d.to_string(),
        Payload::Integer(i) => i.to_string(),
        Payload::Float(f) => {
            let a = f.abs();
            float_string(
                f64::from(*f),
                (1e-6..1e6).contains(&a),
                &format!("{f:e}"),
                &format!("{f}"),
            )
        }
        Payload::Double(d) => {
            let a = d.abs();
            float_string(
                *d,
                (1e-6..1e6).contains(&a),
                &format!("{d:e}"),
                &format!("{d}"),
            )
        }
        Payload::Duration(d) => duration_string(v.type_annotation(), d),
        Payload::DateTime(dt) => datetime_string(v.type_annotation(), dt),
        Payload::Binary(b) => match v.type_annotation() {
            AtomicType::HexBinary => b.iter().fold(String::new(), |mut s, x| {
                let _ = write!(s, "{x:02X}");
                s
            }),
            _ => base64(b),
        },
        Payload::QName(q) => match q.prefix() {
            Some(p) => format!("{p}:{}", q.local_name()),
            None => q.local_name().to_owned(),
        },
    }
}

/// XPath's string form of a double or float: decimal notation between
/// 1e-6 and 1e6, scientific notation otherwise, shortest digits that
/// round-trip.
fn float_string(value: f64, decimal_range: bool, sci: &str, plain: &str) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "INF" } else { "-INF" }.into();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.into();
    }
    if decimal_range {
        return plain.to_owned();
    }
    // `1.5e-7` -> `1.5E-7`, `1e6` -> `1.0E6`.
    let (mantissa, exp) = sci.split_once('e').unwrap_or((sci, "0"));
    let mantissa = if mantissa.contains('.') {
        mantissa.to_owned()
    } else {
        format!("{mantissa}.0")
    };
    format!("{mantissa}E{exp}")
}

/// Canonical duration: `-P1Y2M3DT4H5M6.5S`; zero is `PT0S` (`P0M` for
/// `xs:yearMonthDuration`).
pub fn duration_string(ty: AtomicType, d: &Duration) -> String {
    let months = d.months().unsigned_abs();
    let seconds = d.seconds().unsigned_abs();
    let nanos = d.nanos().unsigned_abs();
    let mut s = String::new();
    if d.is_negative() {
        s.push('-');
    }
    s.push('P');
    if months == 0 && seconds == 0 && nanos == 0 {
        s.push_str(if ty == AtomicType::YearMonthDuration {
            "0M"
        } else {
            "T0S"
        });
        return s;
    }
    let (y, m) = (months / 12, months % 12);
    if y > 0 {
        let _ = write!(s, "{y}Y");
    }
    if m > 0 {
        let _ = write!(s, "{m}M");
    }
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let (h, rest) = (rest / 3_600, rest % 3_600);
    let (min, sec) = (rest / 60, rest % 60);
    if days > 0 {
        let _ = write!(s, "{days}D");
    }
    if h > 0 || min > 0 || sec > 0 || nanos > 0 {
        s.push('T');
        if h > 0 {
            let _ = write!(s, "{h}H");
        }
        if min > 0 {
            let _ = write!(s, "{min}M");
        }
        if sec > 0 || nanos > 0 {
            let _ = write!(s, "{sec}{}S", fraction(nanos));
        }
    }
    s
}

/// `.5` for 500 000 000 ns, empty for 0.
fn fraction(nanos: u32) -> String {
    if nanos == 0 {
        return String::new();
    }
    let f = format!("{nanos:09}");
    format!(".{}", f.trim_end_matches('0'))
}

fn year(y: i32) -> String {
    if y < 0 {
        format!("-{:04}", y.unsigned_abs())
    } else {
        format!("{y:04}")
    }
}

fn timezone(tz: Option<i16>) -> String {
    match tz {
        None => String::new(),
        Some(0) => "Z".into(),
        Some(t) => {
            let sign = if t < 0 { '-' } else { '+' };
            let a = t.unsigned_abs();
            format!("{sign}{:02}:{:02}", a / 60, a % 60)
        }
    }
}

/// Canonical form of a date/time value of type `ty`.
pub fn datetime_string(ty: AtomicType, v: &DateTime) -> String {
    let time = || {
        format!(
            "{:02}:{:02}:{:02}{}",
            v.hour,
            v.minute,
            v.second,
            fraction(v.nanosecond)
        )
    };
    let tz = timezone(v.timezone);
    match ty {
        AtomicType::DateTime | AtomicType::DateTimeStamp => {
            format!(
                "{}-{:02}-{:02}T{}{tz}",
                year(v.year),
                v.month,
                v.day,
                time()
            )
        }
        AtomicType::Date => format!("{}-{:02}-{:02}{tz}", year(v.year), v.month, v.day),
        AtomicType::Time => format!("{}{tz}", time()),
        AtomicType::GYearMonth => format!("{}-{:02}{tz}", year(v.year), v.month),
        AtomicType::GYear => format!("{}{tz}", year(v.year)),
        AtomicType::GMonthDay => format!("--{:02}-{:02}{tz}", v.month, v.day),
        AtomicType::GDay => format!("---{:02}{tz}", v.day),
        _ => format!("--{:02}{tz}", v.month),
    }
}

/// Standard base64 with padding.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}
