//! Parsing the XSD/XPath regular-expression dialect and writing it out in
//! the syntax of the `regex` and `fancy-regex` crates.
//!
//! The dialect is XML Schema's (Part 2, appendix F) with the XPath
//! additions of *Functions and Operators 3.1*, section 5.6.1: `^` and `$`
//! anchors, non-capturing groups `(?:...)`, reluctant quantifiers and
//! back-references.

use crate::RegexError;
use crate::blocks::block;

/// Parsed pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Node {
    Alt(Vec<Node>),
    Concat(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
        lazy: bool,
    },
    Group {
        capture: bool,
        node: Box<Node>,
    },
    Backref(usize),
    Class(Class),
    Dot,
    Start,
    End,
    Char(char),
}

/// A character class: `[...]`, an escape such as `\d`, or one of them with
/// a subtraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Class {
    negated: bool,
    items: Vec<Item>,
    subtract: Option<Box<Class>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    Range(char, char),
    Escape(Escape, bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Escape {
    /// `\d`
    Digit,
    /// `\s`
    Space,
    /// `\w`
    Word,
    /// `\i`
    NameStart,
    /// `\c`
    NameChar,
    /// `\p{Lu}`
    Category(String),
    /// `\p{IsBasicLatin}`
    Block(Vec<(u32, u32)>),
}

/// General categories XML Schema allows in `\p{...}`.
const CATEGORIES: &[&str] = &[
    "L", "Lu", "Ll", "Lt", "Lm", "Lo", "M", "Mn", "Mc", "Me", "N", "Nd", "Nl", "No", "P", "Pc",
    "Pd", "Ps", "Pe", "Pi", "Pf", "Po", "Z", "Zs", "Zl", "Zp", "S", "Sm", "Sc", "Sk", "So", "C",
    "Cc", "Cf", "Co", "Cn",
];

/// XML 1.0 (fifth edition) `NameStartChar`.
const NAME_START: &[(u32, u32)] = &[
    (0x3A, 0x3A),
    (0x41, 0x5A),
    (0x5F, 0x5F),
    (0x61, 0x7A),
    (0xC0, 0xD6),
    (0xD8, 0xF6),
    (0xF8, 0x2FF),
    (0x370, 0x37D),
    (0x37F, 0x1FFF),
    (0x200C, 0x200D),
    (0x2070, 0x218F),
    (0x2C00, 0x2FEF),
    (0x3001, 0xD7FF),
    (0xF900, 0xFDCF),
    (0xFDF0, 0xFFFD),
    (0x10000, 0xEFFFF),
];

/// XML 1.0 (fifth edition) `NameChar` beyond `NameStartChar`.
const NAME_EXTRA: &[(u32, u32)] = &[
    (0x2D, 0x2E),
    (0x30, 0x39),
    (0xB7, 0xB7),
    (0x300, 0x36F),
    (0x203F, 0x2040),
];

fn bad(message: impl Into<String>) -> RegexError {
    RegexError::new("FORX0002", message)
}

/// Removes whitespace outside character classes (the `x` flag).
pub(crate) fn strip_whitespace(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut depth = 0usize;
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                out.push(c);
                if let Some(n) = chars.next() {
                    if depth == 0 && matches!(n, ' ' | '\t' | '\n' | '\r') {
                        // `\ ` loses its space and the backslash escapes
                        // whatever follows.
                        continue;
                    }
                    out.push(n);
                }
            }
            '[' => {
                depth += 1;
                out.push(c);
            }
            ']' if depth > 0 => {
                depth -= 1;
                out.push(c);
            }
            ' ' | '\t' | '\n' | '\r' if depth == 0 => {}
            _ => out.push(c),
        }
    }
    out
}

pub(crate) struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    /// Capturing groups opened so far.
    groups: usize,
    /// Groups whose closing parenthesis has been seen.
    closed: Vec<bool>,
    /// The plain XML Schema dialect: no anchors (`^` and `$` are ordinary
    /// characters), no non-capturing groups, reluctant quantifiers or
    /// back-references.
    xsd: bool,
    _src: &'a str,
}

