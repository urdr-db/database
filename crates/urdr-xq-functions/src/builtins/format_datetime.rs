//! `fn:format-date`, `fn:format-time`, `fn:format-dateTime` (Functions and
//! Operators 3.1, section 9.8) and `fn:format-integer` (section 4.6.1).
//!
//! A picture string mixes literal text with markers in square brackets:
//! `[D1o] [MNn] [Y]` gives "20th November 2026". Each marker names a
//! component (`D`, `M`, `Y`...), how to show it (digits, words, names) and
//! optionally a width (`,3-3`). Month, weekday and era names come in
//! English, Czech and German (decision `format-date-languages`); any other
//! language falls back to English and says so with `[Language: en]`.

use urdr_xdm::datetime::days_from_civil;
use urdr_xdm::{AtomicType, DateTime, Payload, Sequence, XdmError, XdmResult};

use super::datetime::opt_typed;
#[cfg(test)]
use super::picture::words;
use super::picture::{Case, DigitPattern, Numbering, WordLang, digit_zero, format_integer};
use super::{opt_string, required_string, string};

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    Some(match local {
        "format-date" => format(args, AtomicType::Date),
        "format-time" => format(args, AtomicType::Time),
        "format-dateTime" => format(args, AtomicType::DateTime),
        "format-integer" => integer(args),
        _ => return None,
    })
}

fn integer(args: &[Sequence]) -> XdmResult<Sequence> {
    let value = opt_typed(&args[0], AtomicType::Integer)?;
    let picture = required_string(&args[1])?;
    let lang = match args.get(2) {
        Some(lang) => opt_string(lang)?,
        None => None,
    };
    let words = lang
        .as_deref()
        .and_then(WordLang::of)
        .unwrap_or(WordLang::English);
    let Some(value) = value else {
        return Ok(string(""));
    };
    let n = match value.payload() {
        Payload::Integer(i) => i.to_bigint(),
        _ => return Err(super::type_error("expected an integer")),
    };
    Ok(string(format_integer(&n, &picture, words)?))
}

fn bad_picture(message: impl Into<String>) -> XdmError {
    XdmError::new("FOFD1340", message)
}

/// The languages with their own names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lang {
    En,
    De,
    Cs,
}

impl Lang {
    /// The language of a tag such as `de-AT`, if it is one Urdr has names for.
    fn of(tag: &str) -> Option<Lang> {
        let primary = tag
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Lang::En),
            "de" => Some(Lang::De),
            "cs" => Some(Lang::Cs),
            _ => None,
        }
    }

    fn month(self, m: u8, genitive: bool) -> &'static str {
        const EN: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        const DE: [&str; 12] = [
            "Januar",
            "Februar",
            "März",
            "April",
            "Mai",
            "Juni",
            "Juli",
            "August",
            "September",
            "Oktober",
            "November",
            "Dezember",
        ];
        const CS: [&str; 12] = [
            "leden",
            "únor",
            "březen",
            "duben",
            "květen",
            "červen",
            "červenec",
            "srpen",
            "září",
            "říjen",
            "listopad",
            "prosinec",
        ];
        const CS_GENITIVE: [&str; 12] = [
            "ledna",
            "února",
            "března",
            "dubna",
            "května",
            "června",
            "července",
            "srpna",
            "září",
            "října",
            "listopadu",
            "prosince",
        ];
        let i = usize::from(m.clamp(1, 12) - 1);
        match self {
            Lang::En => EN[i],
            Lang::De => DE[i],
            Lang::Cs if genitive => CS_GENITIVE[i],
            Lang::Cs => CS[i],
        }
    }

    /// Day names, Monday first.
    fn weekday(self, iso: u8) -> &'static str {
        const EN: [&str; 7] = [
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday",
        ];
        const DE: [&str; 7] = [
            "Montag",
            "Dienstag",
            "Mittwoch",
            "Donnerstag",
            "Freitag",
            "Samstag",
            "Sonntag",
        ];
        const CS: [&str; 7] = [
            "pondělí",
            "úterý",
            "středa",
            "čtvrtek",
            "pátek",
            "sobota",
            "neděle",
        ];
        let i = usize::from(iso.clamp(1, 7) - 1);
        match self {
            Lang::En => EN[i],
            Lang::De => DE[i],
            Lang::Cs => CS[i],
        }
    }

    fn half_day(self, pm: bool) -> &'static str {
        match (self, pm) {
            (Lang::En, false) => "am",
            (Lang::En, true) => "pm",
            (Lang::De, false) => "vorm.",
            (Lang::De, true) => "nachm.",
            (Lang::Cs, false) => "dop.",
            (Lang::Cs, true) => "odp.",
        }
    }

    fn era(self, bc: bool) -> &'static str {
        match (self, bc) {
            (Lang::En, false) => "AD",
            (Lang::En, true) => "BC",
            (Lang::De, false) => "n. Chr.",
            (Lang::De, true) => "v. Chr.",
            (Lang::Cs, false) => "n. l.",
            (Lang::Cs, true) => "př. n. l.",
        }
    }
}

