//! Translator from the XSD/XPath regular-expression dialect to the `regex` crate.
//!
//! Layer: 1. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! [`Regex::new`] parses a pattern in the dialect of *XPath and XQuery
//! Functions and Operators 3.1*, section 5.6 (XML Schema regular
//! expressions plus anchors, non-capturing groups, reluctant quantifiers
//! and back-references), applies the flags `s`, `m`, `i`, `x` and `q`, and
//! compiles it. Patterns without back-references run on the `regex` crate,
//! which matches in linear time. Patterns with back-references need
//! backtracking and run on `fancy-regex` with a step limit, so a hostile
//! pattern fails with an error instead of using the CPU without bound.
//!
//! The matching helpers implement the regex parts of `fn:matches`,
//! `fn:replace` and `fn:tokenize`.
//!
//! [`Regex::xsd`] compiles a `pattern` facet in the plain XML Schema 1.1
//! dialect instead: no anchors, flags, non-capturing groups, reluctant
//! quantifiers or back-references, and a match covers the whole string.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod blocks;
mod translate;

use std::fmt;

use translate::{
    Emitter, Engine, Node, Parser, clamp, contains_start, max_count, strip_whitespace,
};

/// Steps the backtracking engine may take for one match before giving up.
const BACKTRACK_LIMIT: usize = 1_000_000;

/// Size limit for a compiled pattern, in bytes.
const SIZE_LIMIT: usize = 64 << 20;

/// An error from compiling or applying a regular expression, with its W3C
/// error code: `FORX0001` (invalid flags), `FORX0002` (invalid pattern),
/// `FORX0003` (pattern matches the empty string where that is not
/// allowed), `FORX0004` (invalid replacement string) or `XPDY0130` (the
/// backtracking limit was exceeded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexError {
    code: &'static str,
    message: String,
}

impl RegexError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// The W3C error code, without the `err:` prefix.
    #[must_use]
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// The human-readable message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for RegexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "err:{}: {}", self.code, self.message)
    }
}

impl std::error::Error for RegexError {}

#[derive(Debug, Clone)]
enum Compiled {
    Linear(regex::Regex),
    Backtracking(fancy_regex::Regex),
    /// A pattern with a count too large to compile, such as `a{2147483647}`.
    /// It is compiled for each input with its counts capped just above the
    /// input's length, which gives the same result on that input.
    Deferred(Box<(Node, Settings)>),
}

/// How a parsed pattern is written out and compiled.
#[derive(Debug, Clone, Copy)]
struct Settings {
    engine: Engine,
    dot_all: bool,
    multi_line: bool,
    case_insensitive: bool,
}

impl Settings {
    fn compile(self, node: &Node) -> Result<Compiled, RegexError> {
        let mut e = Emitter {
            engine: self.engine,
            dot_all: self.dot_all,
            multi_line: self.multi_line,
            case_insensitive: self.case_insensitive,
            out: String::new(),
        };
        e.node(node);
        match self.engine {
            Engine::Linear => Ok(Compiled::Linear(build_linear(&e.out)?)),
            Engine::Backtracking => Ok(Compiled::Backtracking(
                fancy_regex::RegexBuilder::new(&e.out)
                    .backtrack_limit(BACKTRACK_LIMIT)
                    .delegate_size_limit(SIZE_LIMIT)
                    .build()
                    .map_err(|err| RegexError::new("FORX0002", err.to_string()))?,
            )),
        }
    }
}

/// Counts above this may be compiled per input when the whole pattern is
/// too big to compile.
const DEFERRED_COUNT: u32 = 1000;

/// A compiled XSD/XPath regular expression.
#[derive(Debug, Clone)]
pub struct Regex {
    compiled: Compiled,
    groups: usize,
    /// For each capturing group `1..=groups`, the group it sits in (`0`
    /// for none), at index `group - 1`.
    parents: std::sync::Arc<[usize]>,
    /// The `q` flag: replacement strings are literal too.
    literal: bool,
}