/// The parsed pattern and its number of capturing groups.
pub(crate) struct Parsed {
    pub(crate) node: Node,
    pub(crate) groups: usize,
    pub(crate) has_backrefs: bool,
}

impl<'a> Parser<'a> {
    pub(crate) fn parse(src: &'a str, xsd: bool) -> Result<Parsed, RegexError> {
        let mut p = Parser {
            chars: src.chars().collect(),
            pos: 0,
            groups: 0,
            closed: Vec::new(),
            xsd,
            _src: src,
        };
        let node = p.alternation(0)?;
        if let Some(c) = p.peek() {
            return Err(bad(format!("unexpected '{c}' at position {}", p.pos)));
        }
        let has_backrefs = contains_backref(&node);
        Ok(Parsed {
            node,
            groups: p.groups,
            has_backrefs,
        })
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn alternation(&mut self, depth: usize) -> Result<Node, RegexError> {
        if depth > 200 {
            return Err(bad("the regular expression is nested too deeply"));
        }
        let mut branches = vec![self.branch(depth)?];
        while self.eat('|') {
            branches.push(self.branch(depth)?);
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap_or(Node::Concat(Vec::new()))
        } else {
            Node::Alt(branches)
        })
    }

    fn branch(&mut self, depth: usize) -> Result<Node, RegexError> {
        let mut pieces = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let atom = self.atom(depth)?;
            pieces.push(self.quantified(atom)?);
        }
        Ok(Node::Concat(pieces))
    }

    fn number(&mut self) -> Option<u32> {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        let s: String = self.chars[start..self.pos].iter().collect();
        // Counts beyond u32 are clamped; the engine rejects them as too big.
        Some(s.parse().unwrap_or(u32::MAX))
    }

    fn quantified(&mut self, atom: Node) -> Result<Node, RegexError> {
        let (min, max) = match self.peek() {
            Some('?') => (0, Some(1)),
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('{') => {
                self.pos += 1;
                let Some(min) = self.number() else {
                    return Err(bad("a quantifier needs a number after '{'"));
                };
                let max = if self.eat(',') {
                    self.number()
                } else {
                    Some(min)
                };
                if !self.eat('}') {
                    return Err(bad("a quantifier must end with '}'"));
                }
                if max.is_some_and(|m| m < min) {
                    return Err(bad(format!(
                        "in a quantifier {{{min},{}}} the maximum is below the minimum",
                        max.unwrap_or(0)
                    )));
                }
                self.pos -= 1;
                (min, max)
            }
            _ => return Ok(atom),
        };
        self.pos += 1;
        let lazy = !self.xsd && self.eat('?');
        if matches!(self.peek(), Some('?' | '*' | '+' | '{')) {
            return Err(bad("a quantifier cannot follow a quantifier"));
        }
        Ok(Node::Repeat {
            node: Box::new(atom),
            min,
            max,
            lazy,
        })
    }

    fn atom(&mut self, depth: usize) -> Result<Node, RegexError> {
        let Some(c) = self.next() else {
            return Err(bad("unexpected end of the regular expression"));
        };
        match c {
            '(' => {
                let capture = if self.peek() == Some('?') {
                    if self.peek_at(1) == Some(':') && !self.xsd {
                        self.pos += 2;
                        false
                    } else if self.xsd {
                        return Err(bad("'(?' is not allowed in an XML Schema pattern"));
                    } else {
                        return Err(bad("'(?' must start a non-capturing group '(?:'"));
                    }
                } else {
                    true
                };
                let index = if capture {
                    self.groups += 1;
                    self.closed.push(false);
                    Some(self.groups)
                } else {
                    None
                };
                let node = self.alternation(depth + 1)?;
                if !self.eat(')') {
                    return Err(bad("missing ')'"));
                }
                if let Some(i) = index {
                    self.closed[i - 1] = true;
                }
                Ok(Node::Group {
                    capture,
                    node: Box::new(node),
                })
            }
            '.' => Ok(Node::Dot),
            '^' | '$' if self.xsd => Ok(Node::Char(c)),
            '^' => Ok(Node::Start),
            '$' => Ok(Node::End),
            '[' => Ok(Node::Class(self.class_expr(depth)?)),
            '\\' => self.escape_atom(),
            '?' | '*' | '+' | '{' => Err(bad(format!("'{c}' has nothing to quantify"))),
            ')' | '}' | ']' => Err(bad(format!("unescaped '{c}'"))),
            _ => Ok(Node::Char(c)),
        }
    }

    fn escape_atom(&mut self) -> Result<Node, RegexError> {
        match self.peek() {
            Some(d @ '1'..='9') if !self.xsd => {
                self.pos += 1;
                let mut n = d as usize - '0' as usize;
                // As many digits as still name an existing group.
                while let Some(next) = self.peek().and_then(|c| c.to_digit(10)) {
                    let m = n * 10 + next as usize;
                    if m > self.groups {
                        break;
                    }
                    n = m;
                    self.pos += 1;
                }
                if n > self.groups || !self.closed[n - 1] {
                    return Err(bad(format!(
                        "the back-reference \\{n} refers to a group that is not closed before it"
                    )));
                }
                Ok(Node::Backref(n))
            }
            _ => match self.escape(false)? {
                Item::Range(c, _) => Ok(Node::Char(c)),
                item => Ok(Node::Class(Class {
                    negated: false,
                    items: vec![item],
                    subtract: None,
                })),
            },
        }
    }

    /// An escape after `\`, inside or outside a class.
    fn escape(&mut self, in_class: bool) -> Result<Item, RegexError> {
        let Some(c) = self.next() else {
            return Err(bad("the regular expression ends with '\\'"));
        };
        let single = |ch| Ok(Item::Range(ch, ch));
        match c {
            'n' => single('\n'),
            'r' => single('\r'),
            't' => single('\t'),
            '\\' | '|' | '.' | '?' | '*' | '+' | '(' | ')' | '{' | '}' | '-' | '[' | ']' | '^'
            | '$' => single(c),
            'd' | 'D' => Ok(Item::Escape(Escape::Digit, c == 'D')),
            's' | 'S' => Ok(Item::Escape(Escape::Space, c == 'S')),
            'w' | 'W' => Ok(Item::Escape(Escape::Word, c == 'W')),
            'i' | 'I' => Ok(Item::Escape(Escape::NameStart, c == 'I')),
            'c' | 'C' => Ok(Item::Escape(Escape::NameChar, c == 'C')),
            'p' | 'P' => {
                if !self.eat('{') {
                    return Err(bad(format!("'\\{c}' must be followed by '{{'")));
                }
                let start = self.pos;
                while self.peek().is_some_and(|ch| ch != '}') {
                    self.pos += 1;
                }
                let name: String = self.chars[start..self.pos].iter().collect();
                if !self.eat('}') {
                    return Err(bad(format!("missing '}}' after '\\{c}{{{name}'")));
                }
                let escape = if let Some(b) = name.strip_prefix("Is") {
                    match block(b) {
                        Some(ranges) => Escape::Block(ranges),
                        // XML Schema 1.1 allows block names it does not
                        // know, matching every character.
                        None if self.xsd && !b.is_empty() => Escape::Block(vec![(0, 0x10_FFFF)]),
                        None => return Err(bad(format!("unknown Unicode block '{name}'"))),
                    }
                } else if CATEGORIES.contains(&name.as_str()) {
                    Escape::Category(name)
                } else {
                    return Err(bad(format!("unknown character category '{name}'")));
                };
                Ok(Item::Escape(escape, c == 'P'))
            }
            '0'..='9' if in_class => Err(bad("a back-reference cannot appear in a class")),
            _ => Err(bad(format!("'\\{c}' is not a valid escape"))),
        }
    }

    /// After `[`.
    fn class_expr(&mut self, depth: usize) -> Result<Class, RegexError> {
        if depth > 200 {
            return Err(bad("the regular expression is nested too deeply"));
        }
        let negated = self.eat('^');
        let mut items = Vec::new();
        let mut subtract = None;
        loop {
            let Some(c) = self.peek() else {
                return Err(bad("missing ']'"));
            };
            match c {
                ']' => {
                    if items.is_empty() {
                        return Err(bad("a character class cannot be empty"));
                    }
                    self.pos += 1;
                    break;
                }
                '-' if self.peek_at(1) == Some('[') => {
                    if items.is_empty() {
                        return Err(bad("nothing to subtract from"));
                    }
                    self.pos += 2;
                    subtract = Some(Box::new(self.class_expr(depth + 1)?));
                    if !self.eat(']') {
                        return Err(bad("a class subtraction must end the class"));
                    }
                    break;
                }
                '[' => return Err(bad("'[' must be escaped in a character class")),
                '-' => {
                    // XML Schema 1.0 lets '-' stand for itself where it
                    // cannot start a range or a subtraction, as in `[a-c-x]`;
                    // In XML Schema 1.1 an unescaped '-' cannot start a
                    // range, as in `[--z]`.
                    if self.xsd
                        && self.peek_at(1) == Some('-')
                        && !matches!(self.peek_at(2), None | Some(']' | '['))
                    {
                        return Err(bad("a range cannot start with an unescaped '-'"));
                    }
                    self.pos += 1;
                    items.push(Item::Range('-', '-'));
                }
                _ => {
                    let first = self.class_char()?;
                    let is_single = matches!(first, Item::Range(..));
                    if is_single
                        && self.peek() == Some('-')
                        && !matches!(self.peek_at(1), Some(']' | '['))
                    {
                        self.pos += 1;
                        if self.xsd && self.peek() == Some('-') {
                            return Err(bad("a range cannot end with an unescaped '-'"));
                        }
                        let last = self.class_char()?;
                        let (Item::Range(a, _), Item::Range(b, _)) = (&first, &last) else {
                            return Err(bad("a range must be between two characters"));
                        };
                        if a > b {
                            return Err(bad(format!("the range {a}-{b} is out of order")));
                        }
                        items.push(Item::Range(*a, *b));
                    } else {
                        items.push(first);
                    }
                }
            }
        }
        Ok(Class {
            negated,
            items,
            subtract,
        })
    }

    /// One character or escape inside a class.
    fn class_char(&mut self) -> Result<Item, RegexError> {
        match self.next() {
            Some('\\') => self.escape(true),
            Some('[') => Err(bad("'[' must be escaped in a character class")),
            Some(c) => Ok(Item::Range(c, c)),
            None => Err(bad("missing ']'")),
        }
    }
}