/// The calendars named in F&O 3.1, section 9.8.4.3.
const CALENDARS: &[&str] = &[
    "AD", "AH", "AME", "AM", "AP", "AS", "BE", "CB", "CE", "CL", "CS", "EE", "FE", "ISO", "JE",
    "KE", "KY", "ME", "MS", "NS", "OS", "RS", "SE", "SH", "SS", "TE", "VE", "VS",
];

/// One marker of a picture string.
#[derive(Debug)]
struct Marker {
    component: char,
    /// The first presentation modifier; empty for the default.
    first: String,
    /// The second presentation modifier (`o`, `c`, `t`), if any.
    second: Option<char>,
    /// The variant in parentheses after the second modifier.
    variant: String,
    min: Option<usize>,
    max: Option<usize>,
}

#[derive(Debug)]
enum Part {
    Literal(String),
    Marker(Marker),
}

fn parse_picture(picture: &str) -> XdmResult<Vec<Part>> {
    let mut parts = Vec::new();
    let mut literal = String::new();
    let mut chars = picture.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '[' if chars.peek() == Some(&'[') => {
                chars.next();
                literal.push('[');
            }
            ']' if chars.peek() == Some(&']') => {
                chars.next();
                literal.push(']');
            }
            ']' => return Err(bad_picture("a ']' outside a marker must be written ']]'")),
            '[' => {
                let mut body = String::new();
                loop {
                    match chars.next() {
                        Some(']') => break,
                        Some(c) if c.is_whitespace() => {}
                        Some(c) => body.push(c),
                        None => return Err(bad_picture("a '[' is not closed")),
                    }
                }
                if !literal.is_empty() {
                    parts.push(Part::Literal(std::mem::take(&mut literal)));
                }
                parts.push(Part::Marker(parse_marker(&body)?));
            }
            c => literal.push(c),
        }
    }
    if !literal.is_empty() {
        parts.push(Part::Literal(literal));
    }
    Ok(parts)
}

fn parse_width(s: &str) -> Option<(Option<usize>, Option<usize>)> {
    let one = |p: &str| -> Option<Option<usize>> {
        if p == "*" {
            Some(None)
        } else if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) {
            p.parse().ok().map(Some)
        } else {
            None
        }
    };
    match s.split_once('-') {
        Some((a, b)) => Some((one(a)?, one(b)?)),
        None => Some((one(s)?, None)),
    }
}

fn parse_marker(body: &str) -> XdmResult<Marker> {
    let mut chars = body.chars();
    let component = chars
        .next()
        .ok_or_else(|| bad_picture("a marker '[]' names no component"))?;
    if !"YMDdFWwHhPmsfZzCE".contains(component) {
        return Err(bad_picture(format!(
            "'{component}' is not a date or time component"
        )));
    }
    let rest = chars.as_str();
    let (presentation, min, max) = match rest.rfind(',') {
        Some(i) => {
            let (min, max) = parse_width(&rest[i + 1..])
                .ok_or_else(|| bad_picture(format!("invalid width in [{body}]")))?;
            if let (Some(a), Some(b)) = (min, max) {
                if b < a || a == 0 && b == 0 {
                    return Err(bad_picture(format!("invalid width in [{body}]")));
                }
            }
            if min == Some(0) || max == Some(0) {
                return Err(bad_picture(format!("invalid width in [{body}]")));
            }
            (&rest[..i], min, max)
        }
        None => (rest, None, None),
    };
    // A second modifier is `o`, `c` or `t`, possibly with `(...)` after it.
    let mut first = presentation.to_owned();
    let mut second = None;
    let mut variant = String::new();
    if let Some(open) = first.find('(') {
        if !first.ends_with(')') {
            return Err(bad_picture(format!("invalid modifier in [{body}]")));
        }
        variant = first[open + 1..first.len() - 1].to_owned();
        first.truncate(open);
    }
    if first.chars().count() >= 2 {
        if let Some(last @ ('o' | 'c' | 't')) = first.chars().last() {
            first.pop();
            second = Some(last);
        }
    } else if matches!(first.as_str(), "o" | "c" | "t") {
        return Err(bad_picture(format!("invalid modifier in [{body}]")));
    }
    Ok(Marker {
        component,
        first,
        second,
        variant,
        min,
        max,
    })
}