/// A match and its capture groups, as byte ranges into the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// Group 0 is the whole match; `None` for a group that did not take part.
    pub groups: Vec<Option<(usize, usize)>>,
}

impl Regex {
    /// Compiles `pattern` with `flags`.
    ///
    /// # Errors
    /// `FORX0001` for unknown flags, `FORX0002` for an invalid pattern.
    pub fn new(pattern: &str, flags: &str) -> Result<Regex, RegexError> {
        let mut dot_all = false;
        let mut multi_line = false;
        let mut case_insensitive = false;
        let mut extended = false;
        let mut literal = false;
        for f in flags.chars() {
            match f {
                's' => dot_all = true,
                'm' => multi_line = true,
                'i' => case_insensitive = true,
                'x' => extended = true,
                'q' => literal = true,
                _ => {
                    return Err(RegexError::new(
                        "FORX0001",
                        format!("'{f}' is not a regular-expression flag"),
                    ));
                }
            }
        }
        if literal {
            // Every character stands for itself; only `i` still applies.
            let prefix = if case_insensitive { "(?i)" } else { "" };
            let source = format!("{prefix}{}", regex::escape(pattern));
            return Ok(Regex {
                compiled: Compiled::Linear(build_linear(&source)?),
                groups: 0,
                parents: std::sync::Arc::from([]),
                literal,
            });
        }
        let stripped;
        let pattern = if extended {
            stripped = strip_whitespace(pattern);
            &stripped
        } else {
            pattern
        };
        let parsed = Parser::parse(pattern, false)?;
        Self::compile(parsed, dot_all, multi_line, case_insensitive, literal)
    }

    /// Compiles a `pattern` facet of XML Schema 1.1 (Part 2, appendix G):
    /// the plain XML Schema dialect, in which `^` and `$` are ordinary
    /// characters and a pattern must match the whole string. Test it with
    /// [`Regex::is_match`].
    ///
    /// # Errors
    /// `FORX0002` for an invalid pattern.
    pub fn xsd(pattern: &str) -> Result<Regex, RegexError> {
        let parsed = Parser::parse(pattern, true)?;
        let whole = Node::Concat(vec![
            Node::Start,
            Node::Group {
                capture: false,
                node: Box::new(parsed.node),
            },
            Node::End,
        ]);
        let parsed = translate::Parsed {
            node: whole,
            ..parsed
        };
        Self::compile(parsed, false, false, false, false)
    }

    fn compile(
        parsed: translate::Parsed,
        dot_all: bool,
        multi_line: bool,
        case_insensitive: bool,
        literal: bool,
    ) -> Result<Regex, RegexError> {
        let mut parents = Vec::with_capacity(parsed.groups);
        group_parents(&parsed.node, 0, &mut parents);
        // The linear engine has no lookaround, which back-references and
        // the multi-line `^` need.
        let engine = if parsed.has_backrefs || (multi_line && contains_start(&parsed.node)) {
            Engine::Backtracking
        } else {
            Engine::Linear
        };
        let settings = Settings {
            engine,
            dot_all,
            multi_line,
            case_insensitive,
        };
        let compiled = match settings.compile(&parsed.node) {
            Ok(c) => c,
            Err(_) if max_count(&parsed.node) > DEFERRED_COUNT => {
                Compiled::Deferred(Box::new((parsed.node, settings)))
            }
            Err(e) => return Err(e),
        };
        Ok(Regex {
            compiled,
            groups: parsed.groups,
            parents: parents.into(),
            literal,
        })
    }

    /// The capturing group that group `group` sits in: `Some(0)` for a
    /// group at the top level, `None` for a number that is not a group.
    /// `fn:analyze-string` nests its `fn:group` elements this way.
    #[must_use]
    pub fn parent_group(&self, group: usize) -> Option<usize> {
        group
            .checked_sub(1)
            .and_then(|i| self.parents.get(i))
            .copied()
    }

    /// Number of capturing groups.
    #[must_use]
    pub fn group_count(&self) -> usize {
        self.groups
    }