fn contains_backref(n: &Node) -> bool {
    match n {
        Node::Backref(_) => true,
        Node::Alt(v) | Node::Concat(v) => v.iter().any(contains_backref),
        Node::Repeat { node, .. } | Node::Group { node, .. } => contains_backref(node),
        _ => false,
    }
}

/// Whether the pattern has a `^` anchor.
pub(crate) fn contains_start(n: &Node) -> bool {
    match n {
        Node::Start => true,
        Node::Alt(v) | Node::Concat(v) => v.iter().any(contains_start),
        Node::Repeat { node, .. } | Node::Group { node, .. } => contains_start(node),
        _ => false,
    }
}

/// The largest count in any quantifier `{n}` or `{n,m}`.
pub(crate) fn max_count(n: &Node) -> u32 {
    match n {
        Node::Alt(v) | Node::Concat(v) => v.iter().map(max_count).max().unwrap_or(0),
        Node::Repeat { node, min, max, .. } => (*min).max(max.unwrap_or(0)).max(max_count(node)),
        Node::Group { node, .. } => max_count(node),
        _ => 0,
    }
}

/// The pattern with every quantifier count capped at `limit`.
///
/// On an input of fewer than `limit` characters this matches the same
/// strings: an iteration that consumes a character can run at most once per
/// character, and the iterations beyond that consume nothing, so they make
/// no difference once one empty iteration is allowed. A minimum above the
/// input length still cannot be met, because `limit` exceeds that length.
pub(crate) fn clamp(n: &Node, limit: u32) -> Node {
    match n {
        Node::Alt(v) => Node::Alt(v.iter().map(|x| clamp(x, limit)).collect()),
        Node::Concat(v) => Node::Concat(v.iter().map(|x| clamp(x, limit)).collect()),
        Node::Repeat {
            node,
            min,
            max,
            lazy,
        } => Node::Repeat {
            node: Box::new(clamp(node, limit)),
            min: (*min).min(limit),
            max: max.filter(|m| *m <= limit),
            lazy: *lazy,
        },
        Node::Group { capture, node } => Node::Group {
            capture: *capture,
            node: Box::new(clamp(node, limit)),
        },
        other => other.clone(),
    }
}

