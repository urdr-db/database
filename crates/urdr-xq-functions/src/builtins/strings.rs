//! Functions on strings (Functions and Operators 3.1, sections 5 to 7).
//! Positions and lengths count Unicode codepoints.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use urdr_xdm::{AtomicValue, Item, Payload, Sequence, XdmError, XdmResult};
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
        "string-length" => fn_shared_string(&args[0]).map(|s| count(&s)),
        "normalize-space" => fn_shared_string(&args[0]).map(|s| string(normalize_space(s))),
        "concat" => concat(args),
        "string-join" => string_join(args),
        "substring" => substring(args),
        "contains" => with_collation(args, cx, |c, a, b| c.contains(a, b)),
        "starts-with" => with_collation(args, cx, |c, a, b| c.starts_with(a, b)),
        "ends-with" => with_collation(args, cx, |c, a, b| c.ends_with(a, b)),
        "substring-before" => substring_around(args, cx, true),
        "substring-after" => substring_around(args, cx, false),
        "upper-case" => string_or_empty(&args[0]).map(|s| string(upper_case(s))),
        "lower-case" => string_or_empty(&args[0]).map(|s| string(lower_case(s))),
        "translate" => translate(args),
        "codepoints-to-string" => codepoints_to_string(&args[0], cx.xml11()),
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
        // The parameter is an xs:string?, so a map or function item fails
        // atomization (FOTY0013) rather than lacking a string value.
        1 => match arg.get(0) {
            Some(Item::Function(_) | Item::Map(_)) => Err(XdmError::new(
                "FOTY0013",
                "a function item cannot be atomized",
            )),
            // A node is atomized, so an element of element-only content
            // has no value to take (FOTY0012), unlike in the forms without
            // an argument, which take `fn:string(.)`.
            Some(i @ Item::Node(_)) => {
                let mut values = Vec::new();
                super::atomize_item(i, &mut values)?;
                match values.as_slice() {
                    [] => Ok(String::new()),
                    [v] => Ok(urdr_xsd_types::to_string(v)),
                    _ => Err(super::type_error("expected at most one item")),
                }
            }
            i => i.map_or(Ok(String::new()), string_value),
        },
        _ => Err(super::type_error("expected at most one item")),
    }
}

/// [`fn_string`] of an argument, without a copy when it is a string
/// already, which it usually is.
fn fn_shared_string(arg: &Sequence) -> XdmResult<Arc<str>> {
    if let [Item::Atomic(a)] = arg.as_slice()
        && let Payload::String(s) = a.payload()
    {
        return Ok(Arc::clone(s));
    }
    fn_string(arg).map(Arc::from)
}

fn is_xml_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// `s` with its whitespace normalized: as it is when there is nothing to
/// change, which is the usual case, and built in one pass otherwise.
fn normalize_space(s: Arc<str>) -> Arc<str> {
    // The whitespace characters are ASCII, so the bytes say it.
    let b = s.as_bytes();
    let normal = b.first() != Some(&b' ')
        && b.last() != Some(&b' ')
        && !b.iter().any(|c| matches!(c, b'\t' | b'\n' | b'\r'))
        && !b.windows(2).any(|w| w == b"  ");
    if normal {
        return s;
    }
    let mut out = String::with_capacity(s.len());
    for word in s.split(is_xml_space).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    Arc::from(out)
}

/// `fn:lower-case`: the string itself when it has nothing to change.
fn lower_case(s: Arc<str>) -> Arc<str> {
    if !s.is_ascii() {
        return Arc::from(s.to_lowercase());
    }
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        Arc::from(s.to_ascii_lowercase())
    } else {
        s
    }
}

/// `fn:upper-case`: the string itself when it has nothing to change.
fn upper_case(s: Arc<str>) -> Arc<str> {
    if !s.is_ascii() {
        return Arc::from(s.to_uppercase());
    }
    if s.bytes().any(|b| b.is_ascii_lowercase()) {
        Arc::from(s.to_ascii_uppercase())
    } else {
        s
    }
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
    let values = atomize(&args[0])?;
    // One string is the result as it is.
    if let [one] = values.as_slice()
        && let Payload::String(s) = one.payload()
    {
        return Ok(string(Arc::clone(s)));
    }
    let mut out = String::new();
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            out.push_str(&sep);
        }
        match value.payload() {
            Payload::String(s) => out.push_str(s),
            _ => out.push_str(&atomic_string(value)),
        }
    }
    Ok(string(out))
}