    /// Whether the pattern matches anywhere in `input` (`fn:matches`).
    ///
    /// # Errors
    /// `XPDY0130` if a backtracking pattern exceeds the step limit.
    pub fn is_match(&self, input: &str) -> Result<bool, RegexError> {
        match &self.compiled {
            Compiled::Linear(r) => Ok(r.is_match(input)),
            Compiled::Backtracking(r) => r.is_match(input).map_err(limit),
            Compiled::Deferred(d) => deferred(d, input)?.is_match(input),
        }
    }

    /// Every non-overlapping match, leftmost first.
    ///
    /// # Errors
    /// `XPDY0130` if a backtracking pattern exceeds the step limit.
    pub fn matches(&self, input: &str) -> Result<Vec<Match>, RegexError> {
        let mut out = Vec::new();
        match &self.compiled {
            Compiled::Linear(r) => {
                for c in r.captures_iter(input) {
                    out.push(Match {
                        groups: (0..c.len())
                            .map(|i| c.get(i).map(|m| (m.start(), m.end())))
                            .collect(),
                    });
                }
            }
            Compiled::Backtracking(r) => {
                for c in r.captures_iter(input) {
                    let c = c.map_err(limit)?;
                    out.push(Match {
                        groups: (0..c.len())
                            .map(|i| c.get(i).map(|m| (m.start(), m.end())))
                            .collect(),
                    });
                }
            }
            Compiled::Deferred(d) => return deferred(d, input)?.matches(input),
        }
        Ok(out)
    }

    fn reject_empty_match(&self) -> Result<(), RegexError> {
        if self.is_match("")? {
            Err(RegexError::new(
                "FORX0003",
                "the regular expression matches the empty string",
            ))
        } else {
            Ok(())
        }
    }

    /// Replaces every match (`fn:replace`). In `replacement`, `$N` stands
    /// for group N and `\$`, `\\` for `$`, `\`, unless the `q` flag was given.
    ///
    /// # Errors
    /// `FORX0003` if the pattern matches the empty string, `FORX0004` for an
    /// invalid replacement string, `XPDY0130` as for [`Regex::is_match`].
    pub fn replace(&self, input: &str, replacement: &str) -> Result<String, RegexError> {
        self.reject_empty_match()?;
        let parts = if self.literal {
            vec![Part::Text(replacement.to_owned())]
        } else {
            parse_replacement(replacement, self.groups)?
        };
        let mut out = String::with_capacity(input.len());
        let mut last = 0;
        for m in self.matches(input)? {
            let Some((start, end)) = m.groups[0] else {
                continue;
            };
            out.push_str(&input[last..start]);
            for p in &parts {
                match p {
                    Part::Text(t) => out.push_str(t),
                    Part::Group(g) => {
                        if let Some(Some((a, b))) = m.groups.get(*g) {
                            out.push_str(&input[*a..*b]);
                        }
                    }
                }
            }
            last = end;
        }
        out.push_str(&input[last..]);
        Ok(out)
    }

    /// Splits `input` at the matches (`fn:tokenize` with a pattern). An
    /// empty input gives no tokens; a match at the start or end gives an
    /// empty first or last token.
    ///
    /// # Errors
    /// `FORX0003` if the pattern matches the empty string, `XPDY0130` as for
    /// [`Regex::is_match`].
    pub fn tokenize<'a>(&self, input: &'a str) -> Result<Vec<&'a str>, RegexError> {
        self.reject_empty_match()?;
        if input.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut last = 0;
        for m in self.matches(input)? {
            if let Some((start, end)) = m.groups[0] {
                out.push(&input[last..start]);
                last = end;
            }
        }
        out.push(&input[last..]);
        Ok(out)
    }
}

/// A deferred pattern compiled for one input.
fn deferred(d: &(Node, Settings), input: &str) -> Result<Regex, RegexError> {
    let limit = u32::try_from(input.chars().count())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    Ok(Regex {
        compiled: d.1.compile(&clamp(&d.0, limit))?,
        groups: 0,
        parents: std::sync::Arc::from([]),
        literal: false,
    })
}