/// What a value offers to a picture.
struct Fields {
    v: DateTime,
    has_date: bool,
    has_time: bool,
    /// The name of the value's timezone at the `$place` given, if Urdr
    /// knows one.
    zone_name: Option<String>,
}

fn iso_weekday(v: &DateTime) -> u8 {
    let days = days_from_civil(v.year, v.month, v.day);
    let thursday = days_from_civil(1970, 1, 1);
    // 1970-01-01 was a Thursday; Monday is 1. The result is in 1..=7.
    ((days - thursday + 3).rem_euclid(7) + 1) as u8
}

fn day_of_year(v: &DateTime) -> i64 {
    days_from_civil(v.year, v.month, v.day) - days_from_civil(v.year, 1, 1) + 1
}

/// The Thursday of `v`'s ISO week, as (year, month, day).
fn thursday_of_week(v: &DateTime) -> (i64, u8, u8) {
    let days = days_from_civil(v.year, v.month, v.day);
    let thursday = days + 4 - i64::from(iso_weekday(v));
    urdr_xdm::datetime::civil_from_days(thursday)
}

/// The ISO week number: week 1 holds the year's first Thursday.
fn week_of_year(v: &DateTime) -> i64 {
    let (y, m, d) = thursday_of_week(v);
    let doy = days_from_civil(y, m, d) - days_from_civil(y, 1, 1);
    doy / 7 + 1
}

/// The week of the month: week 1 starts on the Monday of the week that
/// holds the month's first Thursday. Days before it belong to the last
/// week of the month before.
fn week_of_month(v: &DateTime) -> i64 {
    let first = DateTime { day: 1, ..*v };
    let first_weekday = i64::from(iso_weekday(&first));
    // Day of the month of the first Thursday, then of its Monday (may be < 1).
    let thursday = 1 + (4 - first_weekday).rem_euclid(7);
    let monday = thursday - 3;
    let day = i64::from(v.day);
    if day < monday {
        let (y, m) = if v.month == 1 {
            (v.year - 1, 12)
        } else {
            (v.year, v.month - 1)
        };
        let last = urdr_xsd_types::days_in_month(y, m);
        return week_of_month(&DateTime {
            year: y,
            month: m,
            day: last,
            ..*v
        });
    }
    (day - monday) / 7 + 1
}

/// `name` in the case the modifier asks for (`n`, `N` or `Nn`).
fn name_case(first: &str) -> Option<Case> {
    match first {
        "n" => Some(Case::Lower),
        "N" => Some(Case::Upper),
        "Nn" => Some(Case::Title),
        _ => None,
    }
}

/// English weekday abbreviations of four letters at most.
fn english_short_weekday(name: &str) -> Option<&'static str> {
    Some(match name {
        "Monday" => "Mon",
        "Tuesday" => "Tues",
        "Wednesday" => "Weds",
        "Thursday" => "Thur",
        "Friday" => "Fri",
        "Saturday" => "Sat",
        "Sunday" => "Sun",
        _ => return None,
    })
}

fn fit_name(name: &str, case: Case, m: &Marker) -> String {
    let mut name = name;
    if m.max
        .is_some_and(|max| max >= 4 && name.chars().count() > max)
    {
        if let Some(short) = english_short_weekday(name) {
            name = short;
        }
    }
    let mut s = case.apply(name);
    if let Some(max) = m.max {
        s = s.chars().take(max).collect();
    }
    // Padding to the minimum width is a recommendation ("should",
    // Functions and Operators 3.1, section 9.8.4). The a.m./p.m. marker
    // is left as it is, as other processors and the XSLT 3.0 test suite
    // have it (decision `tests-against-the-standard`).
    if let Some(min) = m.min
        && m.component != 'P'
    {
        while s.chars().count() < min {
            s.push(' ');
        }
    }
    s
}

