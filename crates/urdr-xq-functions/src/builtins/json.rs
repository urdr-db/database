//! `fn:parse-json` (Functions and Operators 3.1, section 17.5.1).
//!
//! The parser follows RFC 7159 strictly (`liberal` accepts nothing more).
//! JSON objects become maps with `xs:string` keys, arrays become arrays,
//! numbers `xs:double`, `null` the empty sequence. Strings are unescaped;
//! a character that XML cannot hold (`\u0000`, a lone surrogate) becomes
//! U+FFFD, or what the `fallback` function returns for its escape. With
//! `escape: true()`, special characters are written as JSON escapes
//! instead.

use urdr_xdm::{AtomicValue, Item, Sequence, XdmArray, XdmError, XdmMap, XdmResult};

/// One character of a JSON string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JChar {
    /// A character, written as itself or as an escape.
    Char(char),
    /// A lone surrogate, with its escape as written (`\uD800`).
    Lone(String),
}

/// The `fallback` option: given an escape (`\\u0000`), returns its
/// replacement.
pub type Fallback<'f> = dyn FnMut(&str) -> XdmResult<String> + 'f;

/// A parsed JSON value.
#[derive(Debug, Clone)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    /// The number as written.
    Number(String),
    String(Vec<JChar>),
    Array(Vec<Json>),
    Object(Vec<(Vec<JChar>, Json)>),
}

fn syntax(message: impl Into<String>) -> XdmError {
    XdmError::new("FOJS0001", message)
}

/// Deeper nesting is rejected rather than risking the stack.
const MAX_DEPTH: usize = 1000;

struct Parser<'a> {
    s: &'a [u8],
    text: &'a str,
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self
            .s
            .get(self.i)
            .is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.i += 1;
        }
    }

    fn literal(&mut self, word: &str) -> bool {
        if self.s[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> XdmResult<Json> {
        if depth > MAX_DEPTH {
            return Err(syntax("the JSON text is nested too deeply"));
        }
        self.ws();
        let Some(&c) = self.s.get(self.i) else {
            return Err(syntax("the JSON text ends early"));
        };
        match c {
            b'{' => {
                self.i += 1;
                let mut entries = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(Json::Object(entries));
                }
                loop {
                    self.ws();
                    if self.s.get(self.i) != Some(&b'"') {
                        return Err(syntax("expected a string key in a JSON object"));
                    }
                    let key = self.string()?;
                    self.ws();
                    if self.s.get(self.i) != Some(&b':') {
                        return Err(syntax("expected ':' in a JSON object"));
                    }
                    self.i += 1;
                    let value = self.value(depth + 1)?;
                    entries.push((key, value));
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(Json::Object(entries));
                        }
                        _ => return Err(syntax("expected ',' or '}' in a JSON object")),
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut members = Vec::new();
                self.ws();
                if self.s.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(Json::Array(members));
                }
                loop {
                    members.push(self.value(depth + 1)?);
                    self.ws();
                    match self.s.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(Json::Array(members));
                        }
                        _ => return Err(syntax("expected ',' or ']' in a JSON array")),
                    }
                }
            }
            b'"' => Ok(Json::String(self.string()?)),
            b't' if self.literal("true") => Ok(Json::Bool(true)),
            b'f' if self.literal("false") => Ok(Json::Bool(false)),
            b'n' if self.literal("null") => Ok(Json::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(syntax(format!(
                "unexpected character '{}' in JSON",
                self.text[self.i..].chars().next().unwrap_or('?')
            ))),
        }
    }

    fn number(&mut self) -> XdmResult<Json> {
        let start = self.i;
        let digits = |p: &mut Self| {
            let from = p.i;
            while p.s.get(p.i).is_some_and(u8::is_ascii_digit) {
                p.i += 1;
            }
            p.i - from
        };
        if self.s.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        let int_start = self.i;
        let n = digits(self);
        if n == 0 || (n > 1 && self.s[int_start] == b'0') {
            return Err(syntax("invalid number in JSON"));
        }
        if self.s.get(self.i) == Some(&b'.') {
            self.i += 1;
            if digits(self) == 0 {
                return Err(syntax("invalid number in JSON"));
            }
        }
        if matches!(self.s.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.s.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if digits(self) == 0 {
                return Err(syntax("invalid number in JSON"));
            }
        }
        Ok(Json::Number(self.text[start..self.i].to_owned()))
    }

    fn hex4(&mut self) -> XdmResult<u32> {
        let h = self
            .text
            .get(self.i..self.i + 4)
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| syntax("invalid \\u escape in JSON"))?;
        self.i += 4;
        u32::from_str_radix(h, 16).map_err(|_| syntax("invalid \\u escape in JSON"))
    }

    fn string(&mut self) -> XdmResult<Vec<JChar>> {
        self.i += 1; // the opening quote
        let mut out = Vec::new();
        loop {
            let rest = &self.text[self.i..];
            let Some(c) = rest.chars().next() else {
                return Err(syntax("unterminated string in JSON"));
            };
            match c {
                '"' => {
                    self.i += 1;
                    return Ok(out);
                }
                '\u{0}'..='\u{1F}' => {
                    return Err(syntax("a control character must be escaped in JSON"));
                }
                '\\' => {
                    self.i += 1;
                    let Some(&e) = self.s.get(self.i) else {
                        return Err(syntax("unterminated string in JSON"));
                    };
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{C}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let at = self.i - 2;
                            let u = self.hex4()?;
                            if (0xD800..0xDC00).contains(&u) {
                                // A high surrogate needs a low one next.
                                let save = self.i;
                                if self.s[self.i..].starts_with(b"\\u") {
                                    self.i += 2;
                                    let low = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&low) {
                                        let c = 0x10000 + ((u - 0xD800) << 10) + (low - 0xDC00);
                                        out.push(JChar::Char(
                                            char::from_u32(c).unwrap_or('\u{FFFD}'),
                                        ));
                                        continue;
                                    }
                                }
                                self.i = save;
                                out.push(JChar::Lone(self.text[at..save].to_owned()));
                                continue;
                            }
                            if (0xDC00..0xE000).contains(&u) {
                                out.push(JChar::Lone(self.text[at..self.i].to_owned()));
                                continue;
                            }
                            char::from_u32(u).unwrap_or('\u{FFFD}')
                        }
                        _ => return Err(syntax("invalid escape in a JSON string")),
                    };
                    out.push(JChar::Char(ch));
                }
                c => {
                    self.i += c.len_utf8();
                    out.push(JChar::Char(c));
                }
            }
        }
    }
}

