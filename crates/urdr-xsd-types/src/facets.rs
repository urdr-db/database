//! Facets of the derived built-in types: value ranges of the integer
//! types and lexical patterns of the string types.

use urdr_xdm::{AtomicType, Integer};

use crate::{XdmResult, invalid};

fn is_name_start(c: char) -> bool {
    matches!(c,
        ':' | 'A'..='Z' | '_' | 'a'..='z'
        | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

fn is_name_char(c: char) -> bool {
    is_name_start(c)
        || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// XML `Name`.
pub fn is_name(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(is_name_start) && c.all(is_name_char)
}

/// XML `NCName`.
pub fn is_ncname(s: &str) -> bool {
    is_name(s) && !s.contains(':')
}

/// XML `Nmtoken`.
pub fn is_nmtoken(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_name_char)
}

/// `xs:language`: `[a-zA-Z]{1,8}(-[a-zA-Z0-9]{1,8})*`.
pub fn is_language(s: &str) -> bool {
    let mut parts = s.split('-');
    let first = parts.next().unwrap_or("");
    let ok = |p: &str, alpha_only: bool| {
        (1..=8).contains(&p.len())
            && p.bytes()
                .all(|b| b.is_ascii_alphabetic() || (!alpha_only && b.is_ascii_digit()))
    };
    ok(first, true) && parts.all(|p| ok(p, false))
}

/// Checks the facets of a string-derived type; `s` has had its whitespace
/// facet applied.
pub fn check_string(ty: AtomicType, s: &str) -> XdmResult<()> {
    let ok = match ty {
        AtomicType::Language => is_language(s),
        AtomicType::NmToken => is_nmtoken(s),
        AtomicType::Name => is_name(s),
        AtomicType::NcName | AtomicType::Id | AtomicType::IdRef | AtomicType::Entity => {
            is_ncname(s)
        }
        _ => true,
    };
    if ok { Ok(()) } else { Err(invalid(ty, s)) }
}

/// The value range of an integer type, as (min, max); `None` for unbounded.
pub fn integer_range(ty: AtomicType) -> (Option<i128>, Option<i128>) {
    match ty {
        AtomicType::NonPositiveInteger => (None, Some(0)),
        AtomicType::NegativeInteger => (None, Some(-1)),
        AtomicType::Long => (Some(i128::from(i64::MIN)), Some(i128::from(i64::MAX))),
        AtomicType::Int => (Some(i128::from(i32::MIN)), Some(i128::from(i32::MAX))),
        AtomicType::Short => (Some(i128::from(i16::MIN)), Some(i128::from(i16::MAX))),
        AtomicType::Byte => (Some(i128::from(i8::MIN)), Some(i128::from(i8::MAX))),
        AtomicType::NonNegativeInteger => (Some(0), None),
        AtomicType::UnsignedLong => (Some(0), Some(i128::from(u64::MAX))),
        AtomicType::UnsignedInt => (Some(0), Some(i128::from(u32::MAX))),
        AtomicType::UnsignedShort => (Some(0), Some(i128::from(u16::MAX))),
        AtomicType::UnsignedByte => (Some(0), Some(i128::from(u8::MAX))),
        AtomicType::PositiveInteger => (Some(1), None),
        _ => (None, None),
    }
}

/// Checks the range of an integer-derived type.
pub fn check_integer(ty: AtomicType, i: &Integer, lexical: &str) -> XdmResult<()> {
    let (min, max) = integer_range(ty);
    let v = i.to_i64().map(i128::from);
    let below = min.is_some_and(|m| match v {
        Some(v) => v < m,
        None => i.signum() < 0,
    });
    let above = max.is_some_and(|m| match v {
        Some(v) => v > m,
        None => i.signum() > 0 && !(m == i128::from(u64::MAX) && fits_u64(i)),
    });
    if below || above {
        Err(invalid(ty, lexical))
    } else {
        Ok(())
    }
}

fn fits_u64(i: &Integer) -> bool {
    use num_traits::ToPrimitive;
    i.to_bigint().to_u64().is_some()
}
