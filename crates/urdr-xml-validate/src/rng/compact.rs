//! The RELAX NG compact syntax (ISO/IEC 19757-2 Annex C), the `.rnc`
//! form TEI publishes beside `.rng`.
//!
//! A compact schema is translated into the XML syntax, as the
//! specification defines it, and read from there, so both forms share one
//! reader. Names are resolved here and written with an explicit `ns`;
//! annotations are checked and dropped.

use std::fmt::Write as _;

use urdr_xdm::{NodeHandle, XML_NAMESPACE};
use urdr_xml_parse::{ParseOptions, parse_tree};

use super::SchemaError;
use super::datatype::XSD_DATATYPES;
use super::syntax::RNG_NAMESPACE;

type R<T> = Result<T, SchemaError>;

const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns";

const KEYWORDS: &[&str] = &[
    "attribute",
    "default",
    "datatypes",
    "div",
    "element",
    "empty",
    "external",
    "grammar",
    "include",
    "inherit",
    "list",
    "mixed",
    "namespace",
    "notAllowed",
    "parent",
    "start",
    "string",
    "text",
    "token",
];

/// Translates a compact schema into a tree in XML syntax. `base` is the
/// schema's URI, for messages and relative references.
///
/// # Errors
/// [`SchemaError`] with the line and column of the first syntax error.
pub(super) fn to_xml(text: &str, base: Option<&str>) -> R<NodeHandle> {
    let xml = translate(text, base)?;
    let options = ParseOptions {
        base_uri: base,
        ..ParseOptions::default()
    };
    let tree = parse_tree(xml.as_bytes(), options).map_err(|e| SchemaError {
        message: format!("the schema translates to XML that is not well-formed: {e}"),
        location: base.map(str::to_owned),
    })?;
    Ok(tree.root_handle())
}

/// The XML syntax of a compact schema, as text.
pub(super) fn translate(text: &str, base: Option<&str>) -> R<String> {
    let tokens = Lexer::new(text, base).tokens()?;
    let mut p = Parser {
        toks: tokens,
        pos: 0,
        base: base.map(str::to_owned),
        namespaces: vec![("xml".into(), Some(XML_NAMESPACE.into()))],
        datatypes: vec![("xsd".into(), XSD_DATATYPES.into())],
        default_ns: None,
        default_declared: false,
    };
    let root = p.top_level()?;
    let mut out = String::new();
    root.write(&mut out);
    Ok(out)
}

// ---- lexing ----

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    /// An identifier or keyword; `true` when escaped with `\`, which
    /// makes a keyword an identifier.
    Id(String, bool),
    /// `prefix:local`.
    CName(String, String),
    /// `prefix:*`.
    NsName(String),
    /// One literal part; the parser joins parts with `~`.
    Lit(String),
    Punct(&'static str),
    Eof,
}

#[derive(Debug, Clone)]
struct Token {
    tok: Tok,
    line: usize,
    col: usize,
}

struct Lexer<'a> {
    chars: Vec<char>,
    /// Line and column of each char, for messages.
    pos: Vec<(usize, usize)>,
    /// Whether each char came from a `\x{…}` escape. Escapes are replaced
    /// before tokens are read, so an escaped char acts as the char itself,
    /// with one exception: an escaped newline may appear in a literal.
    escaped: Vec<bool>,
    i: usize,
    base: Option<&'a str>,
}