/// Which engine the emitted syntax is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Engine {
    /// The `regex` crate: class subtraction with `--`.
    Linear,
    /// `fancy-regex`: class subtraction and multi-line `^` with lookaround.
    Backtracking,
}

/// Writes a parsed pattern in the engine's syntax. Flags are applied here,
/// node by node, rather than with a global `(?i)` or `(?m)`, because the
/// XPath meaning differs from the engines' in a few places.
pub(crate) struct Emitter {
    pub(crate) engine: Engine,
    /// The `s` flag: `.` also matches newlines.
    pub(crate) dot_all: bool,
    /// The `m` flag: `^` and `$` match at line boundaries.
    pub(crate) multi_line: bool,
    /// The `i` flag: characters and ranges match case-insensitively, but
    /// escapes such as `\p{Lu}` do not.
    pub(crate) case_insensitive: bool,
    pub(crate) out: String,
}

fn hex(out: &mut String, c: u32) {
    out.push_str(&format!("\\x{{{c:X}}}"));
}

fn lit(out: &mut String, c: char) {
    if c.is_ascii_alphanumeric() {
        out.push(c);
    } else {
        hex(out, u32::from(c));
    }
}

fn ranges(out: &mut String, rs: &[(u32, u32)]) {
    for (a, b) in rs {
        hex(out, *a);
        if a != b {
            out.push('-');
            hex(out, *b);
        }
    }
}