/// Parses a whole JSON text.
pub(crate) fn parse(text: &str) -> XdmResult<Json> {
    let mut p = Parser {
        s: text.as_bytes(),
        text,
        i: 0,
    };
    // A byte order mark is not JSON, but is tolerated at the start.
    if text.starts_with('\u{FEFF}') {
        p.i = 3;
    }
    let v = p.value(0)?;
    p.ws();
    if p.i != p.s.len() {
        return Err(syntax("unexpected text after the JSON value"));
    }
    Ok(v)
}

/// Whether XML 1.0 can hold `c`.
fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)
}

/// How strings are turned into XDM strings.
pub(crate) struct StringRules<'f> {
    /// Write special characters as JSON escapes.
    pub escape: bool,
    /// Replaces a character XML cannot hold, given its escape.
    pub fallback: Option<&'f mut Fallback<'f>>,
}

impl StringRules<'_> {
    pub(crate) fn render(&mut self, s: &[JChar]) -> XdmResult<String> {
        let mut out = String::new();
        for c in s {
            match c {
                JChar::Char(c) if self.escape => match c {
                    '\\' => out.push_str("\\\\"),
                    '\u{8}' => out.push_str("\\b"),
                    '\u{C}' => out.push_str("\\f"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (*c as u32) < 0x20
                        || (0x7F..=0x9F).contains(&(*c as u32))
                        || !xml_char(*c) =>
                    {
                        out.push_str(&format!("\\u{:04X}", *c as u32));
                    }
                    c => out.push(*c),
                },
                JChar::Lone(e) if self.escape => {
                    out.push_str(&e.to_uppercase().replace("\\U", "\\u"))
                }
                JChar::Char(c) if xml_char(*c) => out.push(*c),
                JChar::Char(c) => {
                    let e = format!("\\u{:04X}", *c as u32);
                    out.push_str(&self.replacement(&e)?);
                }
                JChar::Lone(e) => {
                    let e = e.clone();
                    out.push_str(&self.replacement(&e)?);
                }
            }
        }
        Ok(out)
    }

    fn replacement(&mut self, escape: &str) -> XdmResult<String> {
        match self.fallback.as_mut() {
            Some(f) => f(escape),
            None => Ok("\u{FFFD}".into()),
        }
    }
}

/// How duplicate keys in an object are handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Duplicates {
    Reject,
    UseFirst,
    UseLast,
    /// Keep every entry (`json-to-xml` only).
    Retain,
}

