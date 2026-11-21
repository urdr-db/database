//! Functions on strings (Functions and Operators 3.1, sections 5 to 7).
//! Positions and lengths count Unicode codepoints.

use std::sync::Arc;

use urdr_xdm::{AtomicValue, Item, Sequence, XdmError, XdmResult};
use urdr_xsd_regex::{Regex, RegexError};

use super::{
    Context, atomic_string, atomize, boolean, collation, integer, opt_atomic, opt_string,
    required_double, required_string, string, string_or_empty, string_value,
};

pub(super) fn call(
    local: &str,
    args: &[Sequence],
    cx: &dyn Context,
) -> Option<XdmResult<Sequence>> {
    Some(match local {
        "string" => match args[0].len() {
            0 => Ok(string("")),
            1 => args[0]
                .get(0)
                .map_or(Ok(string("")), |i| string_value(i).map(string)),
            _ => Err(super::type_error("fn:string takes at most one item")),
        },
        "string-length" => fn_string(&args[0]).map(|s| count(&s)),
        "normalize-space" => fn_string(&args[0]).map(|s| string(normalize_space(&s))),
        "concat" => concat(args),
        "string-join" => string_join(args),
        "substring" => substring(args),
        "contains" => with_collation(args, cx, |c, a, b| c.contains(a, b)),
        "starts-with" => with_collation(args, cx, |c, a, b| c.starts_with(a, b)),
        "ends-with" => with_collation(args, cx, |c, a, b| c.ends_with(a, b)),
        "substring-before" => substring_around(args, cx, true),
        "substring-after" => substring_around(args, cx, false),
        "upper-case" => string_or_empty(&args[0]).map(|s| string(s.to_uppercase())),
        "lower-case" => string_or_empty(&args[0]).map(|s| string(s.to_lowercase())),
        "translate" => translate(args),
        "codepoints-to-string" => codepoints_to_string(&args[0]),
        "string-to-codepoints" => string_or_empty(&args[0]).map(|s| {
            s.chars()
                .map(|c| Item::Atomic(AtomicValue::integer(i64::from(u32::from(c)))))
                .collect()
        }),
        "compare" => compare(args, cx),
        "codepoint-equal" => match (opt_string(&args[0]), opt_string(&args[1])) {
            (Ok(Some(a)), Ok(Some(b))) => Ok(boolean(a == b)),
            (Err(e), _) | (_, Err(e)) => Err(e),
            _ => Ok(Sequence::empty()),
        },
        "matches" => matches(args),
        "replace" => replace(args),
        "tokenize" => tokenize(args),
        "contains-token" => contains_token(args, cx),
        "normalize-unicode" => normalize_unicode(args),
        "collation-key" => collation_key(args, cx),
        _ => return None,
    })
}

/// `fn:contains-token($input, $token, $collation?)`: whether one of the
/// whitespace-separated tokens of the input strings equals the token,
/// under the collation.
fn contains_token(args: &[Sequence], cx: &dyn Context) -> XdmResult<Sequence> {
    let c = collation(args.get(2), cx)?;
    let token = required_string(&args[1])?;
    let token = token.trim_matches(is_xml_space);
    if token.is_empty() {
        return Ok(boolean(false));
    }
    for value in atomize(&args[0])? {
        let s = atomic_string(&value);
        if s.split(is_xml_space)
            .any(|t| !t.is_empty() && c.equals(t, token))
        {
            return Ok(boolean(true));
        }
    }
    Ok(boolean(false))
}

/// `fn:normalize-unicode($arg, $form?)`: NFC unless `$form` names
/// another form; an empty `$form` leaves the string as it is.
fn normalize_unicode(args: &[Sequence]) -> XdmResult<Sequence> {
    use urdr_collation::{NormalizationForm, normalize};
    let s = string_or_empty(&args[0])?;
    let form = match args.get(1) {
        None => NormalizationForm::Nfc,
        Some(f) => {
            let name = required_string(f)?;
            if name.trim().is_empty() {
                return Ok(string(s));
            }
            NormalizationForm::from_name(&name).ok_or_else(|| {
                XdmError::new(
                    "FOCH0003",
                    format!("'{}' is not a supported normalization form", name.trim()),
                )
            })?
        }
    };
    Ok(string(normalize(&s, form)))
}

/// `fn:collation-key($key, $collation?)`: an `xs:base64Binary` value
/// that is equal for two strings exactly when the collation finds them
/// equal, and orders as the collation orders them.
fn collation_key(args: &[Sequence], cx: &dyn Context) -> XdmResult<Sequence> {
    let c = collation(args.get(1), cx)?;
    let key = required_string(&args[0])?;
    let bytes: Arc<[u8]> = c.sort_key(&key).into();
    AtomicValue::new(
        urdr_xdm::AtomicType::Base64Binary,
        urdr_xdm::Payload::Binary(bytes),
    )
    .map(Sequence::one)
}

fn count(s: &str) -> Sequence {
    integer(i64::try_from(s.chars().count()).unwrap_or(i64::MAX))
}

/// `fn:string` of an `item()?` argument.
fn fn_string(arg: &Sequence) -> XdmResult<String> {
    match arg.len() {
        0 => Ok(String::new()),
        1 => arg.get(0).map_or(Ok(String::new()), string_value),
        _ => Err(super::type_error("expected at most one item")),
    }
}

fn is_xml_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