/// `rs` together with the simple case variants of its characters.
fn case_fold(rs: &[(u32, u32)]) -> Vec<(u32, u32)> {
    use regex_syntax::hir::{ClassUnicode, ClassUnicodeRange};
    let mut class = ClassUnicode::new(rs.iter().filter_map(|(a, b)| {
        Some(ClassUnicodeRange::new(
            char::from_u32(*a)?,
            char::from_u32(*b)?,
        ))
    }));
    class.case_fold_simple();
    class
        .iter()
        .map(|r| (u32::from(r.start()), u32::from(r.end())))
        .collect()
}

impl Emitter {
    pub(crate) fn node(&mut self, n: &Node) {
        match n {
            Node::Alt(branches) => {
                for (i, b) in branches.iter().enumerate() {
                    if i > 0 {
                        self.out.push('|');
                    }
                    self.node(b);
                }
            }
            Node::Concat(parts) => {
                for p in parts {
                    self.node(p);
                }
            }
            Node::Repeat {
                node,
                min,
                max,
                lazy,
            } => {
                self.out.push_str("(?:");
                self.node(node);
                self.out.push(')');
                match (min, max) {
                    (0, None) => self.out.push('*'),
                    (1, None) => self.out.push('+'),
                    (0, Some(1)) => self.out.push('?'),
                    (m, None) => self.out.push_str(&format!("{{{m},}}")),
                    (m, Some(x)) if m == x => self.out.push_str(&format!("{{{m}}}")),
                    (m, Some(x)) => self.out.push_str(&format!("{{{m},{x}}}")),
                }
                if *lazy {
                    self.out.push('?');
                }
            }
            Node::Group { capture, node } => {
                self.out.push_str(if *capture { "(" } else { "(?:" });
                self.node(node);
                self.out.push(')');
            }
            Node::Backref(i) => {
                let flag = if self.case_insensitive { "?i" } else { "?" };
                self.out.push_str(&format!("({flag}:\\{i})"));
            }
            Node::Class(c) => self.class(c),
            Node::Dot => {
                if self.dot_all {
                    self.out.push_str(r"[\x{0}-\x{10FFFF}]");
                } else {
                    self.out.push_str(r"[^\n\r]");
                }
            }
            // In multi-line mode `^` matches after every newline except
            // one that ends the input, as in Java and Saxon; the engines'
            // own `(?m)^` also matches there.
            Node::Start => match (self.multi_line, self.engine) {
                (false, _) => self.out.push_str(r"\A"),
                (true, Engine::Backtracking) => self.out.push_str(r"(?:\A|(?<=\n)(?!\z))"),
                (true, Engine::Linear) => self.out.push_str("(?m:^)"),
            },
            Node::End => {
                self.out
                    .push_str(if self.multi_line { "(?m:$)" } else { r"\z" });
            }
            Node::Char(c) => {
                if self.case_insensitive {
                    self.out.push_str("(?i:");
                    lit(&mut self.out, *c);
                    self.out.push(')');
                } else {
                    lit(&mut self.out, *c);
                }
            }
        }
    }