struct Settings {
    lang: Lang,
    /// Whether a day marker came before the month: Czech then uses the
    /// genitive, as in "20. listopadu".
    day_before_month: bool,
}

fn format_component(m: &Marker, f: &Fields, s: &Settings) -> XdmResult<String> {
    let v = &f.v;
    let unavailable = || {
        XdmError::new(
            "FOFD1350",
            format!("the value has no '{}' component", m.component),
        )
    };
    let needs_date = "YMDdFWwE".contains(m.component);
    let needs_time = "HhPmsf".contains(m.component);
    if (needs_date && !f.has_date) || (needs_time && !f.has_time) {
        return Err(unavailable());
    }
    let default = match m.component {
        'F' | 'P' | 'C' | 'E' => "n",
        'm' | 's' => "01",
        'Z' | 'z' => "01:01",
        _ => "1",
    };
    let first = if m.first.is_empty() {
        // A timezone with a width and no presentation modifier: section
        // 9.8.4.6 does not say what the width means here. A greatest
        // width too small for hours and minutes asks for a shorter form,
        // as for other components: up to three it is the digits of the
        // hours, so `[z,2-2]` is `GMT-05`, with the minutes when they are
        // not zero (`GMT+05:30`). From four on, and with a least width
        // alone, it is hours and minutes as without a width (`[z,6-6]`
        // and `[z,2-6]` are `GMT-05:00`). Decision
        // `tests-against-the-standard`.
        match (m.component, m.max) {
            ('Z' | 'z', Some(1)) => "0",
            ('Z' | 'z', Some(2 | 3)) => "00",
            _ => default,
        }
    } else {
        m.first.as_str()
    };
    // Names.
    if let Some(case) = name_case(first) {
        let name = match m.component {
            'M' => Some(
                s.lang
                    .month(v.month, s.lang == Lang::Cs && s.day_before_month),
            ),
            'F' => Some(s.lang.weekday(iso_weekday(v))),
            'P' => Some(s.lang.half_day(v.hour >= 12)),
            'E' => Some(s.lang.era(v.year <= 0)),
            'C' => Some("AD"),
            _ => None,
        };
        if let Some(name) = name {
            return Ok(fit_name(name, case, m));
        }
    }
    let value: i64 = match m.component {
        'Y' => v.year.abs(),
        'M' => i64::from(v.month),
        'D' => i64::from(v.day),
        'd' => day_of_year(v),
        'F' => i64::from(iso_weekday(v)),
        'W' => week_of_year(v),
        'w' => week_of_month(v),
        'H' => i64::from(v.hour),
        'h' => match v.hour % 12 {
            0 => 12,
            h => i64::from(h),
        },
        'P' => i64::from(v.hour >= 12),
        'm' => i64::from(v.minute),
        's' => i64::from(v.second),
        'f' => return fraction(v.nanosecond, first, m),
        'Z' => {
            if let (Some(case), Some(name)) = (name_case(first), &f.zone_name) {
                return Ok(match case {
                    Case::Lower => name.to_lowercase(),
                    _ => name.clone(),
                });
            }
            return Ok(timezone(v.timezone, first, m.second, ""));
        }
        'z' => return Ok(timezone(v.timezone, first, m.second, "GMT")),
        'E' => i64::from(v.year <= 0),
        _ => 0,
    };
    let has_digit = first.chars().any(|c| digit_zero(c).is_some());
    let numbering = match Numbering::parse(first) {
        Some(n) => n,
        None if has_digit => {
            return Err(bad_picture(format!("invalid digit pattern {first:?}")));
        }
        None => Numbering::parse(default).unwrap_or_else(Numbering::decimal),
    };
    let (pattern_digits, mandatory) = match &numbering {
        Numbering::Digits(p) => (p.mandatory + p.optional, p.mandatory),
        _ => (0, 0),
    };
    let min = m.min.unwrap_or(mandatory);
    let mut value = u128::try_from(value).unwrap_or(0);
    if m.component == 'Y' {
        let max = m
            .max
            .or((m.min.is_none() && pattern_digits >= 2).then_some(pattern_digits));
        if let Some(max) = max {
            if let Some(p) = u32::try_from(max).ok().and_then(|e| 10u128.checked_pow(e)) {
                value %= p;
            }
        }
    }
    let ordinal = (m.second == Some('o')).then_some(m.variant.as_str());
    let words = match s.lang {
        Lang::De => WordLang::German,
        // Czech words are not offered; English stands in.
        Lang::En | Lang::Cs => WordLang::English,
    };
    Ok(numbering.format(value, min, ordinal, words))
}