fn is_xml_char(c: char) -> bool {
    matches!(c as u32, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

fn is_name_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn is_name_char(c: char) -> bool {
    is_name_start(c) || c == '-' || c == '.' || c.is_alphanumeric() || (c as u32) == 0xB7
}

impl<'a> Lexer<'a> {
    /// Normalizes newlines, then replaces `\x{…}` escapes (section C.3).
    fn new(text: &str, base: Option<&'a str>) -> Lexer<'a> {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        Lexer {
            chars: text.chars().collect(),
            pos: Vec::new(),
            escaped: Vec::new(),
            i: 0,
            base,
        }
    }

    fn err(&self, at: (usize, usize), message: impl Into<String>) -> SchemaError {
        SchemaError {
            message: message.into(),
            location: Some(format!(
                "{}:{}:{}",
                self.base.unwrap_or("compact schema"),
                at.0,
                at.1
            )),
        }
    }

    fn unescape(&mut self) -> R<()> {
        let raw = std::mem::take(&mut self.chars);
        let mut out = Vec::with_capacity(raw.len());
        let (mut line, mut col) = (1, 1);
        let mut i = 0;
        while i < raw.len() {
            let at = (line, col);
            let c = raw[i];
            if c == '\\' && raw.get(i + 1) == Some(&'x') {
                let mut j = i + 1;
                while raw.get(j) == Some(&'x') {
                    j += 1;
                }
                if raw.get(j) == Some(&'{') {
                    let mut k = j + 1;
                    let mut hex = String::new();
                    while let Some(h) = raw.get(k).filter(|h| h.is_ascii_hexdigit()) {
                        hex.push(*h);
                        k += 1;
                    }
                    if hex.is_empty() || raw.get(k) != Some(&'}') {
                        return Err(self.err(at, "a \\x{…} escape needs hex digits and '}'"));
                    }
                    let ch = u32::from_str_radix(&hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .filter(|c| is_xml_char(*c))
                        .ok_or_else(|| {
                            self.err(at, format!("\\x{{{hex}}} is not an XML character"))
                        })?;
                    out.push(ch);
                    self.pos.push(at);
                    self.escaped.push(true);
                    col += k + 1 - i;
                    i = k + 1;
                    continue;
                }
            }
            if !is_xml_char(c) {
                return Err(self.err(at, "a character not allowed in XML"));
            }
            out.push(c);
            self.pos.push(at);
            self.escaped.push(false);
            if c == '\n' {
                line += 1;
                col = 1;
            } else {
                col += 1;
            }
            i += 1;
        }
        self.chars = out;
        Ok(())
    }

    fn at(&self) -> (usize, usize) {
        self.pos
            .get(self.i)
            .copied()
            .unwrap_or_else(|| self.pos.last().map_or((1, 1), |&(l, c)| (l, c + 1)))
    }

    fn peek(&self, k: usize) -> Option<char> {
        self.chars.get(self.i + k).copied()
    }

    /// The char at `k`, as written (`None` if it came from an escape).
    fn unescaped(&self, k: usize) -> Option<char> {
        if self.escaped.get(self.i + k).copied().unwrap_or(false) {
            None
        } else {
            self.peek(k)
        }
    }

    fn tokens(mut self) -> R<Vec<Token>> {
        self.unescape()?;
        let mut out = Vec::new();
        loop {
            // Whitespace and comments. A carriage return can only come
            // from an escape and is not whitespace.
            while let Some(c) = self.peek(0) {
                if matches!(c, ' ' | '\t' | '\n') {
                    self.i += 1;
                } else if c == '#' {
                    while self.peek(0).is_some() && self.peek(0) != Some('\n') {
                        self.i += 1;
                    }
                } else {
                    break;
                }
            }
            let (line, col) = self.at();
            let Some(c) = self.peek(0) else {
                out.push(Token {
                    tok: Tok::Eof,
                    line,
                    col,
                });
                return Ok(out);
            };
            let tok = if c == '"' || c == '\'' {
                self.literal(c)?
            } else if c == '\\' || is_name_start(c) {
                let escaped = c == '\\';
                if escaped {
                    self.i += 1;
                }
                let name = self.ncname()?;
                if !escaped && self.peek(0) == Some(':') {
                    if self.peek(1) == Some('*') {
                        self.i += 2;
                        Tok::NsName(name)
                    } else if self.peek(1).is_some_and(is_name_start) {
                        self.i += 1;
                        let local = self.ncname()?;
                        Tok::CName(name, local)
                    } else {
                        Tok::Id(name, escaped)
                    }
                } else {
                    Tok::Id(name, escaped)
                }
            } else {
                let two: String = (0..2).filter_map(|k| self.peek(k)).collect();
                let p = match two.as_str() {
                    "|=" => Some("|="),
                    "&=" => Some("&="),
                    ">>" => Some(">>"),
                    _ => None,
                };
                if let Some(p) = p {
                    self.i += 2;
                    Tok::Punct(p)
                } else {
                    let p = match c {
                        '=' => "=",
                        '{' => "{",
                        '}' => "}",
                        '(' => "(",
                        ')' => ")",
                        '[' => "[",
                        ']' => "]",
                        ',' => ",",
                        '&' => "&",
                        '|' => "|",
                        '?' => "?",
                        '*' => "*",
                        '+' => "+",
                        '-' => "-",
                        '~' => "~",
                        _ => {
                            return Err(
                                self.err((line, col), format!("unexpected character '{c}'"))
                            );
                        }
                    };
                    self.i += 1;
                    Tok::Punct(p)
                }
            };
            out.push(Token { tok, line, col });
        }
    }

    fn ncname(&mut self) -> R<String> {
        let at = self.at();
        let mut s = String::new();
        match self.peek(0) {
            Some(c) if is_name_start(c) => {
                s.push(c);
                self.i += 1;
            }
            _ => return Err(self.err(at, "expected a name")),
        }
        while let Some(c) = self.peek(0).filter(|c| is_name_char(*c)) {
            s.push(c);
            self.i += 1;
        }
        Ok(s)
    }

    fn literal(&mut self, q: char) -> R<Tok> {
        let at = self.at();
        let triple = self.peek(1) == Some(q) && self.peek(2) == Some(q);
        if triple {
            self.i += 3;
            let mut s = String::new();
            loop {
                match self.peek(0) {
                    None => return Err(self.err(at, "unterminated literal")),
                    Some(_)
                        if self.peek(0) == Some(q)
                            && self.peek(1) == Some(q)
                            && self.peek(2) == Some(q) =>
                    {
                        self.i += 3;
                        return Ok(Tok::Lit(s));
                    }
                    Some(c) => {
                        s.push(c);
                        self.i += 1;
                    }
                }
            }
        }
        self.i += 1;
        let mut s = String::new();
        loop {
            match self.peek(0) {
                None => return Err(self.err(at, "unterminated literal")),
                Some(_) if self.unescaped(0) == Some('\n') => {
                    return Err(self.err(at, "unterminated literal"));
                }
                Some(_) if self.peek(0) == Some(q) => {
                    self.i += 1;
                    return Ok(Tok::Lit(s));
                }
                Some(c) => {
                    s.push(c);
                    self.i += 1;
                }
            }
        }
    }
}

// ---- the XML being built ----

#[derive(Debug, Clone)]
enum X {
    Elem {
        name: &'static str,
        attrs: Vec<(String, String)>,
        children: Vec<X>,
    },
    Text(String),
}

fn el(name: &'static str, attrs: Vec<(String, String)>, children: Vec<X>) -> X {
    X::Elem {
        name,
        attrs,
        children,
    }
}

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            '\n' => out.push_str("&#10;"),
            '\t' => out.push_str("&#9;"),
            c => out.push(c),
        }
    }
}

impl X {
    fn write(&self, out: &mut String) {
        match self {
            X::Text(t) => escape(t, out),
            X::Elem {
                name,
                attrs,
                children,
            } => {
                let _ = write!(out, "<{name}");
                for (k, v) in attrs {
                    let _ = write!(out, " {k}=\"");
                    escape(v, out);
                    out.push('"');
                }
                if children.is_empty() {
                    out.push_str("/>");
                } else {
                    out.push('>');
                    for c in children {
                        c.write(out);
                    }
                    let _ = write!(out, "</{name}>");
                }
            }
        }
    }
}

// ---- parsing ----

/// What kind of pattern a particle is, for the rules on where it may
/// appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Other,
    Value,
    /// `datatype - pattern`, which cannot be repeated or combined.
    DataExcept,
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    base: Option<String>,
    /// Prefix to namespace URI; `None` for `inherit`.
    namespaces: Vec<(String, Option<String>)>,
    datatypes: Vec<(String, String)>,
    /// The default namespace: `None` for `inherit` (the default).
    default_ns: Option<String>,
    default_declared: bool,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos.min(self.toks.len() - 1)].tok
    }

    fn peek_at(&self, k: usize) -> &Tok {
        &self.toks[(self.pos + k).min(self.toks.len() - 1)].tok
    }

    fn next(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() - 1 {
            self.pos += 1;
        }
        t
    }

    fn err(&self, message: impl Into<String>) -> SchemaError {
        let t = &self.toks[self.pos.min(self.toks.len() - 1)];
        SchemaError {
            message: message.into(),
            location: Some(format!(
                "{}:{}:{}",
                self.base.as_deref().unwrap_or("compact schema"),
                t.line,
                t.col
            )),
        }
    }

    fn is_punct(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::Punct(q) if *q == p)
    }

    fn is_keyword(&self, k: &str) -> bool {
        matches!(self.peek(), Tok::Id(n, false) if n == k)
    }

    fn expect(&mut self, p: &str) -> R<()> {
        if self.is_punct(p) {
            self.next();
            Ok(())
        } else {
            Err(self.err(format!("expected '{p}'")))
        }
    }

    fn expect_keyword(&mut self, k: &str) -> R<()> {
        if self.is_keyword(k) {
            self.next();
            Ok(())
        } else {
            Err(self.err(format!("expected '{k}'")))
        }
    }

    /// A literal, with `~` joining parts.
    fn literal(&mut self) -> R<String> {
        let Tok::Lit(mut s) = self.next() else {
            return Err(self.err("expected a literal"));
        };
        while self.is_punct("~") {
            self.next();
            let Tok::Lit(more) = self.next() else {
                return Err(self.err("expected a literal after '~'"));
            };
            s.push_str(&more);
        }
        Ok(s)
    }

    fn identifier_or_keyword(&mut self) -> R<String> {
        match self.next() {
            Tok::Id(n, _) => Ok(n),
            _ => Err(self.err("expected a name")),
        }
    }

    /// An identifier: a name that is not a keyword unless escaped.
    fn identifier(&mut self) -> R<String> {
        match self.next() {
            Tok::Id(n, escaped) if escaped || !KEYWORDS.contains(&n.as_str()) => Ok(n),
            _ => Err(self.err("expected an identifier")),
        }
    }

    fn namespace(&self, prefix: &str) -> R<Option<String>> {
        self.namespaces
            .iter()
            .rev()
            .find(|(p, _)| p == prefix)
            .map(|(_, u)| u.clone())
            .ok_or_else(|| self.err(format!("the prefix '{prefix}' is not declared")))
    }

    // ---- declarations ----

    fn declarations(&mut self) -> R<()> {
        loop {
            if self.is_keyword("namespace") {
                self.next();
                let prefix = self.identifier_or_keyword()?;
                self.expect("=")?;
                let uri = self.namespace_uri()?;
                self.declare_namespace(prefix, uri)?;
            } else if self.is_keyword("default") {
                self.next();
                self.expect_keyword("namespace")?;
                let prefix = if self.is_punct("=") {
                    None
                } else {
                    Some(self.identifier_or_keyword()?)
                };
                self.expect("=")?;
                let uri = self.namespace_uri()?;
                if self.default_declared {
                    return Err(self.err("the default namespace is declared twice"));
                }
                self.default_declared = true;
                self.default_ns.clone_from(&uri);
                if let Some(p) = prefix {
                    self.declare_namespace(p, uri)?;
                }
            } else if self.is_keyword("datatypes") {
                self.next();
                let prefix = self.identifier_or_keyword()?;
                self.expect("=")?;
                let uri = self.literal()?;
                if prefix == "xml"
                    || self
                        .datatypes
                        .iter()
                        .any(|(p, _)| *p == prefix && p != "xsd")
                {
                    return Err(
                        self.err(format!("the datatypes prefix '{prefix}' is declared twice"))
                    );
                }
                self.datatypes.push((prefix, uri));
            } else {
                return Ok(());
            }
        }
    }

    fn namespace_uri(&mut self) -> R<Option<String>> {
        if self.is_keyword("inherit") {
            self.next();
            Ok(None)
        } else {
            Ok(Some(self.literal()?))
        }
    }

    fn declare_namespace(&mut self, prefix: String, uri: Option<String>) -> R<()> {
        if prefix == "xmlns" {
            return Err(self.err("the prefix 'xmlns' cannot be declared"));
        }
        if uri.as_deref() == Some(XMLNS_NAMESPACE) {
            return Err(self.err("the xmlns namespace cannot be declared"));
        }
        if (prefix == "xml") != (uri.as_deref() == Some(XML_NAMESPACE)) {
            return Err(self.err("only the prefix 'xml' is bound to the XML namespace"));
        }
        if prefix != "xml" && self.namespaces.iter().any(|(p, _)| *p == prefix) {
            return Err(self.err(format!("the prefix '{prefix}' is declared twice")));
        }
        self.namespaces.push((prefix, uri));
        Ok(())
    }

    // ---- top level ----

    fn top_level(&mut self) -> R<X> {
        self.declarations()?;
        let grammar = self.starts_grammar();
        let mut attrs = vec![("xmlns".to_owned(), RNG_NAMESPACE.to_owned())];
        for (p, u) in &self.namespaces {
            // XML 1.0 cannot bind a prefix to no namespace; names are
            // written with an explicit ns, so it is not needed.
            if let (Some(u), true) = (u, p != "xml" && !u.as_ref().is_some_and(String::is_empty)) {
                attrs.push((format!("xmlns:{p}"), u.clone()));
            }
        }
        if let Some(d) = &self.default_ns {
            attrs.push(("ns".into(), d.clone()));
        }
        let root = if grammar {
            let content = self.grammar_content(false)?;
            if !matches!(self.peek(), Tok::Eof) {
                return Err(self.err("expected a definition"));
            }
            el("grammar", attrs, content)
        } else {
            let (p, _, follow) = self.pattern_top()?;
            if follow {
                return Err(self.err("an annotation cannot follow the schema's pattern"));
            }
            if !matches!(self.peek(), Tok::Eof) {
                return Err(self.err("unexpected text after the pattern"));
            }
            match p {
                X::Elem {
                    name,
                    attrs: a,
                    children,
                } => {
                    let mut all = attrs;
                    for (k, v) in a {
                        if !all.iter().any(|(x, _)| *x == k) {
                            all.push((k, v));
                        }
                    }
                    el(name, all, children)
                }
                X::Text(_) => return Err(self.err("expected a pattern")),
            }
        };
        Ok(root)
    }

    /// Whether the schema is a list of definitions rather than a pattern.
    fn starts_grammar(&self) -> bool {
        let mut k = 0;
        // Skip a leading annotation.
        if matches!(self.peek_at(0), Tok::Punct("[")) {
            let mut depth = 0;
            loop {
                match self.peek_at(k) {
                    Tok::Punct("[") => depth += 1,
                    Tok::Punct("]") => {
                        depth -= 1;
                        if depth == 0 {
                            k += 1;
                            break;
                        }
                    }
                    Tok::Eof => return false,
                    _ => {}
                }
                k += 1;
            }
        }
        match self.peek_at(k) {
            Tok::Eof => true,
            Tok::Id(n, false) if matches!(n.as_str(), "start" | "div" | "include") => true,
            Tok::Id(..) | Tok::CName(..) => {
                matches!(self.peek_at(k + 1), Tok::Punct("=" | "|=" | "&=" | "["))
            }
            _ => false,
        }
    }

    fn grammar_content(&mut self, in_include: bool) -> R<Vec<X>> {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                Tok::Eof | Tok::Punct("}") => return Ok(out),
                _ => {}
            }
            self.annotations()?;
            if self.is_keyword("start") {
                self.next();
                let combine = self.assign()?;
                let (p, _, _) = self.pattern_top()?;
                out.push(el("start", combine, vec![p]));
            } else if self.is_keyword("div") {
                self.next();
                self.expect("{")?;
                let c = self.grammar_content(in_include)?;
                self.expect("}")?;
                out.push(el("div", Vec::new(), c));
            } else if self.is_keyword("include") && !in_include {
                self.next();
                let href = self.literal()?;
                let mut attrs = vec![("href".to_owned(), href)];
                attrs.extend(self.inherit()?);
                let children = if self.is_punct("{") {
                    self.next();
                    let c = self.grammar_content(true)?;
                    self.expect("}")?;
                    c
                } else {
                    Vec::new()
                };
                out.push(el("include", attrs, children));
            } else if matches!(self.peek(), Tok::Id(..) | Tok::CName(..))
                && matches!(self.peek_at(1), Tok::Punct("["))
            {
                // A grammar annotation element.
                self.annotation_element(true)?;
            } else {
                let name = self.identifier()?;
                let mut attrs = vec![("name".to_owned(), name)];
                attrs.extend(self.assign()?);
                let (p, _, _) = self.pattern_top()?;
                out.push(el("define", attrs, vec![p]));
            }
        }
    }

    fn assign(&mut self) -> R<Vec<(String, String)>> {
        match self.next() {
            Tok::Punct("=") => Ok(Vec::new()),
            Tok::Punct("|=") => Ok(vec![("combine".into(), "choice".into())]),
            Tok::Punct("&=") => Ok(vec![("combine".into(), "interleave".into())]),
            _ => Err(self.err("expected '=', '|=' or '&='")),
        }
    }

    /// `inherit = prefix`, or the default namespace, as an `ns` attribute.
    fn inherit(&mut self) -> R<Vec<(String, String)>> {
        let uri = if self.is_keyword("inherit") {
            self.next();
            self.expect("=")?;
            let p = self.identifier_or_keyword()?;
            self.namespace(&p)?
        } else {
            self.default_ns.clone()
        };
        Ok(uri.map(|u| vec![("ns".to_owned(), u)]).unwrap_or_default())
    }

    // ---- annotations ----

    /// Skips annotations `[ … ]`; returns whether they hold elements.
    fn annotations(&mut self) -> R<bool> {
        let mut elements = false;
        while self.is_punct("[") {
            self.next();
            let mut seen: Vec<(Option<String>, String)> = Vec::new();
            loop {
                match self.peek().clone() {
                    Tok::Punct("]") => {
                        self.next();
                        break;
                    }
                    Tok::CName(p, l) if matches!(self.peek_at(1), Tok::Punct("=")) => {
                        self.next();
                        self.next();
                        self.literal()?;
                        let ns = self.namespace(&p)?;
                        if p == "xmlns" {
                            return Err(self.err("an annotation attribute cannot be xmlns"));
                        }
                        match ns.as_deref() {
                            Some(XMLNS_NAMESPACE) | Some(RNG_NAMESPACE) | Some("") | None => {
                                return Err(self.err(format!(
                                    "'{p}:{l}' is not allowed as an annotation attribute"
                                )));
                            }
                            _ => {}
                        }
                        let key = (ns, l);
                        if seen.contains(&key) {
                            return Err(self.err("an annotation attribute is repeated"));
                        }
                        seen.push(key);
                    }
                    Tok::Id(..) | Tok::CName(..) => {
                        if matches!(self.peek_at(1), Tok::Punct("=")) {
                            return Err(self.err("annotation attributes need a prefix"));
                        }
                        self.annotation_element(true)?;
                        elements = true;
                    }
                    _ => return Err(self.err("expected an annotation")),
                }
            }
        }
        Ok(elements)
    }

    /// `name [ attributes, elements and literals ]`. `top` is true for
    /// elements directly inside an annotation, which cannot be RELAX NG
    /// elements.
    fn annotation_element(&mut self, top: bool) -> R<()> {
        let ns = match self.next() {
            Tok::Id(_, _) => None,
            Tok::CName(p, _) => self.namespace(&p)?,
            _ => return Err(self.err("expected an annotation element")),
        };
        if top && ns.as_deref() == Some(RNG_NAMESPACE) {
            return Err(self.err("an annotation cannot be a RELAX NG element"));
        }
        self.expect("[")?;
        let mut seen: Vec<(Option<String>, String)> = Vec::new();
        loop {
            match self.peek().clone() {
                Tok::Punct("]") => {
                    self.next();
                    return Ok(());
                }
                Tok::Lit(_) => {
                    self.literal()?;
                }
                Tok::Id(n, _) if matches!(self.peek_at(1), Tok::Punct("=")) => {
                    self.next();
                    self.next();
                    self.literal()?;
                    if n == "xmlns" {
                        return Err(self.err("an annotation attribute cannot be xmlns"));
                    }
                    let key = (Some(String::new()), n);
                    if seen.contains(&key) {
                        return Err(self.err("an annotation attribute is repeated"));
                    }
                    seen.push(key);
                }
                Tok::CName(p, l) if matches!(self.peek_at(1), Tok::Punct("=")) => {
                    self.next();
                    self.next();
                    self.literal()?;
                    let ns = self.namespace(&p)?;
                    if p == "xmlns" || ns.as_deref() == Some(XMLNS_NAMESPACE) {
                        return Err(self.err("an annotation attribute cannot be xmlns"));
                    }
                    let key = (ns.or(Some(String::new())), l);
                    if seen.contains(&key) {
                        return Err(self.err("an annotation attribute is repeated"));
                    }
                    seen.push(key);
                }
                Tok::Id(..) | Tok::CName(..) => self.annotation_element(false)?,
                _ => return Err(self.err("expected ']' to end the annotation element")),
            }
        }
    }

    /// `>> element[…]` annotations after a pattern; returns whether there
    /// were any.
    fn follow_annotations(&mut self) -> R<bool> {
        let mut any = false;
        while self.is_punct(">>") {
            self.next();
            self.annotation_element(true)?;
            any = true;
        }
        Ok(any)
    }

    // ---- patterns ----

    /// A whole pattern; returns it, its kind, and whether it ends with a
    /// follow annotation that has nothing to attach to.
    fn pattern_top(&mut self) -> R<(X, Kind, bool)> {
        let (first, kind, follow) = self.particle()?;
        let op = match self.peek() {
            Tok::Punct(p @ ("," | "&" | "|")) => *p,
            _ => return Ok((first, kind, follow)),
        };
        if kind == Kind::DataExcept {
            return Err(self.err("a data pattern with except cannot be combined"));
        }
        let mut items = vec![first];
        while self.is_punct(op) {
            self.next();
            let (p, k, _) = self.particle()?;
            if k == Kind::DataExcept {
                return Err(self.err("a data pattern with except cannot be combined"));
            }
            items.push(p);
        }
        if matches!(self.peek(), Tok::Punct("," | "&" | "|")) {
            return Err(self.err("use parentheses to mix ',', '&' and '|'"));
        }
        let name = match op {
            "," => "group",
            "&" => "interleave",
            _ => "choice",
        };
        Ok((el(name, Vec::new(), items), Kind::Other, false))
    }

    fn particle(&mut self) -> R<(X, Kind, bool)> {
        // Annotation elements before a value, such as the `## comments`
        // trang writes before each value of a choice, are dropped like any
        // other annotation.
        self.annotations()?;
        let (mut p, kind) = self.primary()?;
        if kind == Kind::DataExcept {
            let follow = self.follow_annotations()?;
            return Ok((p, kind, follow));
        }
        let mut kind = kind;
        if let Tok::Punct(s @ ("?" | "*" | "+")) = self.peek() {
            let name = match *s {
                "?" => "optional",
                "*" => "zeroOrMore",
                _ => "oneOrMore",
            };
            self.next();
            p = el(name, Vec::new(), vec![p]);
            kind = Kind::Other;
        }
        let follow = self.follow_annotations()?;
        Ok((p, kind, follow))
    }

    /// The name class of an element or attribute.
    fn name_class(&mut self, attribute: bool) -> R<X> {
        let first = self.name_class_primary(attribute, true)?;
        if !self.is_punct("|") {
            return Ok(first);
        }
        let mut items = vec![first];
        while self.is_punct("|") {
            self.next();
            items.push(self.name_class_primary(attribute, true)?);
        }
        Ok(el("choice", Vec::new(), items))
    }

    fn name_class_primary(&mut self, attribute: bool, allow_except: bool) -> R<X> {
        self.annotations()?;
        let nc = match self.next() {
            Tok::Id(n, _) => {
                let ns = if attribute {
                    Some(String::new())
                } else {
                    self.default_ns.clone()
                };
                name_element(ns, n)
            }
            Tok::CName(p, l) => {
                let ns = self.namespace(&p)?;
                name_element(ns, l)
            }
            Tok::NsName(p) => {
                let ns = self.namespace(&p)?;
                let mut attrs = Vec::new();
                if let Some(u) = ns {
                    attrs.push(("ns".to_owned(), u));
                }
                let except = self.name_class_except(attribute, allow_except)?;
                el("nsName", attrs, except)
            }
            Tok::Punct("*") => {
                let except = self.name_class_except(attribute, allow_except)?;
                el("anyName", Vec::new(), except)
            }
            Tok::Punct("(") => {
                let nc = self.name_class(attribute)?;
                self.expect(")")?;
                nc
            }
            _ => return Err(self.err("expected a name class")),
        };
        self.follow_annotations()?;
        Ok(nc)
    }

    fn name_class_except(&mut self, attribute: bool, allow: bool) -> R<Vec<X>> {
        if !self.is_punct("-") {
            return Ok(Vec::new());
        }
        if !allow {
            return Err(self.err("only one except is allowed"));
        }
        self.next();
        let inner = self.name_class_primary(attribute, false)?;
        Ok(vec![el("except", Vec::new(), vec![inner])])
    }

    fn braced(&mut self) -> R<X> {
        self.expect("{")?;
        let (p, _, _) = self.pattern_top()?;
        self.expect("}")?;
        Ok(p)
    }

    fn datatype(&mut self) -> R<Option<(String, String)>> {
        Ok(match self.peek().clone() {
            Tok::Id(n, false) if n == "string" || n == "token" => {
                self.next();
                Some((String::new(), n))
            }
            Tok::CName(p, l) => {
                self.next();
                let lib = self
                    .datatypes
                    .iter()
                    .rev()
                    .find(|(x, _)| *x == p)
                    .map(|(_, u)| u.clone())
                    .ok_or_else(|| {
                        self.err(format!("the datatypes prefix '{p}' is not declared"))
                    })?;
                Some((lib, l))
            }
            _ => None,
        })
    }

    fn value_attrs(&self, lib: Option<(String, String)>) -> Vec<(String, String)> {
        let mut attrs = Vec::new();
        if let Some((lib, ty)) = lib {
            attrs.push(("type".to_owned(), ty));
            attrs.push(("datatypeLibrary".to_owned(), lib));
        }
        if let Some(d) = &self.default_ns {
            attrs.push(("ns".to_owned(), d.clone()));
        }
        attrs
    }

    fn primary(&mut self) -> R<(X, Kind)> {
        if let Some(dt) = self.datatype()? {
            if matches!(self.peek(), Tok::Lit(_)) {
                let v = self.literal()?;
                return Ok((
                    el("value", self.value_attrs(Some(dt)), vec![X::Text(v)]),
                    Kind::Value,
                ));
            }
            let mut children = Vec::new();
            if self.is_punct("{") {
                self.next();
                while !self.is_punct("}") {
                    self.annotations()?;
                    let name = self.identifier_or_keyword()?;
                    self.expect("=")?;
                    let v = self.literal()?;
                    children.push(el("param", vec![("name".into(), name)], vec![X::Text(v)]));
                }
                self.next();
            }
            let mut kind = Kind::Other;
            if self.is_punct("-") {
                self.next();
                self.annotations()?;
                let (e, k) = self.primary()?;
                if k == Kind::DataExcept {
                    return Err(self.err("an except cannot itself have an except"));
                }
                self.follow_annotations()?;
                children.push(el("except", Vec::new(), vec![e]));
                kind = Kind::DataExcept;
            }
            let (lib, ty) = dt;
            return Ok((
                el(
                    "data",
                    vec![("type".into(), ty), ("datatypeLibrary".into(), lib)],
                    children,
                ),
                kind,
            ));
        }
        let t = self.next();
        let p = match t {
            Tok::Lit(_) => {
                self.pos -= 1;
                let v = self.literal()?;
                return Ok((
                    el("value", self.value_attrs(None), vec![X::Text(v)]),
                    Kind::Value,
                ));
            }
            Tok::Punct("(") => {
                let (p, kind, _) = self.pattern_top()?;
                self.expect(")")?;
                // In parentheses a data pattern with except is a primary
                // like any other and may be combined.
                let kind = if kind == Kind::DataExcept {
                    Kind::Other
                } else {
                    kind
                };
                return Ok((p, kind));
            }
            Tok::Id(n, false) => match n.as_str() {
                "element" | "attribute" => {
                    let nc = self.name_class(n == "attribute")?;
                    let body = self.braced()?;
                    el(
                        if n == "element" {
                            "element"
                        } else {
                            "attribute"
                        },
                        Vec::new(),
                        vec![nc, body],
                    )
                }
                "list" | "mixed" => {
                    let body = self.braced()?;
                    el(
                        if n == "list" { "list" } else { "mixed" },
                        Vec::new(),
                        vec![body],
                    )
                }
                "empty" => el("empty", Vec::new(), Vec::new()),
                "text" => el("text", Vec::new(), Vec::new()),
                "notAllowed" => el("notAllowed", Vec::new(), Vec::new()),
                "parent" => {
                    let name = self.identifier()?;
                    el("parentRef", vec![("name".into(), name)], Vec::new())
                }
                "external" => {
                    let href = self.literal()?;
                    let mut attrs = vec![("href".to_owned(), href)];
                    attrs.extend(self.inherit()?);
                    el("externalRef", attrs, Vec::new())
                }
                "grammar" => {
                    self.expect("{")?;
                    let c = self.grammar_content(false)?;
                    self.expect("}")?;
                    el("grammar", Vec::new(), c)
                }
                k if KEYWORDS.contains(&k) => {
                    return Err(self.err(format!("the keyword '{k}' cannot start a pattern")));
                }
                _ => el("ref", vec![("name".into(), n)], Vec::new()),
            },
            Tok::Id(n, true) => el("ref", vec![("name".into(), n)], Vec::new()),
            _ => return Err(self.err("expected a pattern")),
        };
        Ok((p, Kind::Other))
    }
}