    /// A class as one bracketed set that matches a single character.
    fn class(&mut self, c: &Class) {
        match (&c.subtract, self.engine) {
            (None, _) => self.class_set(c),
            (Some(sub), Engine::Linear) => {
                self.out.push('[');
                self.class_set(c);
                self.out.push_str("--");
                self.class(sub);
                self.out.push(']');
            }
            (Some(sub), Engine::Backtracking) => {
                self.out.push_str("(?:(?!");
                self.class(sub);
                self.out.push(')');
                self.class_set(c);
                self.out.push(')');
            }
        }
    }

    /// The class without its subtraction.
    fn class_set(&mut self, c: &Class) {
        self.out.push('[');
        if c.negated {
            self.out.push('^');
        }
        let mut literal = Vec::new();
        for item in &c.items {
            match item {
                Item::Range(a, b) => literal.push((u32::from(*a), u32::from(*b))),
                Item::Escape(e, negated) => self.escape(e, *negated),
            }
        }
        if self.case_insensitive {
            literal = case_fold(&literal);
        }
        ranges(&mut self.out, &literal);
        self.out.push(']');
    }

    fn escape(&mut self, e: &Escape, negated: bool) {
        let neg = if negated { "^" } else { "" };
        match e {
            Escape::Digit => self.out.push_str(&format!("[{neg}\\p{{Nd}}]")),
            Escape::Space => self.out.push_str(&format!("[{neg}\\x{{20}}\\t\\n\\r]")),
            // \w is everything except punctuation, separators and "other".
            Escape::Word => {
                let neg = if negated { "" } else { "^" };
                self.out
                    .push_str(&format!("[{neg}\\p{{P}}\\p{{Z}}\\p{{C}}]"));
            }
            Escape::NameStart => {
                self.out.push('[');
                self.out.push_str(neg);
                ranges(&mut self.out, NAME_START);
                self.out.push(']');
            }
            Escape::NameChar => {
                self.out.push('[');
                self.out.push_str(neg);
                ranges(&mut self.out, NAME_START);
                ranges(&mut self.out, NAME_EXTRA);
                self.out.push(']');
            }
            Escape::Category(name) => {
                self.out.push_str(&format!("[{neg}\\p{{{name}}}]"));
            }
            Escape::Block(rs) => {
                // Strings hold no surrogates, so the surrogate blocks match
                // nothing.
                let rs: Vec<(u32, u32)> = rs
                    .iter()
                    .flat_map(|&(a, b)| [(a, b.min(0xD7FF)), (a.max(0xE000), b)])
                    .filter(|(a, b)| a <= b)
                    .collect();
                self.out.push('[');
                if rs.is_empty() {
                    // An empty class: none, or (negated) every character.
                    self.out.push_str(if neg.is_empty() { "^" } else { "" });
                    self.out.push_str(r"\x{0}-\x{10FFFF}");
                } else {
                    self.out.push_str(neg);
                    ranges(&mut self.out, &rs);
                }
                self.out.push(']');
            }
        }
    }
}