/// The options of `parse-json` and `json-to-xml` other than `fallback`.
pub(crate) struct Options {
    pub escape: bool,
    pub duplicates: Duplicates,
    /// `validate` (`json-to-xml`).
    pub validate: bool,
}

/// An option's value, atomized as the function conversion rules require.
fn option_atom(m: &XdmMap, name: &str) -> XdmResult<Option<Vec<AtomicValue>>> {
    m.get(&AtomicValue::string(name))
        .map(super::atomize)
        .transpose()
}

pub(crate) fn option_bool(m: &XdmMap, name: &str) -> XdmResult<Option<bool>> {
    let Some(v) = option_atom(m, name)? else {
        return Ok(None);
    };
    let bad = || {
        XdmError::new(
            "XPTY0004",
            format!("the option '{name}' must be a single boolean"),
        )
    };
    match v.as_slice() {
        [a] => match a.payload() {
            urdr_xdm::Payload::Boolean(b) => Ok(Some(*b)),
            _ if a.type_annotation().primitive() == urdr_xdm::AtomicType::UntypedAtomic => {
                match a.as_str().unwrap_or_default().trim() {
                    "true" | "1" => Ok(Some(true)),
                    "false" | "0" => Ok(Some(false)),
                    _ => Err(XdmError::new(
                        "FORG0001",
                        format!("the option '{name}' is not a valid boolean"),
                    )),
                }
            }
            _ => Err(bad()),
        },
        _ => Err(bad()),
    }
}

/// Reads the options map. `for_xml` selects the `json-to-xml` defaults.
pub(crate) fn options(m: Option<&XdmMap>, for_xml: bool) -> XdmResult<Options> {
    let mut o = Options {
        escape: false,
        duplicates: if for_xml {
            Duplicates::Retain
        } else {
            Duplicates::UseFirst
        },
        validate: false,
    };
    let Some(m) = m else {
        return Ok(o);
    };
    option_bool(m, "liberal")?;
    if let Some(e) = option_bool(m, "escape")? {
        o.escape = e;
    }
    if for_xml && let Some(v) = option_bool(m, "validate")? {
        o.validate = v;
    }
    let duplicates = option_atom(m, "duplicates")?;
    if o.validate && duplicates.is_none() {
        // Validation rejects duplicate keys, so they are rejected first
        // (`FOJS0003`) by default.
        o.duplicates = Duplicates::Reject;
    }
    if let Some(d) = duplicates {
        let d = match d.as_slice() {
            [a] if super::is_stringish(a) => a.as_str().unwrap_or_default().to_owned(),
            _ => {
                return Err(XdmError::new(
                    "XPTY0004",
                    "the option 'duplicates' must be a string",
                ));
            }
        };
        o.duplicates = match (d.as_str(), for_xml) {
            ("reject", _) => Duplicates::Reject,
            ("use-first", _) => Duplicates::UseFirst,
            ("use-last", false) => Duplicates::UseLast,
            ("retain", true) if o.validate => {
                return Err(XdmError::new(
                    "FOJS0005",
                    "the options validate and duplicates 'retain' cannot be used together",
                ));
            }
            ("retain", true) => Duplicates::Retain,
            _ => {
                return Err(XdmError::new(
                    "FOJS0005",
                    format!("'{d}' is not a valid duplicates option"),
                ));
            }
        };
    }
    if let Some(f) = m.get(&AtomicValue::string("fallback")) {
        if o.escape {
            return Err(XdmError::new(
                "FOJS0005",
                "the options escape and fallback cannot be used together",
            ));
        }
        match (f.get(0), f.len()) {
            (Some(Item::Function(func)), 1) if func.arity() == 1 => {}
            _ => {
                return Err(XdmError::new(
                    "XPTY0004",
                    "the option 'fallback' must be a function of one argument",
                ));
            }
        }
    }
    Ok(o)
}