fn normalize_space(s: &str) -> String {
    s.split(is_xml_space)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn concat(args: &[Sequence]) -> XdmResult<Sequence> {
    let mut out = String::new();
    for a in args {
        if let Some(v) = opt_atomic(a)? {
            out.push_str(&atomic_string(&v));
        }
    }
    Ok(string(out))
}

fn string_join(args: &[Sequence]) -> XdmResult<Sequence> {
    let sep = match args.get(1) {
        Some(s) => required_string(s)?,
        None => Arc::from(""),
    };
    let parts: Vec<String> = atomize(&args[0])?.iter().map(atomic_string).collect();
    Ok(string(parts.join(&sep)))
}

fn substring(args: &[Sequence]) -> XdmResult<Sequence> {
    let s = string_or_empty(&args[0])?;
    let start = round(required_double(&args[1])?);
    let end = match args.get(2) {
        Some(l) => start + round(required_double(l)?),
        None => f64::INFINITY,
    };
    #[allow(clippy::cast_precision_loss)] // Strings beyond 2^53 codepoints are unreachable.
    let out: String = s
        .chars()
        .enumerate()
        .filter(|(i, _)| {
            let p = (*i + 1) as f64;
            p >= start && p < end
        })
        .map(|(_, c)| c)
        .collect();
    Ok(string(out))
}

fn round(d: f64) -> f64 {
    if d.is_finite() { (d + 0.5).floor() } else { d }
}

/// The forms of two strings that substring matching compares under the
/// function's collation: as they are for the codepoint collation, folded
/// for the fold collation. `FOCH0004` for a collation without collation
/// units (UCA, so far).
fn with_collation(
    args: &[Sequence],
    cx: &dyn Context,
    f: impl Fn(&urdr_collation::Collation, &str, &str) -> bool,
) -> XdmResult<Sequence> {
    let c = collation(args.get(2), cx)?;
    let a = string_or_empty(&args[0])?;
    let b = string_or_empty(&args[1])?;
    Ok(boolean(f(&c, &a, &b)))
}

fn substring_around(args: &[Sequence], cx: &dyn Context, before: bool) -> XdmResult<Sequence> {
    let c = collation(args.get(2), cx)?;
    let a = string_or_empty(&args[0])?;
    let b = string_or_empty(&args[1])?;
    let out = match c.find(&a, &b) {
        Some(r) if before => &a[..r.start],
        Some(r) => &a[r.end..],
        None => "",
    };
    Ok(string(out))
}

fn translate(args: &[Sequence]) -> XdmResult<Sequence> {
    let s = string_or_empty(&args[0])?;
    let from: Vec<char> = required_string(&args[1])?.chars().collect();
    let to: Vec<char> = required_string(&args[2])?.chars().collect();
    let out: String = s
        .chars()
        .filter_map(|c| match from.iter().position(|f| *f == c) {
            Some(i) => to.get(i).copied(),
            None => Some(c),
        })
        .collect();
    Ok(string(out))
}

fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

fn codepoints_to_string(arg: &Sequence) -> XdmResult<Sequence> {
    let mut out = String::new();
    for a in atomize(arg)? {
        let n = match a.payload() {
            urdr_xdm::Payload::Integer(i) => i.to_i64(),
            _ => return Err(super::type_error("expected integers")),
        };
        let c = n
            .and_then(|n| u32::try_from(n).ok())
            .and_then(char::from_u32)
            .filter(|c| is_xml_char(*c))
            .ok_or_else(|| {
                XdmError::new("FOCH0001", "the codepoint is not a valid XML character")
            })?;
        out.push(c);
    }
    Ok(string(out))
}

fn compare(args: &[Sequence], cx: &dyn Context) -> XdmResult<Sequence> {
    let c = collation(args.get(2), cx)?;
    let (Some(a), Some(b)) = (opt_string(&args[0])?, opt_string(&args[1])?) else {
        return Ok(Sequence::empty());
    };
    Ok(integer(match c.compare(&a, &b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }))
}

fn regex_error(e: &RegexError) -> XdmError {
    XdmError::new(e.code(), e.message())
}

fn regex(args: &[Sequence], at: usize) -> XdmResult<Regex> {
    let pattern = required_string(&args[at])?;
    let flags = match args.get(at + 1) {
        Some(f) => required_string(f)?,
        None => Arc::from(""),
    };
    Regex::new(&pattern, &flags).map_err(|e| regex_error(&e))
}

fn matches(args: &[Sequence]) -> XdmResult<Sequence> {
    let input = string_or_empty(&args[0])?;
    let re = regex(args, 1)?;
    re.is_match(&input)
        .map(boolean)
        .map_err(|e| regex_error(&e))
}

fn replace(args: &[Sequence]) -> XdmResult<Sequence> {
    let input = string_or_empty(&args[0])?;
    let replacement = required_string(&args[2])?;
    let pattern = required_string(&args[1])?;
    let flags = match args.get(3) {
        Some(f) => required_string(f)?,
        None => Arc::from(""),
    };
    let re = Regex::new(&pattern, &flags).map_err(|e| regex_error(&e))?;
    re.replace(&input, &replacement)
        .map(string)
        .map_err(|e| regex_error(&e))
}

fn tokenize(args: &[Sequence]) -> XdmResult<Sequence> {
    let input = string_or_empty(&args[0])?;
    if args.len() == 1 {
        return Ok(normalize_space(&input)
            .split(' ')
            .filter(|s| !s.is_empty())
            .map(|s| Item::Atomic(AtomicValue::string(s)))
            .collect());
    }
    let re = regex(args, 1)?;
    if input.is_empty() {
        return Ok(Sequence::empty());
    }
    let parts = re.tokenize(&input).map_err(|e| regex_error(&e))?;
    Ok(parts
        .into_iter()
        .map(|s| Item::Atomic(AtomicValue::string(s)))
        .collect())
}