/// `<name ns="…">local</name>`; no `ns` for an inherited namespace.
fn name_element(ns: Option<String>, local: String) -> X {
    let attrs = ns.map(|n| vec![("ns".to_owned(), n)]).unwrap_or_default();
    el("name", attrs, vec![X::Text(local)])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use super::*;

    #[test]
    fn simple_schemas_translate() {
        let x = translate("element foo { empty }", None).unwrap();
        assert_eq!(
            x,
            "<element xmlns=\"http://relaxng.org/ns/structure/1.0\"><name>foo</name><empty/></element>"
        );
        let x = translate("start = a\na = element a { text }", None).unwrap();
        assert!(x.starts_with("<grammar"), "{x}");
        assert!(x.contains("<define name=\"a\">"), "{x}");
    }

    #[test]
    fn syntax_errors_have_positions() {
        let e = translate("element foo {\n  empty, text | empty\n}", Some("s.rnc")).unwrap_err();
        assert!(
            e.location.as_deref().unwrap().starts_with("s.rnc:2:"),
            "{e:?}"
        );
        assert!(translate("element foo { \"x\ny\" }", None).is_err());
        assert!(translate("element foo { \"\\x{D800}\" }", None).is_err());
    }

    #[test]
    fn documentation_before_values_is_dropped() {
        // As trang writes TEI's choices of values.
        let x = translate(
            "namespace a = \"urn:x\"\nelement x { attribute t {\n  ## the first\n  \"a\"\n  | ## the second\n    \"b\"\n  | (string - [ a:x [] ] \"c\") } }",
            None,
        );
        let x = x.unwrap();
        assert!(x.contains("<value>a</value>"), "{x}");
        assert!(!x.contains("first"), "{x}");
    }
}