/// Fractional seconds: digits after the point, truncated. The digit
/// pattern reads from the left (`001`, `1##`): its mandatory digits are
/// the least shown, all its digits the most.
fn fraction(nanos: u32, first: &str, m: &Marker) -> XdmResult<String> {
    let pattern = if first.chars().any(|c| digit_zero(c).is_some()) {
        Some(
            DigitPattern::parse_fraction(first)
                .ok_or_else(|| bad_picture(format!("invalid digit pattern {first:?}")))?,
        )
    } else {
        None
    };
    let (mut min, mut max) = match &pattern {
        Some(p) if p.mandatory + p.optional > 1 => (p.mandatory, Some(p.mandatory + p.optional)),
        Some(p) => (p.mandatory, None),
        None => (1, None),
    };
    if m.min.is_some() || m.max.is_some() {
        min = min.max(m.min.unwrap_or(1));
        max = m.max.map(|x| x.max(min));
    }
    let mut digits = format!("{nanos:09}");
    if let Some(max) = max {
        digits.truncate(max);
    }
    while digits.len() > min.max(1) && digits.ends_with('0') {
        digits.pop();
    }
    while digits.len() < min.max(1) {
        digits.push('0');
    }
    Ok(match pattern {
        Some(p) => p.format_fraction(&digits),
        None => digits,
    })
}

const MILITARY: &[u8; 25] = b"YXWVUTSRQPONZABCDEFGHIKLM";

/// A timezone offset as the modifier asks, after `prefix` (`GMT` for `z`).
fn timezone(tz: Option<i16>, first: &str, second: Option<char>, prefix: &str) -> String {
    let Some(tz) = tz else {
        return if first == "Z" {
            "J".into()
        } else {
            String::new()
        };
    };
    if first == "Z" {
        if tz % 60 == 0 && (-720..=720).contains(&tz) {
            // tz / 60 + 12 is in 0..=24.
            return char::from(MILITARY[(tz / 60 + 12) as usize]).to_string();
        }
        return offset(tz, "01:01", prefix);
    }
    if tz == 0 && second == Some('t') {
        return "Z".into();
    }
    if name_case(first).is_some() {
        return offset(tz, "01:01", prefix);
    }
    offset(tz, first, prefix)
}

fn offset(tz: i16, pattern: &str, prefix: &str) -> String {
    let sign = if tz < 0 { '-' } else { '+' };
    let (h, min) = (tz.unsigned_abs() / 60, tz.unsigned_abs() % 60);
    let zero = pattern.chars().find_map(digit_zero).unwrap_or(0x30);
    let digits: Vec<char> = pattern
        .chars()
        .filter(|c| digit_zero(*c).is_some())
        .collect();
    let sep = pattern.chars().find(|c| digit_zero(*c).is_none());
    let hour_digits = match sep {
        Some(s) => pattern.split(s).next().map_or(1, |p| p.chars().count()),
        None if digits.len() >= 3 => digits.len() - 2,
        None => digits.len(),
    };
    let hours = format!("{h:0hour_digits$}");
    let minutes_shown = sep.is_some() || digits.len() >= 3;
    let rest = match (minutes_shown, sep) {
        (true, Some(s)) => format!("{s}{min:02}"),
        (true, None) => format!("{min:02}"),
        (false, _) if min != 0 => format!(":{min:02}"),
        (false, _) => String::new(),
    };
    let native: String = format!("{sign}{hours}{rest}")
        .chars()
        .map(|c| match c.to_digit(10) {
            Some(d) => char::from_u32(zero + d).unwrap_or(c),
            None => c,
        })
        .collect();
    format!("{prefix}{native}")
}