fn substring(args: &[Sequence]) -> XdmResult<Sequence> {
    let s = string_or_empty(&args[0])?;
    let start = round(required_double(&args[1])?);
    let end = match args.get(2) {
        Some(l) => start + round(required_double(l)?),
        None => f64::INFINITY,
    };
    // The characters at the positions `p` with `start <= p < end` are
    // one run of the string: where it begins and where it ends.
    let (mut from, mut to) = (None, s.len());
    for (i, (at, _)) in s.char_indices().enumerate() {
        #[allow(clippy::cast_precision_loss)] // Strings beyond 2^53 codepoints are unreachable.
        let p = (i + 1) as f64;
        if p >= end {
            to = at;
            break;
        }
        if from.is_none() && p >= start && p < end {
            from = Some(at);
        }
    }
    Ok(match from {
        None => string(""),
        // The whole string is the argument itself.
        Some(0) if to == s.len() => string(s),
        Some(from) => string(&s[from..to]),
    })
}

fn round(d: f64) -> f64 {
    if !d.is_finite() {
        return d;
    }
    // A whole number, the usual argument, is its own rounding.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::float_cmp
    )]
    if d.abs() < 9.0e15 && (d as i64) as f64 == d {
        return d;
    }
    (d + 0.5).floor()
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
    let c = units_collation(args.get(2), cx)?;
    let a = string_or_empty(&args[0])?;
    let b = string_or_empty(&args[1])?;
    Ok(boolean(f(&c, &a, &b)))
}

/// The collation argument of a function that matches parts of strings,
/// which must support collation units (`FOCH0004`).
fn units_collation(
    arg: Option<&Sequence>,
    cx: &dyn Context,
) -> XdmResult<urdr_collation::Collation> {
    let c = collation(arg, cx)?;
    if c.supports_collation_units() {
        Ok(c)
    } else {
        Err(XdmError::new(
            "FOCH0004",
            format!("the collation {} cannot match parts of strings", c.uri()),
        ))
    }
}

fn substring_around(args: &[Sequence], cx: &dyn Context, before: bool) -> XdmResult<Sequence> {
    let c = units_collation(args.get(2), cx)?;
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

/// `Char` of XML 1.0, or of XML 1.1 (`xml11`), which adds the C0 controls
/// other than NUL.
fn is_xml_char(c: char, xml11: bool) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
        || (xml11 && matches!(c, '\u{1}'..='\u{1F}'))
}