/// Converts parsed JSON to XDM values (the result of `parse-json`).
pub(crate) fn to_xdm(v: &Json, o: &Options, rules: &mut StringRules<'_>) -> XdmResult<Sequence> {
    Ok(match v {
        Json::Null => Sequence::empty(),
        Json::Bool(b) => Sequence::one(AtomicValue::boolean(*b)),
        Json::Number(n) => {
            let x: f64 = n
                .parse()
                .map_err(|_| syntax(format!("invalid number {n} in JSON")))?;
            Sequence::one(AtomicValue::double(x))
        }
        Json::String(s) => Sequence::one(AtomicValue::string(rules.render(s)?)),
        Json::Array(members) => {
            let mut a = XdmArray::new();
            for m in members {
                a.push(to_xdm(m, o, rules)?);
            }
            Sequence::one(Item::Array(a))
        }
        Json::Object(entries) => {
            let mut m = XdmMap::new();
            for (k, v) in entries {
                let key = AtomicValue::string(rules.render(k)?);
                if m.contains_key(&key) {
                    match o.duplicates {
                        Duplicates::Reject => {
                            return Err(XdmError::new(
                                "FOJS0003",
                                format!(
                                    "the key \"{}\" appears twice in a JSON object",
                                    key.as_str().unwrap_or_default()
                                ),
                            ));
                        }
                        Duplicates::UseFirst | Duplicates::Retain => continue,
                        Duplicates::UseLast => {}
                    }
                }
                let value = to_xdm(v, o, rules)?;
                m.insert(key, value);
            }
            Sequence::one(Item::Map(m))
        }
    })
}

/// `fn:parse-json` without a fallback function (the evaluator handles
/// calls with one).
pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    if local != "parse-json" {
        return None;
    }
    Some((|| {
        let Some(text) = super::opt_string(&args[0])? else {
            return Ok(Sequence::empty());
        };
        let map = match args.get(1) {
            Some(o) => Some(one_map(o)?),
            None => None,
        };
        parse_json(&text, map.as_ref(), None)
    })())
}

/// The single map of an options argument.
pub(crate) fn one_map(arg: &Sequence) -> XdmResult<XdmMap> {
    match (arg.get(0), arg.len()) {
        (Some(Item::Map(m)), 1) => Ok(m.clone()),
        _ => Err(XdmError::new(
            "XPTY0004",
            "the options must be a single map",
        )),
    }
}

/// `fn:parse-json($text, $options)`, with the `fallback` function given
/// as a closure.
///
/// # Errors
/// `FOJS0001` for a syntax error, `FOJS0003` for a rejected duplicate key,
/// `FOJS0005` and `XPTY0004` for invalid options.
pub fn parse_json<'f>(
    text: &str,
    options: Option<&XdmMap>,
    fallback: Option<&'f mut Fallback<'f>>,
) -> XdmResult<Sequence> {
    let o = self::options(options, false)?;
    let v = parse(text)?;
    let mut rules = StringRules {
        escape: o.escape,
        fallback,
    };
    to_xdm(&v, &o, &mut rules)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn one(text: &str) -> Item {
        parse_json(text, None, None)
            .unwrap()
            .get(0)
            .cloned()
            .unwrap()
    }

    #[test]
    fn values() {
        let Item::Map(m) = one(r#"{"a": [1, true, null, "xé😀"], "b": {}}"#) else {
            panic!()
        };
        let Some(a) = m.get(&AtomicValue::string("a")) else {
            panic!()
        };
        let Some(Item::Array(a)) = a.get(0) else {
            panic!()
        };
        assert_eq!(a.len(), 4);
        assert!(a.get(2).unwrap().is_empty());
        let s = a.get(3).unwrap().get(0).cloned().unwrap();
        assert_eq!(
            s.as_atomic().and_then(AtomicValue::as_str),
            Some("xé\u{1F600}")
        );
    }

    #[test]
    fn errors() {
        for bad in [
            "", "{", "[1,]", "01", "1.", "\"\t\"", "[1] 2", "{'a':1}", "tru",
        ] {
            assert_eq!(
                parse_json(bad, None, None).unwrap_err().code(),
                "FOJS0001",
                "{bad}"
            );
        }
    }

    #[test]
    fn invalid_characters() {
        let s = |t: &str| {
            one(t)
                .as_atomic()
                .and_then(AtomicValue::as_str)
                .map(str::to_owned)
                .unwrap()
        };
        assert_eq!(s(r#""a\u0000b""#), "a\u{FFFD}b");
        assert_eq!(s(r#""\ud800""#), "\u{FFFD}");
        let mut m = XdmMap::new();
        m.insert(
            AtomicValue::string("escape"),
            Sequence::one(AtomicValue::boolean(true)),
        );
        let r = parse_json(r#""a\\b\u0001\/""#, Some(&m), None).unwrap();
        assert_eq!(
            r.get(0)
                .and_then(Item::as_atomic)
                .and_then(AtomicValue::as_str),
            Some("a\\\\b\\u0001/")
        );
    }
}