fn format(args: &[Sequence], ty: AtomicType) -> XdmResult<Sequence> {
    let value = opt_typed(&args[0], ty)?;
    let picture = required_string(&args[1])?;
    let language = match args.get(2) {
        Some(a) => opt_string(a)?,
        None => None,
    };
    let calendar = match args.get(3) {
        Some(a) => opt_string(a)?,
        None => None,
    };
    let place = match args.get(4) {
        Some(place) => opt_string(place)?,
        None => None,
    };
    let Some(value) = value else {
        return Ok(Sequence::empty());
    };
    let Payload::DateTime(v) = value.payload() else {
        return Err(super::type_error(format!("expected {ty}")));
    };
    let (v, zone_name) = at_place(*v, ty != AtomicType::Time, place.as_deref())?;
    let mut out = String::new();
    if let Some(cal) = calendar.as_deref() {
        let cal = cal.trim();
        let cal = cal.strip_prefix("Q{}").unwrap_or(cal);
        let is_ncname = |s: &str| {
            s.chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
                && s.chars().all(|c| c.is_alphanumeric() || "_-.".contains(c))
        };
        let prefixed = cal
            .split_once(':')
            .is_some_and(|(p, l)| is_ncname(p) && is_ncname(l));
        if cal.starts_with("Q{") || prefixed {
            // A calendar in some namespace: not one Urdr knows.
            out.push_str("[Calendar: AD]");
        } else if !CALENDARS.contains(&cal) {
            return Err(bad_picture(format!("unknown calendar {cal:?}")));
        } else if cal != "AD" && cal != "ISO" {
            out.push_str("[Calendar: AD]");
        }
    }
    let lang = match language.as_deref() {
        None => Lang::En,
        Some(tag) => Lang::of(tag).unwrap_or_else(|| {
            out.push_str("[Language: en]");
            Lang::En
        }),
    };
    let parts = parse_picture(&picture)?;
    let mut day_before_month = false;
    let fields = Fields {
        v,
        has_date: ty != AtomicType::Time,
        has_time: ty != AtomicType::Date,
        zone_name,
    };
    for part in &parts {
        match part {
            Part::Literal(s) => out.push_str(s),
            Part::Marker(m) => {
                let settings = Settings {
                    lang,
                    day_before_month,
                };
                out.push_str(&format_component(m, &fields, &settings)?);
                if m.component == 'D' {
                    day_before_month = true;
                }
            }
        }
    }
    Ok(string(out))
}

/// The value as it is shown at `place` (F&O 3.1, section 9.8.4.8), with
/// the name of its timezone there. An IANA timezone name, such as
/// `America/New_York`, moves a value with a timezone to the time in force
/// there (from the IANA database); a country code, such as `us`, only
/// chooses the name. A place Urdr does not know changes nothing. A time of day without a date is in
/// standard time.
fn at_place(
    v: DateTime,
    has_date: bool,
    place: Option<&str>,
) -> XdmResult<(DateTime, Option<String>)> {
    let (Some(place), Some(tz)) = (place.map(str::trim), v.timezone) else {
        return Ok((v, None));
    };
    let utc = has_date.then(|| v.instant(0).0);
    let Some(zone) = super::time_zones::named(place) else {
        return Ok((v, super::time_zones::name(tz, utc, place)));
    };
    let (offset, name) = zone.at(utc);
    let shift = i128::from(offset - tz) * 60 * 1_000_000_000;
    let moved =
        crate::temporal::from_local_nanos(crate::temporal::local_nanos(&v) + shift, Some(offset))?;
    Ok((moved, Some(name)))
}