fn codepoints_to_string(arg: &Sequence, xml11: bool) -> XdmResult<Sequence> {
    let mut out = String::new();
    for a in atomize(arg)? {
        let n = match a.payload() {
            urdr_xdm::Payload::Integer(i) => i.to_i64(),
            _ => return Err(super::type_error("expected integers")),
        };
        let c = n
            .and_then(|n| u32::try_from(n).ok())
            .and_then(char::from_u32)
            .filter(|c| is_xml_char(*c, xml11))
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

/// Most compiled regular expressions each thread keeps for reuse.
const KEPT_REGEXES: usize = 64;

/// Compiled regular expressions by pattern and flags.
type Kept = HashMap<(Arc<str>, Arc<str>), Rc<Regex>>;

thread_local! {
    /// Compiled regular expressions by pattern and flags. A query calls a
    /// regular-expression function once per item, nearly always with the
    /// same pattern, and compiling a pattern can take far longer than
    /// matching it: `[^\p{L}\p{N}]+` takes about 0.35 ms to compile and
    /// about a microsecond to match a short text.
    static REGEXES: RefCell<Kept> = RefCell::new(HashMap::new());
}

/// The compiled regular expressions of every thread, by pattern and
/// flags: where a thread that has not compiled a pattern looks before
/// it compiles it. A query that divides its work between threads starts
/// them as it goes, and each would otherwise compile every pattern of
/// the query again.
static SHARED: std::sync::Mutex<Option<Shared>> = std::sync::Mutex::new(None);

/// What [`SHARED`] holds.
type Shared = HashMap<(Arc<str>, Arc<str>), Regex>;

/// Most compiled regular expressions the threads keep together.
const SHARED_REGEXES: usize = 256;

/// `pattern` with `flags` compiled, from the ones any thread compiled
/// before, or compiled now and kept for the others.
fn shared(key: &(Arc<str>, Arc<str>)) -> Result<Regex, RegexError> {
    let lock = || {
        SHARED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if let Some(re) = lock().as_ref().and_then(|kept| kept.get(key)) {
        return Ok(re.clone());
    }
    // Compiled outside the lock: two threads may compile one pattern at
    // the same time, and both get the same thing.
    let re = Regex::new(&key.0, &key.1)?;
    let mut kept = lock();
    let kept = kept.get_or_insert_with(HashMap::new);
    if kept.len() >= SHARED_REGEXES {
        kept.clear();
    }
    kept.insert(key.clone(), re.clone());
    Ok(re)
}

/// `pattern` with `flags`, compiled, or taken from the ones this thread
/// compiled before, or another thread did ([`shared`]). A compiled
/// pattern matches the same way each time, so reusing it changes no
/// result.
pub(super) fn compiled(pattern: &Arc<str>, flags: &Arc<str>) -> Result<Rc<Regex>, RegexError> {
    let key = (pattern.clone(), flags.clone());
    if let Some(re) = REGEXES.with(|kept| kept.borrow().get(&key).cloned()) {
        return Ok(re);
    }
    let re = Rc::new(shared(&key)?);
    REGEXES.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.len() >= KEPT_REGEXES {
            kept.clear();
        }
        kept.insert(key, re.clone());
    });
    Ok(re)
}

fn regex(args: &[Sequence], at: usize) -> XdmResult<Rc<Regex>> {
    let pattern = required_string(&args[at])?;
    let flags = match args.get(at + 1) {
        Some(f) => required_string(f)?,
        None => Arc::from(""),
    };
    compiled(&pattern, &flags).map_err(|e| regex_error(&e))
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
    let re = compiled(&pattern, &flags).map_err(|e| regex_error(&e))?;
    re.replace(&input, &replacement)
        .map(string)
        .map_err(|e| regex_error(&e))
}

fn tokenize(args: &[Sequence]) -> XdmResult<Sequence> {
    let input = string_or_empty(&args[0])?;
    if args.len() == 1 {
        return Ok(input
            .split(is_xml_space)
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;

    #[test]
    fn compiled_patterns_are_reused_per_pattern_and_flags() {
        let s = |v: &str| Arc::<str>::from(v);
        let a = compiled(&s("[^\\p{L}]+"), &s("")).unwrap();
        let again = compiled(&s("[^\\p{L}]+"), &s("")).unwrap();
        assert!(Rc::ptr_eq(&a, &again));
        // Other flags are another pattern.
        let i = compiled(&s("[^\\p{L}]+"), &s("i")).unwrap();
        assert!(!Rc::ptr_eq(&a, &i));
        assert_eq!(a.replace("a, b", " ").unwrap(), "a b");
        // Errors are not kept, and come back the same each time.
        for _ in 0..2 {
            assert_eq!(compiled(&s("("), &s("")).unwrap_err().code(), "FORX0002");
            assert_eq!(compiled(&s("a"), &s("z")).unwrap_err().code(), "FORX0001");
        }
        // The cache stays bounded, and patterns compiled again still work.
        for n in 0..3 * KEPT_REGEXES {
            let re = compiled(&s(&format!("x{{{n}}}")), &s("")).unwrap();
            assert!(re.is_match(&"x".repeat(n)).unwrap());
        }
        assert!(REGEXES.with(|kept| kept.borrow().len()) <= KEPT_REGEXES);
        let back = compiled(&s("[^\\p{L}]+"), &s("")).unwrap();
        assert_eq!(back.replace("a, b", " ").unwrap(), "a b");
    }

    /// A pattern one thread compiled is there for a thread started
    /// later, and the table they share stays bounded.
    #[test]
    fn a_pattern_another_thread_compiled_is_not_compiled_again() {
        let s = |v: &str| Arc::<str>::from(v);
        let key = (s("shared-[0-9]+-only-here"), s("i"));
        let held = |key: &(Arc<str>, Arc<str>)| {
            SHARED
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|kept| kept.contains_key(key))
        };
        assert!(!held(&key));
        let there = key.clone();
        std::thread::spawn(move || {
            let re = compiled(&there.0, &there.1).unwrap();
            assert!(re.is_match("SHARED-12-only-here").unwrap());
        })
        .join()
        .unwrap();
        assert!(held(&key));
        let re = compiled(&key.0, &key.1).unwrap();
        assert!(re.is_match("shared-7-only-here").unwrap());
        for n in 0..2 * SHARED_REGEXES {
            compiled(&s(&format!("y{{{n}}}")), &s("")).unwrap();
        }
        assert!(SHARED.lock().unwrap().as_ref().unwrap().len() <= SHARED_REGEXES);
    }
    /// The one string of a sequence.
    fn text(result: &Sequence) -> String {
        match result.as_slice() {
            [Item::Atomic(a)] => atomic_string(a),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn substring_takes_the_characters_whose_positions_are_in_the_range() {
        // The rule of section 5.4.3, character by character.
        let by_rule = |s: &str, start: f64, length: Option<f64>| -> String {
            let round = |d: f64| if d.is_finite() { (d + 0.5).floor() } else { d };
            let start = round(start);
            let end = length.map_or(f64::INFINITY, |l| start + round(l));
            #[allow(clippy::cast_precision_loss)]
            s.chars()
                .enumerate()
                .filter(|(i, _)| ((*i + 1) as f64) >= start && ((*i + 1) as f64) < end)
                .map(|(_, c)| c)
                .collect()
        };
        let numbers = [
            f64::NAN,
            f64::NEG_INFINITY,
            -3.0,
            -0.5,
            -0.0,
            0.0,
            0.4,
            0.5,
            1.0,
            1.5,
            2.0,
            2.5,
            3.0,
            5.0,
            6.0,
            100.0,
            1.0e18,
            f64::INFINITY,
        ];
        for s in [
            "",
            "a",
            "12345",
            "h\u{e9}llo w\u{f6}rld",
            "\u{1d11e}x\u{1d11e}",
        ] {
            for start in numbers {
                for length in std::iter::once(None).chain(numbers.into_iter().map(Some)) {
                    let mut args = vec![
                        Sequence::one(AtomicValue::string(s)),
                        Sequence::one(AtomicValue::double(start)),
                    ];
                    args.extend(length.map(|l| Sequence::one(AtomicValue::double(l))));
                    assert_eq!(
                        text(&substring(&args).unwrap()),
                        by_rule(s, start, length),
                        "substring({s:?}, {start}, {length:?})"
                    );
                }
            }
        }
        // Whole numbers as a query writes them.
        let args = [
            Sequence::one(AtomicValue::string("motor car")),
            Sequence::one(AtomicValue::integer(6)),
        ];
        assert_eq!(text(&substring(&args).unwrap()), " car");
    }

    #[test]
    fn normalize_space_and_the_cases_give_what_the_plain_forms_give() {
        let plain = |s: &str| {
            s.split(is_xml_space)
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        };
        for s in [
            "",
            " ",
            "a",
            "a b",
            " a",
            "a ",
            "a  b",
            "a\tb",
            "a\nb",
            "a\r\nb",
            "\t a \n b  c \r",
            // A no-break space is not XML whitespace.
            "a\u{a0} b",
            "\u{a0}",
            "\u{e9}t\u{e9}  l\u{e0}",
        ] {
            assert_eq!(&*normalize_space(Arc::from(s)), plain(s), "{s:?}");
        }
        for s in [
            "",
            "abc",
            "ABC",
            "aBc 1 \t",
            "Stra\u{df}e",
            "\u{38c}\u{3a3}\u{39f}\u{3a3}",
            "\u{130}x",
            "\u{fb01}",
            "\u{e9}",
        ] {
            assert_eq!(&*lower_case(Arc::from(s)), s.to_lowercase(), "{s:?}");
            assert_eq!(&*upper_case(Arc::from(s)), s.to_uppercase(), "{s:?}");
        }
        // A string with nothing to change is given back, not copied.
        let same: Arc<str> = Arc::from("already lower 1");
        assert!(Arc::ptr_eq(&lower_case(Arc::clone(&same)), &same));
        let same: Arc<str> = Arc::from("ALREADY UPPER 1");
        assert!(Arc::ptr_eq(&upper_case(Arc::clone(&same)), &same));
    }

    #[test]
    fn string_join_joins_the_strings_of_any_atomic_values() {
        let join = |items: Vec<AtomicValue>, separator: Option<&str>| {
            let mut args = vec![items.into_iter().map(Item::Atomic).collect::<Sequence>()];
            args.extend(separator.map(|s| Sequence::one(AtomicValue::string(s))));
            string_join(&args).map(|r| {
                let [Item::Atomic(a)] = r.as_slice() else {
                    panic!("{r:?}")
                };
                (
                    atomic_string(a),
                    a.type_annotation() == urdr_xdm::AtomicType::String,
                )
            })
        };
        let s = AtomicValue::string;
        assert_eq!(join(vec![], None).unwrap(), (String::new(), true));
        assert_eq!(join(vec![], Some(", ")).unwrap(), (String::new(), true));
        assert_eq!(
            join(vec![s("a")], Some(", ")).unwrap(),
            ("a".to_owned(), true)
        );
        // One untyped value comes back as a string.
        assert_eq!(
            join(vec![AtomicValue::untyped("u")], None).unwrap(),
            ("u".to_owned(), true)
        );
        assert_eq!(
            join(vec![AtomicValue::integer(7)], Some("-")).unwrap(),
            ("7".to_owned(), true)
        );
        assert_eq!(
            join(
                vec![
                    s("a"),
                    AtomicValue::integer(7),
                    s(""),
                    AtomicValue::untyped("u")
                ],
                Some("-")
            )
            .unwrap(),
            ("a-7--u".to_owned(), true)
        );
        assert_eq!(
            join(vec![s("a"), s("b")], None).unwrap(),
            ("ab".to_owned(), true)
        );
        // The separator is one string.
        let two = [
            Sequence::one(s("a")),
            [s(","), s(";")]
                .into_iter()
                .map(Item::Atomic)
                .collect::<Sequence>(),
        ];
        assert_eq!(string_join(&two).unwrap_err().code(), "XPTY0004");
    }
}