/// Records, in the order their parentheses open, the parent of every
/// capturing group in `node`.
fn group_parents(node: &Node, parent: usize, out: &mut Vec<usize>) {
    match node {
        Node::Alt(nodes) | Node::Concat(nodes) => {
            for n in nodes {
                group_parents(n, parent, out);
            }
        }
        Node::Repeat { node, .. } => group_parents(node, parent, out),
        Node::Group {
            capture: true,
            node,
        } => {
            out.push(parent);
            let me = out.len();
            group_parents(node, me, out);
        }
        Node::Group {
            capture: false,
            node,
        } => group_parents(node, parent, out),
        Node::Backref(_) | Node::Class(_) | Node::Dot | Node::Start | Node::End | Node::Char(_) => {
        }
    }
}

fn build_linear(source: &str) -> Result<regex::Regex, RegexError> {
    regex::RegexBuilder::new(source)
        .size_limit(SIZE_LIMIT)
        .build()
        .map_err(|e| RegexError::new("FORX0002", e.to_string()))
}

fn limit(e: fancy_regex::Error) -> RegexError {
    RegexError::new(
        "XPDY0130",
        format!("the regular expression needs too much backtracking: {e}"),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(String),
    Group(usize),
}

/// Parses a replacement string for a pattern with `groups` groups.
fn parse_replacement(s: &str, groups: usize) -> Result<Vec<Part>, RegexError> {
    let invalid = |m: &str| RegexError::new("FORX0004", m.to_owned());
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(e @ ('\\' | '$')) => text.push(e),
                _ => return Err(invalid("'\\' must be followed by '\\' or '$'")),
            },
            '$' => {
                let Some(d) = chars.next().and_then(|d| d.to_digit(10)) else {
                    return Err(invalid("'$' must be followed by a digit"));
                };
                let mut n = d as usize;
                // As many digits as still name an existing group; a first
                // digit beyond the groups stands for the empty string.
                if n <= groups {
                    while let Some(next) = chars.peek().and_then(|c| c.to_digit(10)) {
                        let m = n * 10 + next as usize;
                        if m > groups {
                            break;
                        }
                        n = m;
                        chars.next();
                    }
                }
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                if n <= groups {
                    parts.push(Part::Group(n));
                }
            }
            _ => text.push(c),
        }
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xsd_patterns_match_the_whole_string() {
        let x = |p: &str, s: &str| match Regex::xsd(p).and_then(|r| r.is_match(s)) {
            Ok(m) => m,
            Err(e) => panic!("{p}: {e}"),
        };
        assert!(x("[a-z]+", "abc"));
        assert!(!x("[a-z]+", "abc1"));
        assert!(!x("b", "abc"));
        assert!(x("a|bc", "bc"));
        assert!(!x("a|bc", "abc"));
        // `^` and `$` are ordinary characters.
        assert!(x("^a$", "^a$"));
        assert!(!x("^a$", "a"));
        assert!(x("", ""));
        assert!(!x("", "a"));
        assert!(x("\\d{3}", "123"));
        assert!(x("[-a]+", "a-"));
        assert!(x("[a-]+", "a-"));
        assert!(x("[a-c-x]+", "a-x"));
        assert!(x("[a-z--[b-z]]+", "a-"));
        assert!(x("\\p{Lu}\\i\\c*", "Ax-1"));
    }

    #[test]
    fn xsd_patterns_reject_xpath_only_syntax() {
        for p in ["(?:a)", "a*?", "(a)\\1", "[a", "[--z]", "[!--]", "\\p{Is}"] {
            match Regex::xsd(p) {
                Ok(_) => panic!("{p} compiled"),
                Err(e) => assert_eq!(e.code(), "FORX0002", "{p}"),
            }
        }
    }

    fn m(p: &str, f: &str, s: &str) -> bool {
        match Regex::new(p, f) {
            Ok(r) => r.is_match(s).unwrap_or(false),
            Err(e) => panic!("{p}: {e}"),
        }
    }

    fn code(p: &str, f: &str) -> &'static str {
        match Regex::new(p, f) {
            Ok(_) => panic!("{p} compiled"),
            Err(e) => e.code(),
        }
    }

    #[test]
    fn syntax() {
        assert!(m("^a+$", "", "aaa"));
        assert!(!m("^a+$", "", "aab"));
        assert!(m("^[a-z-[aeiou]]+$", "", "bcd"));
        assert!(!m("^[a-z-[aeiou]]+$", "", "bad"));
        assert!(m(r"^\p{IsBasicLatin}+$", "", "abc"));
        assert!(!m(r"^\p{IsBasicLatin}$", "", "\u{e9}"));
        assert!(m(r"^\i\c*$", "", "_a-b.c"));
        assert!(!m(r"^\i", "", "1"));
        assert!(m(r"^\w+$", "", "abc1"));
        assert!(!m(r"\w", "", " "));
        assert!(m(r"^(a)\1$", "", "aa"));
        assert!(!m(r"^(a|b)\1$", "", "ab"));
        assert!(m("^.$", "", "a"));
        assert!(!m("^.$", "", "\n"));
        assert!(m("^.$", "s", "\n"));
        assert!(m("^b$", "m", "a\nb"));
        assert!(m("ABC", "i", "abc"));
        assert!(m("a b c", "x", "abc"));
        assert!(m("[ ]", "x", " "));
        assert!(m("a.c", "q", "a.c"));
        assert!(!m("a.c", "q", "abc"));
        assert!(m("^a{2,3}?$", "", "aa"));
        assert!(m("^[a-c-x]+$", "", "b-x"));
        assert!(m("alp^?ha", "", "alpha"));
    }

    #[test]
    fn flags_follow_xpath() {
        // `i` does not apply to category escapes.
        assert!(!m(r"\p{Lu}", "i", "m"));
        assert!(m(r"\P{Lu}", "i", "m"));
        assert!(m("[a-c]", "i", "B"));
        assert!(!m("[^a]", "i", "A"));
        assert!(m(r"^(a)\1$", "i", "aA"));
        // In multi-line mode `^` does not match after a final newline.
        assert!(!m("^$", "m", "ab\ncd\n"));
        assert!(m("^$", "m", ""));
        assert!(m("^$", "m", "a\n\nb"));
        assert!(m("^b", "m", "a\nb"));
        // A count too large to compile is applied per input.
        assert!(!m("a{2147483647}", "", "aaa"));
        assert!(m("^(a?){2147483647}$", "", "aaa"));
        assert!(m("^a{1,2147483647}$", "", "aaa"));
    }

    #[test]
    fn errors() {
        assert_eq!(code("a", "k"), "FORX0001");
        for p in [
            "(",
            ")",
            "[",
            "]",
            "a{2,1}",
            "*",
            "a**",
            r"\",
            r"\k",
            r"\p{Foo}",
            r"\p{IsFoo}",
            "[]",
            "[a-[b]",
            "(?=a)",
            r"(a)\2",
            r"(a\1)",
            "[b-a]",
            "{",
            "}",
        ] {
            assert_eq!(code(p, ""), "FORX0002", "{p}");
        }
    }

    #[test]
    fn replace_and_tokenize() {
        let r = Regex::new("(a)(b)?", "").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            r.replace("xabya", "[$1$2]").ok().as_deref(),
            Some("x[ab]y[a]")
        );
        assert_eq!(r.replace("ab", "$3").ok().as_deref(), Some(""));
        assert_eq!(r.replace("ab", r"\$").ok().as_deref(), Some("$"));
        assert_eq!(r.replace("ab", "$").map_err(|e| e.code()), Err("FORX0004"));
        let star = Regex::new("a*", "").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            star.replace("b", "x").map_err(|e| e.code()),
            Err("FORX0003")
        );
        let comma = Regex::new(",", "").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            comma.tokenize(",a,,b,").ok(),
            Some(vec!["", "a", "", "b", ""])
        );
        assert_eq!(comma.tokenize("").ok(), Some(vec![]));
    }
}