/// English words for `n`, for tests of this module.
#[cfg(test)]
fn english(n: u128) -> String {
    words(n, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use urdr_xdm::AtomicValue;
    use urdr_xsd_types::{NoPrefixes, parse};

    fn fmt(ty: AtomicType, value: &str, picture: &str, lang: Option<&str>) -> String {
        let v = parse(ty, value, &NoPrefixes).expect("valid");
        let mut args = vec![Sequence::one(v), string(picture)];
        if let Some(l) = lang {
            args.push(string(l));
            args.push(Sequence::empty());
            args.push(Sequence::empty());
        }
        match format(&args, ty) {
            Ok(s) => match s.get(0) {
                Some(urdr_xdm::Item::Atomic(a)) => a.as_str().unwrap_or_default().to_owned(),
                _ => String::new(),
            },
            Err(e) => e.code().to_owned(),
        }
    }

    #[test]
    fn english_dates() {
        let d = |p| fmt(AtomicType::Date, "2026-11-20", p, None);
        assert_eq!(d("[D1o] [MNn] [Y]"), "20th November 2026");
        assert_eq!(d("[FNn], [D01]/[M01]/[Y01]"), "Friday, 20/11/26");
        assert_eq!(d("[Dwo] [MNn,3-3]"), "twentieth Nov");
        assert_eq!(d("[d] [W] [w]"), "324 47 3");
        assert_eq!(d("[H]"), "FOFD1350");
        assert_eq!(d("[Q]"), "FOFD1340");
        assert_eq!(d("[[[Y]]]"), "[2026]");
        assert_eq!(english(21), "twenty-one");
    }

    #[test]
    fn times_and_timezones() {
        let t = |p| fmt(AtomicType::Time, "18:05:09.25+01:00", p, None);
        assert_eq!(t("[h]:[m01] [PN]"), "6:05 PM");
        assert_eq!(t("[H01]:[m]:[s].[f001]"), "18:05:09.250");
        assert_eq!(t("[Z]"), "+01:00");
        assert_eq!(t("[Z0]"), "+1");
        assert_eq!(t("[ZZ]"), "A");
        assert_eq!(t("[z]"), "GMT+01:00");
        // A greatest width under four, without a presentation modifier,
        // is the digits of the hours; from four on, and with a least
        // width alone, it is hours and minutes. Minutes that are not
        // zero are always written.
        assert_eq!(t("[z,1-1]"), "GMT+1");
        assert_eq!(t("[z,2-2]"), "GMT+01");
        assert_eq!(t("[z,*-2]"), "GMT+01");
        assert_eq!(t("[z,4-4]"), "GMT+01:00");
        assert_eq!(t("[z,6-6]"), "GMT+01:00");
        assert_eq!(t("[z,2-6]"), "GMT+01:00");
        assert_eq!(t("[z,2-*]"), "GMT+01:00");
        assert_eq!(t("[z,2]"), "GMT+01:00");
        assert_eq!(t("[Z,2-2]"), "+01");
        let half = |p| fmt(AtomicType::Time, "18:05:09-05:30", p, None);
        assert_eq!(half("[z,2-2]"), "GMT-05:30");
        assert_eq!(half("[z,1-1]"), "GMT-5:30");
        let utc = |p| fmt(AtomicType::Time, "18:05:09Z", p, None);
        assert_eq!(utc("[z,2-2]"), "GMT+00");
        // The a.m./p.m. marker is cut to the widest width and not padded
        // to the least; other names are padded.
        assert_eq!(t("[PN,3-3]"), "PM");
        assert_eq!(t("[Pn,4-8]"), "pm");
        assert_eq!(t("[PN,1-1]"), "P");
        let d = |p| fmt(AtomicType::Date, "2026-05-01", p, None);
        assert_eq!(d("[MNn,6-9]"), "May   ");
        assert_eq!(t("[Y]"), "FOFD1350");
    }

    #[test]
    fn czech_and_german_names() {
        let d = |p, l| fmt(AtomicType::Date, "2026-11-20", p, Some(l));
        assert_eq!(d("[D]. [Mn] [Y]", "cs"), "20. listopadu 2026");
        assert_eq!(d("[Mn] [Y]", "cs"), "listopad 2026");
        assert_eq!(d("[FNn] [D]. [MNn]", "de"), "Freitag 20. November");
        assert_eq!(d("[MNn]", "fr"), "[Language: en]November");
    }

    #[test]
    fn integers() {
        let v = AtomicValue::integer(42);
        let r = integer(&[Sequence::one(v), string("Ww")]).expect("formats");
        assert_eq!(
            r.get(0).and_then(|i| match i {
                urdr_xdm::Item::Atomic(a) => a.as_str().map(str::to_owned),
                _ => None,
            }),
            Some("Forty-Two".to_owned())
        );
    }
}
