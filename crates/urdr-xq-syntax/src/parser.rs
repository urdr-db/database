//! The recursive-descent parser for XQuery 3.1 and XPath 3.1.
//!
//! The parser drives the [`Lexer`], naming the lexical mode for every token. It
//! reports grammar-level static errors: `XPST0003` for syntax errors, `XQST0031`
//! for unsupported versions, `XQST0087` for malformed encodings, `XQST0090` for
//! invalid character references and `XQST0118` for mismatched end tags. Static
//! errors that need the static context (unknown names, duplicate declarations)
//! are the analyzer's job.

use crate::ast::*;
use crate::chars::{eol, is_name_char, is_name_start};
use crate::error::SyntaxError;
use crate::lexer::{Language, Lexer, Mode};
use crate::span::Span;
use crate::suggest;
use crate::token::{Token, TokenKind as K};
use crate::version::Version;

mod ft;

/// How to parse a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseOptions {
    /// XPath or XQuery.
    pub language: Language,
    /// The language version the query is parsed for. Syntax added in later
    /// versions is a syntax error, and a version declaration may name this
    /// version or an older one (`XQST0031` otherwise).
    pub version: Version,
    /// Follow XML 1.1 rather than XML 1.0 for end-of-line handling and
    /// character references (the XML version of the static context).
    pub xml11: bool,
    /// Accept the XQuery Update Facility 3.0 syntax (the optional Update
    /// feature): `insert`, `delete`, `replace`, `rename`, `copy … modify …
    /// return`, `transform with`, `invoke updating`, `declare revalidation`
    /// and the `updating` compatibility annotation. None of these is a valid
    /// expression without it, so turning it on changes the meaning of no
    /// query. Ignored for XPath.
    pub update: bool,
}

impl Default for ParseOptions {
    fn default() -> Self {
        Self {
            language: Language::XQuery,
            version: Version::V3_1,
            xml11: false,
            update: false,
        }
    }
}

/// The deepest expression nesting the parser accepts, in units of the
/// parser's recursion: most nested constructs cost one unit, and an operand
/// that descends through all the operator levels costs
/// [`OPERATOR_CHAIN_COST`] more.
///
/// The limit keeps parsing within about 1 MiB of stack in a release build,
/// so a query cannot overflow a thread's stack (which aborts the process)
/// on a 2 MiB thread. For example, 66 levels of parentheses or element
/// constructors, or 80 nested function calls, are accepted. Debug builds
/// use several times more stack per level.
pub const MAX_DEPTH: u32 = 400;

/// Depth units charged when an expression descends from `ExprSingle`
/// through every operator precedence level (`or`, `and`, comparison, `||`,
/// `to`, `+`, `*`, `union`, `intersect`, `instance of`, `treat`,
/// `castable`, `cast`, `=>`, unary, `!`, `/`, postfix) to a primary
/// expression. That descent takes about five times the stack of the
/// other nested constructs, so a parenthesized expression or a function
/// argument costs more of [`MAX_DEPTH`] than an `if` or a `for`.
pub const OPERATOR_CHAIN_COST: u32 = 4;

/// Parses a whole XQuery module, or an XPath expression wrapped in a module with no prolog.
pub fn parse(src: &str, options: ParseOptions) -> Result<Module, SyntaxError> {
    let mut p = Parser {
        lx: Lexer::new(src, options.language).with_xml11(options.xml11),
        src,
        xquery: options.language == Language::XQuery,
        xml11: options.xml11,
        update: options.update && options.language == Language::XQuery,
        version: options.version,
        depth: 0,
        ahead: NOTHING_AHEAD,
    };
    p.module()
}

/// Parses one expression written in `src[range]`, such as an XPath
/// expression in an XSLT attribute. Spans in the result and in errors are
/// offsets into the whole of `src`, so a host that keeps many expressions in
/// one text can tell them apart. The text before the range is not read.
///
/// # Errors
/// A syntax error, or an empty or out-of-bounds range.
pub fn parse_expr_in(
    src: &str,
    range: std::ops::Range<usize>,
    options: ParseOptions,
) -> Result<Expr, SyntaxError> {
    let mut p = Parser::within(src, range, options)?;
    let e = p.expr()?;
    p.end()?;
    Ok(e)
}

/// Parses one sequence type written in `src[range]`, such as the `as`
/// attribute of an XSLT variable, with spans into the whole of `src` as
/// [`parse_expr_in`] does.
///
/// # Errors
/// A syntax error, or an empty or out-of-bounds range.
pub fn parse_sequence_type_in(
    src: &str,
    range: std::ops::Range<usize>,
    options: ParseOptions,
) -> Result<SequenceType, SyntaxError> {
    let mut p = Parser::within(src, range, options)?;
    let t = p.sequence_type()?;
    p.end()?;
    Ok(t)
}

/// Names that cannot be used unprefixed as function names in a function
/// call, with the version that reserved them.
const RESERVED_FUNCTION_NAMES: &[(&str, Version)] = &[
    ("array", Version::V3_1),
    ("attribute", Version::V1_0),
    ("comment", Version::V1_0),
    ("document-node", Version::V1_0),
    ("element", Version::V1_0),
    ("empty-sequence", Version::V1_0),
    ("function", Version::V3_0),
    ("if", Version::V1_0),
    ("item", Version::V1_0),
    ("map", Version::V3_1),
    ("namespace-node", Version::V3_0),
    ("node", Version::V1_0),
    ("processing-instruction", Version::V1_0),
    ("schema-attribute", Version::V1_0),
    ("schema-element", Version::V1_0),
    ("switch", Version::V3_0),
    ("text", Version::V1_0),
    ("typeswitch", Version::V1_0),
];

const KIND_TEST_NAMES: &[&str] = &[
    "attribute",
    "comment",
    "document-node",
    "element",
    "namespace-node",
    "node",
    "processing-instruction",
    "schema-attribute",
    "schema-element",
    "text",
];

type PResult<T> = Result<T, SyntaxError>;

/// A token read lately: where reading it starts, the token and where it
/// ends.
type Ahead = (usize, Token, usize);

/// No token read yet: no token starts at `usize::MAX`.
const NOTHING_AHEAD: [[Ahead; 2]; 2] = [[(
    usize::MAX,
    Token {
        kind: K::Eof,
        span: Span { start: 0, end: 0 },
    },
    0,
); 2]; 2];

struct Parser<'s> {
    lx: Lexer<'s>,
    src: &'s str,
    xquery: bool,
    xml11: bool,
    /// XQuery Update syntax is on (and the language is XQuery).
    update: bool,
    /// The language version grammar rules are checked against.
    version: Version,
    depth: u32,
    /// The two tokens read last in operand mode and in operator mode.
    ahead: [[Ahead; 2]; 2],
}

fn syntax(span: Span, message: impl Into<String>) -> SyntaxError {
    SyntaxError::new("XPST0003", message, span)
}

/// Where the last bracket `open` that is never closed starts in `src`,
/// skipping string literals and comments; `None` when brackets of
/// another kind are left open after it, or when the text is too
/// irregular to tell (element constructors, for one, are not read).
fn unclosed(src: &str, open: char) -> Option<usize> {
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut chars = src.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' | '\'' => {
                // A string: up to the next quote of its kind (a doubled
                // quote escapes itself and is skipped the same way).
                chars.by_ref().find(|&(_, d)| d == c)?;
            }
            '(' if chars.peek().is_some_and(|&(_, d)| d == ':') => {
                // A comment, perhaps nested.
                chars.next();
                let mut depth = 1;
                let mut prev = ' ';
                for (_, d) in chars.by_ref() {
                    if prev == '(' && d == ':' {
                        depth += 1;
                        prev = ' ';
                        continue;
                    }
                    if prev == ':' && d == ')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                        prev = ' ';
                        continue;
                    }
                    prev = d;
                }
            }
            '(' | '[' | '{' => stack.push((c, i)),
            ')' | ']' | '}' => {
                let want = match c {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if stack.pop()?.0 != want {
                    return None;
                }
            }
            _ => {}
        }
    }
    let &(c, at) = stack.last()?;
    (c == open).then_some(at)
}

/// The line and column of the byte offset `at` in `src`, from 1, the
/// column counted in characters.
fn line_column(src: &str, at: usize) -> (usize, usize) {
    let before = &src[..at.min(src.len())];
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |n| n + 1);
    (line, before[start..].chars().count() + 1)
}

impl<'s> Parser<'s> {
    /// A parser over `src[range]` whose spans count from the start of `src`.
    fn within(src: &'s str, range: std::ops::Range<usize>, options: ParseOptions) -> PResult<Self> {
        let Some(text) = src.get(..range.end) else {
            return Err(syntax(
                Span::new(range.start, range.end),
                "the range is outside the source",
            ));
        };
        if !text.is_char_boundary(range.start.min(text.len())) || range.start > range.end {
            return Err(syntax(
                Span::new(range.start, range.end),
                "the range is outside the source",
            ));
        }
        let mut lx = Lexer::new(text, options.language).with_xml11(options.xml11);
        lx.reset(range.start);
        Ok(Parser {
            lx,
            src: text,
            xquery: options.language == Language::XQuery,
            depth: 0,
            xml11: options.xml11,
            update: options.update && options.language == Language::XQuery,
            version: options.version,
            ahead: NOTHING_AHEAD,
        })
    }

    /// Reads the next token in `mode`. The token at a place in a mode is
    /// always the same, so one read lately in an expression mode is taken
    /// from `ahead`: looking ahead reads the same token many times.
    fn lex(&mut self, mode: Mode) -> PResult<Token> {
        let row = match mode {
            Mode::Operand => 0,
            Mode::Operator => 1,
            _ => return self.lx.next_token(mode),
        };
        let pos = self.lx.position();
        for (at, t, end) in self.ahead[row] {
            if at == pos {
                self.lx.reset(end);
                return Ok(t);
            }
        }
        let t = self.lx.next_token(mode)?;
        self.ahead[row][1] = self.ahead[row][0];
        self.ahead[row][0] = (pos, t, self.lx.position());
        Ok(t)
    }

    /// Expects the end of the text.
    fn end(&mut self) -> PResult<()> {
        let end = self.bump_in(Mode::Operator)?;
        if end.kind != K::Eof {
            return Err(self.unexpected(end, "end of expression"));
        }
        Ok(())
    }

    // ---- token helpers ----

    fn text(&self, t: Token) -> &'s str {
        t.span.text(self.src)
    }

    fn peek_in(&mut self, mode: Mode) -> PResult<Token> {
        let pos = self.lx.position();
        let t = self.lex(mode);
        self.lx.reset(pos);
        t
    }

    fn peek(&mut self) -> PResult<Token> {
        self.peek_in(Mode::Operand)
    }

    fn peek_op(&mut self) -> PResult<Token> {
        self.peek_in(Mode::Operator)
    }

    /// The next `n` tokens: the first in operand mode, the rest in operator mode.
    fn peek_n<const N: usize>(&mut self) -> PResult<[Token; N]> {
        let pos = self.lx.position();
        let mut out = [Token {
            kind: K::Eof,
            span: Span::default(),
        }; N];
        let mut result = Ok(());
        for (i, slot) in out.iter_mut().enumerate() {
            let mode = if i == 0 {
                Mode::Operand
            } else {
                Mode::Operator
            };
            match self.lex(mode) {
                Ok(t) => *slot = t,
                Err(e) => {
                    // Errors further ahead belong to later parsing steps.
                    if i == 0 {
                        result = Err(e);
                    }
                    break;
                }
            }
        }
        self.lx.reset(pos);
        result.map(|()| out)
    }

    fn bump_in(&mut self, mode: Mode) -> PResult<Token> {
        self.lex(mode)
    }

    fn bump(&mut self) -> PResult<Token> {
        self.bump_in(Mode::Operand)
    }

    fn is_kw(&self, t: Token, kw: &str) -> bool {
        t.kind == K::Name && self.text(t) == kw
    }

    fn at_kw(&mut self, kw: &str) -> PResult<bool> {
        let t = self.peek_op()?;
        Ok(self.is_kw(t, kw))
    }

    fn eat_kw(&mut self, kw: &str) -> PResult<bool> {
        if self.at_kw(kw)? {
            self.bump_in(Mode::Operator)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn expect_kw(&mut self, kw: &str) -> PResult<Token> {
        let t = self.bump_in(Mode::Operator)?;
        if self.is_kw(t, kw) {
            Ok(t)
        } else {
            Err(self.unexpected(t, &format!("'{kw}'")))
        }
    }

    fn eat(&mut self, kind: K) -> PResult<Option<Token>> {
        let t = self.peek_op()?;
        if t.kind == kind {
            self.bump_in(Mode::Operator).map(Some)
        } else {
            Ok(None)
        }
    }

    fn expect_in(&mut self, kind: K, mode: Mode, what: &str) -> PResult<Token> {
        let t = self.bump_in(mode)?;
        if t.kind == kind {
            Ok(t)
        } else {
            Err(self.unexpected(t, what))
        }
    }

    fn expect(&mut self, kind: K, what: &str) -> PResult<Token> {
        self.expect_in(kind, Mode::Operator, what)
    }

    /// `}`; also splits a `` }` `` token, which can only close an interpolation.
    fn expect_rbrace(&mut self) -> PResult<Token> {
        let t = self.peek_op()?;
        match t.kind {
            K::RBrace => self.bump_in(Mode::Operator),
            K::InterpolationClose => {
                self.lx.reset(t.span.start as usize + 1);
                Ok(Token {
                    kind: K::RBrace,
                    span: Span::new(t.span.start as usize, t.span.start as usize + 1),
                })
            }
            _ => Err(self.unexpected(t, "'}'")),
        }
    }

    fn unexpected(&self, t: Token, expected: &str) -> SyntaxError {
        let found = if t.kind == K::Eof {
            None
        } else {
            Some(self.text(t))
        };
        let mut message = match found {
            Some(f) => format!("expected {expected}, found '{f}'"),
            None if self.xquery => format!("expected {expected}, found end of query"),
            None => format!("expected {expected}, found end of expression"),
        };
        if let Some(advice) = self.advice(t, expected, found) {
            message.push_str(". ");
            message.push_str(&advice);
        }
        syntax(t.span, message)
    }

    /// Plain words on how to fix a common slip, added to the message of
    /// [`Parser::unexpected`]: what the parser expected says what is
    /// wrong, this says what to write.
    fn advice(&self, t: Token, expected: &str, found: Option<&str>) -> Option<String> {
        let keyword = expected
            .strip_prefix('\'')
            .and_then(|e| e.strip_suffix('\''))
            .filter(|e| e.chars().all(|c| c.is_ascii_lowercase() || c == '-'));
        match (expected, found) {
            ("':='" | "':=' or 'external'", Some("=")) => Some(
                "Use := to give a variable its value in let and declare variable; \
                 a single = compares two values"
                    .to_owned(),
            ),
            ("'else'", _) => Some(
                "Every if needs an else branch: write else () when nothing \
                 should be returned otherwise"
                    .to_owned(),
            ),
            (_, Some(f @ ("order" | "group"))) if keyword == Some("return") => {
                Some(format!("Did you mean '{f} by'?"))
            }
            ("an expression", None) => Some(if self.xquery {
                "The query ends too early: something is missing at its end".to_owned()
            } else {
                "The expression ends too early: something is missing at its end".to_owned()
            }),
            (_, Some(f)) if t.kind == K::Name => keyword
                .and_then(|k| suggest::closest(f, [k]))
                .map(|k| format!("Did you mean '{k}'?")),
            ("an expression", Some(f @ (")" | "]" | "}"))) => {
                let before = self.src[..t.span.start as usize].trim_end();
                before.ends_with(',').then(|| {
                    format!(
                        "A value is missing after the comma: remove the comma before '{f}', \
                         or add the missing item"
                    )
                })
            }
            ("')'" | "']'" | "'}'", None) => {
                let open = match expected {
                    "')'" => '(',
                    "']'" => '[',
                    _ => '{',
                };
                let at = unclosed(self.src, open)?;
                let (line, column) = line_column(self.src, at);
                Some(format!(
                    "The '{open}' at line {line}, column {column} is never closed: add \
                     {} where it should end",
                    &expected[1..expected.len() - 1]
                ))
            }
            _ => None,
        }
    }

    fn span_from(&self, start: Span) -> Span {
        Span::new(
            start.start as usize,
            self.lx.position().max(start.start as usize),
        )
    }

    fn enter(&mut self, at: Span) -> PResult<()> {
        self.charge(at, 1)
    }

    /// Adds `units` to the depth, failing past [`MAX_DEPTH`]. The caller
    /// takes them off again when it returns.
    fn charge(&mut self, at: Span, units: u32) -> PResult<()> {
        self.depth += units;
        if self.depth > MAX_DEPTH {
            return Err(syntax(at, "expression is nested too deeply"));
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    // ---- names and literals ----

    /// The URI of a `Q{...}` name or wildcard: references resolved (in
    /// XQuery) and whitespace collapsed, as for an `xs:anyURI`.
    fn braced_uri(&self, raw: &str, span: Span) -> PResult<String> {
        let uri = if self.xquery {
            resolve_refs(raw, span, self.xml11)?
        } else {
            raw.to_string()
        };
        Ok(uri.split_whitespace().collect::<Vec<_>>().join(" "))
    }

    fn name_from(&self, t: Token) -> PResult<Name> {
        let text = self.text(t);
        match t.kind {
            K::Name => Ok(match text.split_once(':') {
                Some((p, l)) => Name {
                    prefix: Some(p.to_string()),
                    uri: None,
                    local: l.to_string(),
                    span: t.span,
                },
                None => Name {
                    prefix: None,
                    uri: None,
                    local: text.to_string(),
                    span: t.span,
                },
            }),
            K::UriQualifiedName => {
                self.require(Version::V3_0, t.span, "a URI-qualified name")?;
                let close = text.find('}').unwrap_or(text.len());
                let raw = text.get(2..close).unwrap_or("");
                let uri = self.braced_uri(raw, t.span)?;
                Ok(Name {
                    prefix: None,
                    uri: Some(uri),
                    local: text.get(close + 1..).unwrap_or("").to_string(),
                    span: t.span,
                })
            }
            _ => Err(self.unexpected(t, "a name")),
        }
    }

    /// An EQName (lexical QName or `Q{uri}local`).
    fn eqname(&mut self) -> PResult<Name> {
        let t = self.bump()?;
        self.name_from(t)
    }

    fn ncname(&mut self) -> PResult<(String, Span)> {
        let t = self.bump()?;
        if t.kind == K::Name && !self.text(t).contains(':') {
            Ok((self.text(t).to_string(), t.span))
        } else {
            Err(self.unexpected(t, "an NCName"))
        }
    }

    fn var_name(&mut self) -> PResult<Name> {
        self.expect_in(K::Dollar, Mode::Operand, "'$'")?;
        self.eqname()
    }

    fn string_value(&self, t: Token) -> PResult<String> {
        let text = self.text(t);
        let quote = text.chars().next().unwrap_or('"');
        let inner = text.get(1..text.len().saturating_sub(1)).unwrap_or("");
        // XQuery normalizes line ends as XML does; XPath leaves that to
        // its host language.
        let inner = if self.xquery {
            eol(inner, self.xml11)
        } else {
            inner.into()
        };
        let doubled: String = inner.replace(&format!("{quote}{quote}"), &quote.to_string());
        if self.xquery {
            resolve_refs(&doubled, t.span, self.xml11)
        } else {
            Ok(doubled)
        }
    }

    fn string_literal(&mut self) -> PResult<String> {
        let t = self.expect_in(K::StringLiteral, Mode::Operand, "a string literal")?;
        self.string_value(t)
    }

    // ---- modules and prologs ----

    fn module(&mut self) -> PResult<Module> {
        let start = self.peek()?.span;
        let mut version = None;
        let mut module_decl = None;
        let mut prolog = Vec::new();
        if self.xquery {
            let [a, b] = self.peek_n::<2>()?;
            if self.is_kw(a, "xquery") && (self.is_kw(b, "version") || self.is_kw(b, "encoding")) {
                version = Some(self.version_decl()?);
            }
            let [a, b] = self.peek_n::<2>()?;
            if self.is_kw(a, "module") && self.is_kw(b, "namespace") {
                let s = self.bump()?.span;
                self.bump_in(Mode::Operator)?;
                let (prefix, _) = self.ncname()?;
                self.expect(K::Eq, "'='")?;
                let uri = self.string_literal()?;
                self.expect(K::Semicolon, "';'")?;
                module_decl = Some(ModuleDecl {
                    prefix,
                    uri,
                    span: self.span_from(s),
                });
            }
            prolog = self.prolog()?;
        }
        let body = if module_decl.is_some() {
            None
        } else {
            Some(self.expr()?)
        };
        let end = self.bump_in(Mode::Operator)?;
        if end.kind != K::Eof {
            return Err(self.unexpected(end, "end of query"));
        }
        Ok(Module {
            version,
            module_decl,
            prolog,
            body,
            span: Span::new(start.start as usize, self.src.len()),
        })
    }

    fn version_decl(&mut self) -> PResult<VersionDecl> {
        let s = self.bump()?.span;
        let mut decl = VersionDecl {
            version: None,
            encoding: None,
            span: s,
        };
        if self.eat_kw("version")? {
            let t = self.expect_in(K::StringLiteral, Mode::Operand, "a version string")?;
            let v = self.string_value(t)?;
            if !Version::from_xquery(&v).is_some_and(|v| v <= self.version) {
                return Err(SyntaxError::new(
                    "XQST0031",
                    format!("XQuery version \"{v}\" is not supported"),
                    t.span,
                ));
            }
            decl.version = Some(v);
            if self.eat_kw("encoding")? {
                decl.encoding = Some(self.encoding()?);
            }
        } else {
            let t = self.peek_op()?;
            self.require(
                Version::V3_0,
                t.span,
                "an encoding declaration without a version",
            )?;
            self.expect_kw("encoding")?;
            decl.encoding = Some(self.encoding()?);
        }
        self.expect(K::Semicolon, "';'")?;
        decl.span = self.span_from(s);
        Ok(decl)
    }

    fn encoding(&mut self) -> PResult<String> {
        let t = self.expect_in(K::StringLiteral, Mode::Operand, "an encoding name")?;
        let e = self.string_value(t)?;
        let mut chars = e.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if !valid {
            return Err(SyntaxError::new(
                "XQST0087",
                format!("\"{e}\" is not a valid encoding name"),
                t.span,
            ));
        }
        Ok(e)
    }

    fn prolog(&mut self) -> PResult<Vec<PrologDecl>> {
        let mut decls = Vec::new();
        // Setters, namespace declarations and imports must precede variable,
        // function, context item and option declarations.
        let mut seen_second_part = false;
        loop {
            let [a, b, c] = self.peek_n::<3>()?;
            let first_part = if self.is_kw(a, "import") {
                if !(self.is_kw(b, "schema") || self.is_kw(b, "module")) {
                    break;
                }
                true
            } else if self.is_kw(a, "declare") {
                let kw = if b.kind == K::Name { self.text(b) } else { "" };
                match kw {
                    "default" => {
                        let c = if c.kind == K::Name { self.text(c) } else { "" };
                        if !matches!(
                            c,
                            "element" | "function" | "collation" | "order" | "decimal-format"
                        ) {
                            break;
                        }
                        true
                    }
                    "boundary-space" | "base-uri" | "construction" | "ordering"
                    | "copy-namespaces" | "decimal-format" | "namespace" | "ft-option" => true,
                    "variable" | "function" | "context" | "option" => false,
                    "updating" if self.update => false,
                    "revalidation" if self.update => true,
                    _ if b.kind == K::Percent => false,
                    _ => break,
                }
            } else {
                break;
            };
            if first_part && seen_second_part {
                return Err(syntax(
                    a.span,
                    "setters, namespace declarations and imports must come before variable, function and option declarations",
                ));
            }
            seen_second_part |= !first_part;
            let decl = self.prolog_decl()?;
            self.expect(K::Semicolon, "';'")?;
            decls.push(decl);
        }
        Ok(decls)
    }

    fn prolog_decl(&mut self) -> PResult<PrologDecl> {
        let first = self.bump()?;
        let s = first.span;
        if self.text(first) == "import" {
            return self.import(s);
        }
        // `declare`
        let t = self.peek_op()?;
        if t.kind == K::Percent || (self.update && self.is_kw(t, "updating")) {
            let annotations = self.decl_annotations()?;
            return self.annotated_decl(s, annotations);
        }
        let kw_tok = self.bump_in(Mode::Operator)?;
        let kw = self.text(kw_tok);
        if matches!(kw, "decimal-format" | "context") {
            self.require(Version::V3_0, kw_tok.span, "this declaration")?;
        }
        match kw {
            "default" => {
                let what = self.bump_in(Mode::Operator)?;
                match self.text(what) {
                    "element" | "function" => {
                        let element = self.text(what) == "element";
                        self.expect_kw("namespace")?;
                        let uri = self.string_literal()?;
                        Ok(PrologDecl::DefaultNamespace {
                            element,
                            uri,
                            span: self.span_from(s),
                        })
                    }
                    "collation" => {
                        let uri = self.string_literal()?;
                        Ok(PrologDecl::DefaultCollation {
                            uri,
                            span: self.span_from(s),
                        })
                    }
                    "order" => {
                        self.expect_kw("empty")?;
                        let greatest = self.one_of(&["greatest", "least"])? == "greatest";
                        Ok(PrologDecl::EmptyOrder {
                            greatest,
                            span: self.span_from(s),
                        })
                    }
                    "decimal-format" => {
                        self.require(Version::V3_0, what.span, "a decimal-format declaration")?;
                        self.decimal_format(s, None)
                    }
                    _ => Err(self.unexpected(what, "a default declaration")),
                }
            }
            "boundary-space" => {
                let preserve = self.one_of(&["preserve", "strip"])? == "preserve";
                Ok(PrologDecl::BoundarySpace {
                    preserve,
                    span: self.span_from(s),
                })
            }
            "base-uri" => {
                // An xs:anyURI value: whitespace is collapsed.
                let uri = self.string_literal()?;
                Ok(PrologDecl::BaseUri {
                    uri: uri.split_whitespace().collect::<Vec<_>>().join(" "),
                    span: self.span_from(s),
                })
            }
            "construction" => {
                let preserve = self.one_of(&["preserve", "strip"])? == "preserve";
                Ok(PrologDecl::Construction {
                    preserve,
                    span: self.span_from(s),
                })
            }
            "ordering" => {
                let ordered = self.one_of(&["ordered", "unordered"])? == "ordered";
                Ok(PrologDecl::OrderingMode {
                    ordered,
                    span: self.span_from(s),
                })
            }
            "copy-namespaces" => {
                let preserve = self.one_of(&["preserve", "no-preserve"])? == "preserve";
                self.expect(K::Comma, "','")?;
                let inherit = self.one_of(&["inherit", "no-inherit"])? == "inherit";
                Ok(PrologDecl::CopyNamespaces {
                    preserve,
                    inherit,
                    span: self.span_from(s),
                })
            }
            "decimal-format" => {
                let name = self.eqname()?;
                self.decimal_format(s, Some(name))
            }
            "namespace" => {
                let (prefix, _) = self.ncname()?;
                self.expect(K::Eq, "'='")?;
                let uri = self.string_literal()?;
                Ok(PrologDecl::Namespace {
                    prefix,
                    uri,
                    span: self.span_from(s),
                })
            }
            "context" => {
                self.expect_kw("item")?;
                let ty = if self.eat_kw("as")? {
                    Some(self.item_type()?)
                } else {
                    None
                };
                let (external, value) = self.decl_value()?;
                Ok(PrologDecl::ContextItem {
                    ty,
                    external,
                    value,
                    span: self.span_from(s),
                })
            }
            "variable" | "function" => {
                self.lx.reset(self.lx.position() - kw.len());
                self.annotated_decl(s, Vec::new())
            }
            "revalidation" if self.update => {
                let mode = match self.one_of(&["strict", "lax", "skip"])? {
                    "strict" => Revalidation::Strict,
                    "lax" => Revalidation::Lax,
                    _ => Revalidation::Skip,
                };
                Ok(PrologDecl::Revalidation {
                    mode,
                    span: self.span_from(s),
                })
            }
            "ft-option" => Ok(PrologDecl::FtOption {
                options: self.ft_match_options_required()?,
                span: self.span_from(s),
            }),
            "option" => {
                let name = self.eqname()?;
                let value = self.string_literal()?;
                Ok(PrologDecl::Option {
                    name,
                    value,
                    span: self.span_from(s),
                })
            }
            _ => Err(syntax(first.span, "unknown declaration")),
        }
    }

    fn one_of(&mut self, options: &[&str]) -> PResult<&'s str> {
        let t = self.bump_in(Mode::Operator)?;
        let text = self.text(t);
        if t.kind == K::Name && options.contains(&text) {
            Ok(text)
        } else {
            Err(self.unexpected(t, &options.join(" or ")))
        }
    }

    /// `:= value` or `external (:= default)?`.
    fn decl_value(&mut self) -> PResult<(bool, Option<Expr>)> {
        if self.eat_kw("external")? {
            if let Some(t) = self.eat(K::Assign)? {
                self.require(
                    Version::V3_0,
                    t.span,
                    "a default value for an external variable",
                )?;
                return Ok((true, Some(self.expr_single()?)));
            }
            return Ok((true, None));
        }
        self.expect(K::Assign, "':=' or 'external'")?;
        Ok((false, Some(self.expr_single()?)))
    }

    fn decimal_format(&mut self, s: Span, name: Option<Name>) -> PResult<PrologDecl> {
        let mut properties = Vec::new();
        loop {
            let t = self.peek_op()?;
            if t.kind != K::Name {
                break;
            }
            const PROPERTIES: &[&str] = &[
                "decimal-separator",
                "grouping-separator",
                "infinity",
                "minus-sign",
                "NaN",
                "percent",
                "per-mille",
                "zero-digit",
                "digit",
                "pattern-separator",
                "exponent-separator",
            ];
            if !PROPERTIES.contains(&self.text(t))
                || (self.text(t) == "exponent-separator" && self.version < Version::V3_1)
            {
                return Err(syntax(
                    t.span,
                    format!("'{}' is not a decimal-format property", self.text(t)),
                ));
            }
            self.bump_in(Mode::Operator)?;
            self.expect(K::Eq, "'='")?;
            let value = self.string_literal()?;
            properties.push((self.text(t).to_string(), value));
        }
        Ok(PrologDecl::DecimalFormat {
            name,
            properties,
            span: self.span_from(s),
        })
    }

    fn import(&mut self, s: Span) -> PResult<PrologDecl> {
        let kind = self.one_of(&["schema", "module"])?;
        let mut prefix = None;
        let mut default_element = false;
        if self.eat_kw("namespace")? {
            prefix = Some(self.ncname()?.0);
            self.expect(K::Eq, "'='")?;
        } else if kind == "schema" && self.at_kw("default")? {
            self.bump_in(Mode::Operator)?;
            self.expect_kw("element")?;
            self.expect_kw("namespace")?;
            default_element = true;
        }
        let uri = self.string_literal()?;
        let mut locations = Vec::new();
        if self.eat_kw("at")? {
            locations.push(self.string_literal()?);
            while self.eat(K::Comma)?.is_some() {
                locations.push(self.string_literal()?);
            }
        }
        let span = self.span_from(s);
        Ok(if kind == "schema" {
            PrologDecl::SchemaImport {
                prefix,
                default_element,
                uri,
                locations,
                span,
            }
        } else {
            PrologDecl::ModuleImport {
                prefix,
                uri,
                locations,
                span,
            }
        })
    }

    fn annotations(&mut self) -> PResult<Vec<Annotation>> {
        let mut out = Vec::new();
        while self.peek()?.kind == K::Percent {
            self.bump()?;
            let name = self.eqname()?;
            let mut values = Vec::new();
            if self.eat(K::LParen)?.is_some() {
                loop {
                    values.push(self.literal_for_annotation()?);
                    if self.eat(K::Comma)?.is_none() {
                        break;
                    }
                }
                self.expect(K::RParen, "')'")?;
            }
            out.push(Annotation { name, values });
        }
        Ok(out)
    }

    /// The annotations of a variable or function declaration: `%name(...)`
    /// annotations and, with Update, the compatibility annotation
    /// `updating`, which stands for `%updating`.
    fn decl_annotations(&mut self) -> PResult<Vec<Annotation>> {
        let mut out = Vec::new();
        loop {
            let t = self.peek()?;
            if t.kind == K::Percent {
                self.require(Version::V3_0, t.span, "an annotation")?;
                out.extend(self.annotations()?);
            } else if self.update && self.is_kw(t, "updating") {
                self.bump()?;
                out.push(Annotation {
                    name: Name {
                        prefix: None,
                        uri: None,
                        local: "updating".to_string(),
                        span: t.span,
                    },
                    values: Vec::new(),
                });
            } else {
                return Ok(out);
            }
        }
    }

    fn literal_for_annotation(&mut self) -> PResult<Literal> {
        let t = self.bump()?;
        let text = self.text(t).to_string();
        Ok(match t.kind {
            K::StringLiteral => Literal::String(self.string_value(t)?),
            K::IntegerLiteral => Literal::Integer(text),
            K::DecimalLiteral => Literal::Decimal(text),
            K::DoubleLiteral => Literal::Double(text),
            _ => return Err(self.unexpected(t, "a literal")),
        })
    }

    fn annotated_decl(&mut self, s: Span, annotations: Vec<Annotation>) -> PResult<PrologDecl> {
        let kw = self.one_of(&["variable", "function"])?;
        if kw == "variable" {
            let name = self.var_name()?;
            let ty = self.type_declaration()?;
            let (external, value) = self.decl_value()?;
            return Ok(PrologDecl::Variable {
                annotations,
                name,
                ty,
                external,
                value,
                span: self.span_from(s),
            });
        }
        let name = self.eqname()?;
        // XQuery 1.0 restricted only function calls, not declarations.
        if self.version >= Version::V3_0 {
            self.check_function_name(&name)?;
        }
        let params = self.param_list()?;
        let ret = self.type_declaration()?;
        let (external, body) = if self.eat_kw("external")? {
            (true, None)
        } else {
            (false, self.enclosed()?.map(|b| *b))
        };
        Ok(PrologDecl::Function {
            annotations,
            name,
            params,
            ret,
            external,
            body,
            span: self.span_from(s),
        })
    }

    fn param_list(&mut self) -> PResult<Vec<Param>> {
        self.expect(K::LParen, "'('")?;
        let mut params = Vec::new();
        if self.eat(K::RParen)?.is_some() {
            return Ok(params);
        }
        loop {
            let name = self.var_name()?;
            let ty = self.type_declaration()?;
            params.push(Param { name, ty });
            if self.eat(K::Comma)?.is_none() {
                break;
            }
        }
        self.expect(K::RParen, "')'")?;
        Ok(params)
    }

    fn type_declaration(&mut self) -> PResult<Option<SequenceType>> {
        if self.eat_kw("as")? {
            Ok(Some(self.sequence_type()?))
        } else {
            Ok(None)
        }
    }

    /// `{ Expr? }`, where the expression may be left out only from 3.1 on.
    fn enclosed(&mut self) -> PResult<Option<Box<Expr>>> {
        self.expect_in(K::LBrace, Mode::Operator, "'{'")?;
        self.enclosed_rest()
    }

    /// `{ Expr? }` in a construct whose expression was optional in every
    /// version (computed element, attribute and processing-instruction
    /// constructors, extension expressions).
    fn enclosed_opt(&mut self) -> PResult<Option<Box<Expr>>> {
        self.expect_in(K::LBrace, Mode::Operator, "'{'")?;
        self.enclosed_rest_in(Version::V1_0)
    }

    /// The rest of an enclosed expression after `{`.
    fn enclosed_rest(&mut self) -> PResult<Option<Box<Expr>>> {
        self.enclosed_rest_in(Version::V3_1)
    }

    /// The rest of an enclosed expression after `{`, which may be empty from
    /// version `empty_since` on.
    fn enclosed_rest_in(&mut self, empty_since: Version) -> PResult<Option<Box<Expr>>> {
        let t = self.peek()?;
        if t.kind == K::RBrace {
            if self.version < empty_since {
                return Err(syntax(
                    t.span,
                    format!(
                        "an enclosed expression cannot be empty in version {}",
                        self.version
                    ),
                ));
            }
            self.bump()?;
            return Ok(None);
        }
        let e = self.expr()?;
        self.expect_rbrace()?;
        Ok(Some(Box::new(e)))
    }

    /// Rejects unprefixed reserved names as function names.
    fn check_function_name(&self, name: &Name) -> PResult<()> {
        if name.prefix.is_none()
            && name.uri.is_none()
            && RESERVED_FUNCTION_NAMES
                .iter()
                .any(|(n, since)| *n == name.local && self.version >= *since)
        {
            return Err(syntax(
                name.span,
                format!("'{}' cannot be used as a function name", name.local),
            ));
        }
        Ok(())
    }

    /// Whether `text` followed by `(` starts a kind test.
    fn is_kind_test_name(&self, text: &str) -> bool {
        KIND_TEST_NAMES.contains(&text)
            && (text != "namespace-node" || self.version >= Version::V3_0)
    }

    /// Rejects a construct that is newer than the version being parsed.
    fn require(&self, since: Version, span: Span, what: &str) -> PResult<()> {
        if self.version < since {
            return Err(syntax(
                span,
                format!("{what} requires version {since}, not {}", self.version),
            ));
        }
        Ok(())
    }

    // ---- expressions ----

    /// `Expr ::= ExprSingle ("," ExprSingle)*`
    fn expr(&mut self) -> PResult<Expr> {
        let first = self.expr_single()?;
        if self.peek_op()?.kind != K::Comma {
            return Ok(first);
        }
        let start = first.span;
        let mut items = vec![first];
        while self.eat(K::Comma)?.is_some() {
            items.push(self.expr_single()?);
        }
        Ok(Expr::new(ExprKind::Sequence(items), self.span_from(start)))
    }

    fn expr_single(&mut self) -> PResult<Expr> {
        let [a, b] = self.peek_n::<2>()?;
        self.enter(a.span)?;
        let result = self.expr_single_inner(a, b);
        self.leave();
        result
    }

    fn expr_single_inner(&mut self, a: Token, b: Token) -> PResult<Expr> {
        if a.kind == K::Name {
            match (self.text(a), b.kind) {
                ("for", K::Dollar) | ("let", K::Dollar) => return self.flwor(),
                ("let", K::Name) if self.is_kw(b, "score") => return self.flwor(),
                ("for", K::Name)
                    if self.xquery
                        && self.version >= Version::V3_0
                        && matches!(self.text(b), "tumbling" | "sliding") =>
                {
                    return self.flwor();
                }
                ("some", K::Dollar) | ("every", K::Dollar) => return self.quantified(),
                ("if", K::LParen) => return self.if_expr(),
                ("switch", K::LParen) if self.xquery && self.version >= Version::V3_0 => {
                    return self.switch();
                }
                ("typeswitch", K::LParen) if self.xquery => return self.typeswitch(),
                ("try", K::LBrace) if self.xquery && self.version >= Version::V3_0 => {
                    return self.try_catch();
                }
                _ => {}
            }
            if self.update {
                if let Some(e) = self.update_expr(a, b)? {
                    return Ok(e);
                }
            }
        }
        // Released whether or not the operand parsed, like `leave`.
        let charged = self.charge(a.span, OPERATOR_CHAIN_COST);
        let result = charged.and_then(|()| self.or_expr());
        self.depth -= OPERATOR_CHAIN_COST;
        result
    }

    fn flwor(&mut self) -> PResult<Expr> {
        let start = self.peek()?.span;
        let mut clauses = Vec::new();
        // XQuery 1.0 fixes the clause order: `for` and `let` clauses, then
        // at most one `where`, then at most one `order by`. This counts the
        // stages passed (0: for/let, 1: where, 2: order by).
        let mut stage = 0;
        let fixed_order = self.version < Version::V3_0;
        let mut ordered = |p: &Self, t: Token, at: u8| -> PResult<()> {
            if fixed_order && stage >= at.max(1) {
                return Err(syntax(
                    t.span,
                    format!(
                        "this clause cannot follow the clauses before it in version {}",
                        p.version
                    ),
                ));
            }
            stage = stage.max(at);
            Ok(())
        };
        loop {
            let [a, b] = self.peek_n::<2>()?;
            let kw = if a.kind == K::Name { self.text(a) } else { "" };
            let first = clauses.is_empty();
            match kw {
                "for" if b.kind == K::Dollar => {
                    ordered(self, a, 0)?;
                    self.bump()?;
                    clauses.extend(self.for_clause()?);
                }
                "for" if self.xquery => {
                    self.require(Version::V3_0, a.span, "a window clause")?;
                    self.bump()?;
                    clauses.push(self.window_clause()?);
                }
                "let" if b.kind == K::Dollar || self.is_kw(b, "score") => {
                    if !self.xquery {
                        self.require(Version::V3_0, a.span, "a let expression")?;
                    }
                    ordered(self, a, 0)?;
                    self.bump()?;
                    clauses.extend(self.let_clause()?);
                }
                _ if first || !self.xquery => break,
                "where" => {
                    ordered(self, a, 1)?;
                    self.bump()?;
                    clauses.push(Clause::Where(self.expr_single()?));
                }
                "group" if self.is_kw(b, "by") => {
                    self.require(Version::V3_0, a.span, "a group by clause")?;
                    self.bump()?;
                    self.bump_in(Mode::Operator)?;
                    clauses.push(self.group_by()?);
                }
                "order" if self.is_kw(b, "by") => {
                    ordered(self, a, 2)?;
                    self.bump()?;
                    self.bump_in(Mode::Operator)?;
                    clauses.push(self.order_by(false)?);
                }
                "stable" if self.is_kw(b, "order") => {
                    ordered(self, a, 2)?;
                    self.bump()?;
                    self.bump_in(Mode::Operator)?;
                    self.expect_kw("by")?;
                    clauses.push(self.order_by(true)?);
                }
                "count" if b.kind == K::Dollar => {
                    self.require(Version::V3_0, a.span, "a count clause")?;
                    self.bump()?;
                    clauses.push(Clause::Count(self.var_name()?));
                }
                _ => break,
            }
            if !self.xquery {
                break;
            }
        }
        self.expect_kw("return")?;
        let ret = self.expr_single()?;
        Ok(Expr::new(
            ExprKind::Flwor {
                clauses,
                ret: Box::new(ret),
            },
            self.span_from(start),
        ))
    }

    /// The bindings of a `for` clause. A binding with a score variable
    /// (XQuery Full Text) becomes a clause of its own, as a `for` clause
    /// with several bindings is a series of clauses.
    fn for_clause(&mut self) -> PResult<Vec<Clause>> {
        let mut clauses = Vec::new();
        let mut bindings = Vec::new();
        loop {
            let var = self.var_name()?;
            let (mut ty, mut allowing_empty, mut position) = (None, false, None);
            if self.xquery {
                ty = self.type_declaration()?;
                if self.at_kw("allowing")? {
                    let t = self.bump_in(Mode::Operator)?;
                    self.require(Version::V3_0, t.span, "'allowing empty'")?;
                    self.expect_kw("empty")?;
                    allowing_empty = true;
                }
                if self.eat_kw("at")? {
                    position = Some(self.var_name()?);
                }
            }
            let score = if self.eat_kw("score")? {
                Some(self.var_name()?)
            } else {
                None
            };
            self.expect_kw("in")?;
            let expr = self.expr_single()?;
            let binding = ForBinding {
                var,
                ty,
                allowing_empty,
                position,
                expr,
            };
            match score {
                Some(score) => {
                    if !bindings.is_empty() {
                        clauses.push(Clause::For(std::mem::take(&mut bindings)));
                    }
                    clauses.push(Clause::ForScore {
                        binding: Box::new(binding),
                        score,
                    });
                }
                None => bindings.push(binding),
            }
            if self.eat(K::Comma)?.is_none() {
                break;
            }
        }
        if !bindings.is_empty() {
            clauses.push(Clause::For(bindings));
        }
        Ok(clauses)
    }

    /// The bindings of a `let` clause. A score binding (XQuery Full
    /// Text) becomes a clause of its own, as a `let` clause with several
    /// bindings is a series of clauses.
    fn let_clause(&mut self) -> PResult<Vec<Clause>> {
        let mut clauses = Vec::new();
        let mut bindings = Vec::new();
        loop {
            if self.eat_kw("score")? {
                let score = self.var_name()?;
                self.expect(K::Assign, "':='")?;
                let expr = self.expr_single()?;
                if !bindings.is_empty() {
                    clauses.push(Clause::Let(std::mem::take(&mut bindings)));
                }
                clauses.push(Clause::LetScore { score, expr });
                if self.eat(K::Comma)?.is_none() {
                    break;
                }
                continue;
            }
            let var = self.var_name()?;
            let ty = if self.xquery {
                self.type_declaration()?
            } else {
                None
            };
            self.expect(K::Assign, "':='")?;
            let expr = self.expr_single()?;
            bindings.push(LetBinding { var, ty, expr });
            if self.eat(K::Comma)?.is_none() {
                break;
            }
        }
        if !bindings.is_empty() {
            clauses.push(Clause::Let(bindings));
        }
        Ok(clauses)
    }

    fn window_clause(&mut self) -> PResult<Clause> {
        let tumbling = self.one_of(&["tumbling", "sliding"])? == "tumbling";
        self.expect_kw("window")?;
        let var = self.var_name()?;
        let ty = self.type_declaration()?;
        self.expect_kw("in")?;
        let expr = self.expr_single()?;
        self.expect_kw("start")?;
        let start = self.window_condition()?;
        let end = if self.at_kw("only")? {
            self.bump_in(Mode::Operator)?;
            self.expect_kw("end")?;
            Some((true, self.window_condition()?))
        } else if self.eat_kw("end")? {
            Some((false, self.window_condition()?))
        } else if tumbling {
            None
        } else {
            let t = self.peek_op()?;
            return Err(self.unexpected(t, "'end' (a sliding window needs an end condition)"));
        };
        Ok(Clause::Window(Box::new(WindowClause {
            tumbling,
            var,
            ty,
            expr,
            start,
            end,
        })))
    }

    fn window_condition(&mut self) -> PResult<WindowCondition> {
        let current = if self.peek()?.kind == K::Dollar {
            Some(self.var_name()?)
        } else {
            None
        };
        let position = if self.eat_kw("at")? {
            Some(self.var_name()?)
        } else {
            None
        };
        let previous = if self.eat_kw("previous")? {
            Some(self.var_name()?)
        } else {
            None
        };
        let next = if self.eat_kw("next")? {
            Some(self.var_name()?)
        } else {
            None
        };
        self.expect_kw("when")?;
        let when = self.expr_single()?;
        Ok(WindowCondition {
            current,
            position,
            previous,
            next,
            when,
        })
    }

    fn group_by(&mut self) -> PResult<Clause> {
        let mut specs = Vec::new();
        loop {
            let var = self.var_name()?;
            let ty = self.type_declaration()?;
            let expr = if ty.is_some() {
                self.expect(K::Assign, "':='")?;
                Some(self.expr_single()?)
            } else if self.eat(K::Assign)?.is_some() {
                Some(self.expr_single()?)
            } else {
                None
            };
            let collation = if self.eat_kw("collation")? {
                Some(self.string_literal()?)
            } else {
                None
            };
            specs.push(GroupingSpec {
                var,
                ty,
                expr,
                collation,
            });
            if self.eat(K::Comma)?.is_none() {
                break;
            }
        }
        Ok(Clause::GroupBy(specs))
    }

    fn order_by(&mut self, stable: bool) -> PResult<Clause> {
        let mut specs = Vec::new();
        loop {
            let expr = self.expr_single()?;
            let descending = if self.eat_kw("ascending")? {
                Some(false)
            } else if self.eat_kw("descending")? {
                Some(true)
            } else {
                None
            };
            let empty_greatest = if self.eat_kw("empty")? {
                Some(self.one_of(&["greatest", "least"])? == "greatest")
            } else {
                None
            };
            let collation = if self.eat_kw("collation")? {
                Some(self.string_literal()?)
            } else {
                None
            };
            specs.push(OrderSpec {
                expr,
                descending,
                empty_greatest,
                collation,
            });
            if self.eat(K::Comma)?.is_none() {
                break;
            }
        }
        Ok(Clause::OrderBy { stable, specs })
    }

    fn quantified(&mut self) -> PResult<Expr> {
        let start = self.bump()?;
        let every = self.text(start) == "every";
        let mut bindings = Vec::new();
        loop {
            let var = self.var_name()?;
            let ty = if self.xquery {
                self.type_declaration()?
            } else {
                None
            };
            self.expect_kw("in")?;
            let e = self.expr_single()?;
            bindings.push((var, ty, e));
            if self.eat(K::Comma)?.is_none() {
                break;
            }
        }
        self.expect_kw("satisfies")?;
        let satisfies = Box::new(self.expr_single()?);
        Ok(Expr::new(
            ExprKind::Quantified {
                every,
                bindings,
                satisfies,
            },
            self.span_from(start.span),
        ))
    }

    fn paren_expr(&mut self) -> PResult<Expr> {
        self.expect(K::LParen, "'('")?;
        let e = self.expr()?;
        self.expect(K::RParen, "')'")?;
        Ok(e)
    }

    fn if_expr(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let cond = Box::new(self.paren_expr()?);
        self.expect_kw("then")?;
        let then = Box::new(self.expr_single()?);
        self.expect_kw("else")?;
        let otherwise = Box::new(self.expr_single()?);
        Ok(Expr::new(
            ExprKind::If {
                cond,
                then,
                otherwise,
            },
            self.span_from(start),
        ))
    }

    fn switch(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let operand = Box::new(self.paren_expr()?);
        let mut cases = Vec::new();
        while self.at_kw("case")? {
            let mut operands = Vec::new();
            while self.eat_kw("case")? {
                operands.push(self.expr_single()?);
            }
            self.expect_kw("return")?;
            let ret = self.expr_single()?;
            cases.push(SwitchCase { operands, ret });
        }
        if cases.is_empty() {
            let t = self.peek_op()?;
            return Err(self.unexpected(t, "'case'"));
        }
        self.expect_kw("default")?;
        self.expect_kw("return")?;
        let default = Box::new(self.expr_single()?);
        Ok(Expr::new(
            ExprKind::Switch {
                operand,
                cases,
                default,
            },
            self.span_from(start),
        ))
    }

    fn typeswitch(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let operand = Box::new(self.paren_expr()?);
        let mut cases = Vec::new();
        while self.eat_kw("case")? {
            let var = if self.peek()?.kind == K::Dollar {
                let v = self.var_name()?;
                self.expect_kw("as")?;
                Some(v)
            } else {
                None
            };
            let mut types = vec![self.sequence_type()?];
            while let Some(bar) = self.eat(K::Bar)? {
                self.require(Version::V3_0, bar.span, "a union of types in a case clause")?;
                types.push(self.sequence_type()?);
            }
            self.expect_kw("return")?;
            let ret = self.expr_single()?;
            cases.push(TypeswitchCase { var, types, ret });
        }
        if cases.is_empty() {
            let t = self.peek_op()?;
            return Err(self.unexpected(t, "'case'"));
        }
        self.expect_kw("default")?;
        let default_var = if self.peek()?.kind == K::Dollar {
            Some(self.var_name()?)
        } else {
            None
        };
        self.expect_kw("return")?;
        let default = Box::new(self.expr_single()?);
        Ok(Expr::new(
            ExprKind::Typeswitch {
                operand,
                cases,
                default_var,
                default,
            },
            self.span_from(start),
        ))
    }

    fn try_catch(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let body = self.enclosed()?;
        let mut catches = Vec::new();
        while self.eat_kw("catch")? {
            let mut tests = vec![self.name_test()?];
            while self.eat(K::Bar)?.is_some() {
                tests.push(self.name_test()?);
            }
            let body = self
                .enclosed()?
                .map(|b| *b)
                .unwrap_or_else(|| Expr::new(ExprKind::Sequence(Vec::new()), Span::default()));
            catches.push(CatchClause { tests, body });
        }
        if catches.is_empty() {
            let t = self.peek_op()?;
            return Err(self.unexpected(t, "'catch'"));
        }
        Ok(Expr::new(
            ExprKind::TryCatch { body, catches },
            self.span_from(start),
        ))
    }

    /// The XQuery Update expressions that start an `ExprSingle`: `insert`,
    /// `delete`, `replace`, `rename` and `copy`. `None` when `a b` starts
    /// none of them, so a path such as `delete/node` still parses.
    fn update_expr(&mut self, a: Token, b: Token) -> PResult<Option<Expr>> {
        let node_kw = |p: &Self, t: Token| p.is_kw(t, "node") || p.is_kw(t, "nodes");
        let e = match self.text(a) {
            "insert" if node_kw(self, b) => self.insert_expr()?,
            "delete" if node_kw(self, b) => self.delete_expr()?,
            "replace" if self.is_kw(b, "node") || self.is_kw(b, "value") => {
                if self.is_kw(b, "value") {
                    let [_, _, c] = self.peek_n::<3>()?;
                    if !self.is_kw(c, "of") {
                        return Ok(None);
                    }
                }
                self.replace_expr()?
            }
            "rename" if self.is_kw(b, "node") => self.rename_expr()?,
            "copy" if b.kind == K::Dollar => self.copy_modify()?,
            _ => return Ok(None),
        };
        Ok(Some(e))
    }

    /// `insert (node|nodes) SourceExpr InsertExprTargetChoice TargetExpr`
    fn insert_expr(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let kw = self.bump_in(Mode::Operator)?;
        let plural = self.text(kw) == "nodes";
        let source = Box::new(self.expr_single()?);
        let t = self.bump_in(Mode::Operator)?;
        let position = match (t.kind, self.text(t)) {
            (K::Name, "into") => InsertPosition::Into,
            (K::Name, "after") => InsertPosition::After,
            (K::Name, "before") => InsertPosition::Before,
            (K::Name, "as") => {
                let first = self.one_of(&["first", "last"])? == "first";
                self.expect_kw("into")?;
                if first {
                    InsertPosition::AsFirstInto
                } else {
                    InsertPosition::AsLastInto
                }
            }
            _ => {
                return Err(self.unexpected(
                    t,
                    "'into', 'as first into', 'as last into', 'after' or 'before'",
                ));
            }
        };
        let target = Box::new(self.expr_single()?);
        Ok(Expr::new(
            ExprKind::Insert {
                source,
                position,
                target,
                plural,
            },
            self.span_from(start),
        ))
    }

    /// `delete (node|nodes) TargetExpr`
    fn delete_expr(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let kw = self.bump_in(Mode::Operator)?;
        let plural = self.text(kw) == "nodes";
        let target = Box::new(self.expr_single()?);
        Ok(Expr::new(
            ExprKind::Delete { target, plural },
            self.span_from(start),
        ))
    }

    /// `replace ("value" "of")? "node" TargetExpr "with" ExprSingle`
    fn replace_expr(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let value_of = self.eat_kw("value")?;
        if value_of {
            self.expect_kw("of")?;
        }
        self.expect_kw("node")?;
        let target = Box::new(self.expr_single()?);
        self.expect_kw("with")?;
        let replacement = Box::new(self.expr_single()?);
        Ok(Expr::new(
            ExprKind::Replace {
                value_of,
                target,
                replacement,
            },
            self.span_from(start),
        ))
    }

    /// `rename node TargetExpr as NewNameExpr`
    fn rename_expr(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        self.expect_kw("node")?;
        let target = Box::new(self.expr_single()?);
        self.expect_kw("as")?;
        let name = Box::new(self.expr_single()?);
        Ok(Expr::new(
            ExprKind::Rename { target, name },
            self.span_from(start),
        ))
    }

    /// `copy $v := ExprSingle ("," $v := ExprSingle)* modify ExprSingle
    /// return ExprSingle`
    fn copy_modify(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let mut bindings = Vec::new();
        loop {
            let var = self.var_name()?;
            self.expect(K::Assign, "':='")?;
            bindings.push((var, self.expr_single()?));
            if self.eat(K::Comma)?.is_none() {
                break;
            }
        }
        self.expect_kw("modify")?;
        let modify = Box::new(self.expr_single()?);
        self.expect_kw("return")?;
        let ret = Box::new(self.expr_single()?);
        Ok(Expr::new(
            ExprKind::CopyModify {
                bindings,
                modify,
                ret,
            },
            self.span_from(start),
        ))
    }

    /// `invoke updating PrimaryExpr "(" (ExprSingle ("," ExprSingle)*)? ")"`
    fn invoke_updating(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        self.bump_in(Mode::Operator)?;
        let function = Box::new(self.primary()?);
        self.expect(K::LParen, "'('")?;
        let mut args = Vec::new();
        if self.eat(K::RParen)?.is_none() {
            loop {
                args.push(self.expr_single()?);
                if self.eat(K::Comma)?.is_none() {
                    break;
                }
            }
            self.expect(K::RParen, "')'")?;
        }
        Ok(Expr::new(
            ExprKind::InvokeUpdating { function, args },
            self.span_from(start),
        ))
    }

    fn binary(&self, op: BinaryOp, lhs: Expr, rhs: Expr) -> Expr {
        let span = lhs.span.to(rhs.span);
        Expr::new(
            ExprKind::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            },
            span,
        )
    }

    /// Runs `f`, which may [`enter`](Self::enter) any number of times
    /// without leaving: each node a loop wraps around the previous one makes
    /// the tree one level deeper, so loops count toward [`MAX_DEPTH`] too.
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> PResult<T>) -> PResult<T> {
        let depth = self.depth;
        let r = f(self);
        self.depth = depth;
        r
    }

    /// A left-associative chain of binary operators.
    fn chain(
        &mut self,
        next: fn(&mut Self) -> PResult<Expr>,
        op_of: fn(&Self, Token) -> Option<BinaryOp>,
    ) -> PResult<Expr> {
        self.nested(|p| p.chain_inner(next, op_of))
    }

    fn chain_inner(
        &mut self,
        next: fn(&mut Self) -> PResult<Expr>,
        op_of: fn(&Self, Token) -> Option<BinaryOp>,
    ) -> PResult<Expr> {
        let mut lhs = next(self)?;
        loop {
            let t = self.peek_op()?;
            let Some(op) = op_of(self, t) else {
                return Ok(lhs);
            };
            self.require(t.kind.since(), t.span, "this operator")?;
            self.enter(t.span)?;
            self.bump_in(Mode::Operator)?;
            let rhs = next(self)?;
            lhs = self.binary(op, lhs, rhs);
        }
    }

    fn or_expr(&mut self) -> PResult<Expr> {
        self.chain(Self::and_expr, |p, t| {
            p.is_kw(t, "or").then_some(BinaryOp::Or)
        })
    }

    fn and_expr(&mut self) -> PResult<Expr> {
        self.chain(Self::comparison, |p, t| {
            p.is_kw(t, "and").then_some(BinaryOp::And)
        })
    }

    fn comparison(&mut self) -> PResult<Expr> {
        let lhs = self.ft_contains()?;
        let t = self.peek_op()?;
        let op = match t.kind {
            K::Eq => BinaryOp::GenEq,
            K::NotEq => BinaryOp::GenNe,
            K::Lt => BinaryOp::GenLt,
            K::LtEq => BinaryOp::GenLe,
            K::Gt => BinaryOp::GenGt,
            K::GtEq => BinaryOp::GenGe,
            K::LtLt => BinaryOp::Precedes,
            K::GtGt => BinaryOp::Follows,
            K::Name => match self.text(t) {
                "eq" => BinaryOp::ValEq,
                "ne" => BinaryOp::ValNe,
                "lt" => BinaryOp::ValLt,
                "le" => BinaryOp::ValLe,
                "gt" => BinaryOp::ValGt,
                "ge" => BinaryOp::ValGe,
                "is" => BinaryOp::Is,
                _ => return Ok(lhs),
            },
            _ => return Ok(lhs),
        };
        self.bump_in(Mode::Operator)?;
        let rhs = self.ft_contains()?;
        Ok(self.binary(op, lhs, rhs))
    }

    fn concat(&mut self) -> PResult<Expr> {
        self.chain(Self::range, |_, t| {
            (t.kind == K::BarBar).then_some(BinaryOp::Concat)
        })
    }

    fn range(&mut self) -> PResult<Expr> {
        let lhs = self.additive()?;
        if self.eat_kw("to")? {
            let rhs = self.additive()?;
            return Ok(self.binary(BinaryOp::Range, lhs, rhs));
        }
        Ok(lhs)
    }

    fn additive(&mut self) -> PResult<Expr> {
        self.chain(Self::multiplicative, |_, t| match t.kind {
            K::Plus => Some(BinaryOp::Add),
            K::Minus => Some(BinaryOp::Sub),
            _ => None,
        })
    }

    fn multiplicative(&mut self) -> PResult<Expr> {
        self.chain(Self::union, |p, t| match t.kind {
            K::Star => Some(BinaryOp::Mul),
            K::Name => match p.text(t) {
                "div" => Some(BinaryOp::Div),
                "idiv" => Some(BinaryOp::IDiv),
                "mod" => Some(BinaryOp::Mod),
                _ => None,
            },
            _ => None,
        })
    }

    fn union(&mut self) -> PResult<Expr> {
        self.chain(Self::intersect, |p, t| {
            (t.kind == K::Bar || p.is_kw(t, "union")).then_some(BinaryOp::Union)
        })
    }

    fn intersect(&mut self) -> PResult<Expr> {
        self.chain(Self::instance_of, |p, t| {
            if p.is_kw(t, "intersect") {
                Some(BinaryOp::Intersect)
            } else if p.is_kw(t, "except") {
                Some(BinaryOp::Except)
            } else {
                None
            }
        })
    }

    /// `keyword1 keyword2` operator lookahead (`instance of`, `treat as`, ...).
    fn at_two_kw(&mut self, a: &str, b: &str) -> PResult<bool> {
        let pos = self.lx.position();
        let t1 = self.lex(Mode::Operator);
        let t2 = self.lex(Mode::Operator);
        self.lx.reset(pos);
        Ok(matches!((t1, t2), (Ok(x), Ok(y)) if self.is_kw(x, a) && self.is_kw(y, b)))
    }

    fn instance_of(&mut self) -> PResult<Expr> {
        let e = self.treat()?;
        if self.at_two_kw("instance", "of")? {
            self.bump_in(Mode::Operator)?;
            self.bump_in(Mode::Operator)?;
            let ty = self.sequence_type()?;
            let span = self.span_from(e.span);
            return Ok(Expr::new(
                ExprKind::InstanceOf(Box::new(e), Box::new(ty)),
                span,
            ));
        }
        Ok(e)
    }

    fn treat(&mut self) -> PResult<Expr> {
        let e = self.castable()?;
        if self.at_two_kw("treat", "as")? {
            self.bump_in(Mode::Operator)?;
            self.bump_in(Mode::Operator)?;
            let ty = self.sequence_type()?;
            let span = self.span_from(e.span);
            return Ok(Expr::new(
                ExprKind::TreatAs(Box::new(e), Box::new(ty)),
                span,
            ));
        }
        Ok(e)
    }

    fn castable(&mut self) -> PResult<Expr> {
        let e = self.cast()?;
        if self.at_two_kw("castable", "as")? {
            self.bump_in(Mode::Operator)?;
            self.bump_in(Mode::Operator)?;
            let ty = self.single_type()?;
            let span = self.span_from(e.span);
            return Ok(Expr::new(ExprKind::CastableAs(Box::new(e), ty), span));
        }
        Ok(e)
    }

    fn cast(&mut self) -> PResult<Expr> {
        let e = self.transform_with()?;
        if self.at_two_kw("cast", "as")? {
            self.bump_in(Mode::Operator)?;
            self.bump_in(Mode::Operator)?;
            let ty = self.single_type()?;
            let span = self.span_from(e.span);
            return Ok(Expr::new(ExprKind::CastAs(Box::new(e), ty), span));
        }
        Ok(e)
    }

    fn single_type(&mut self) -> PResult<SingleType> {
        let name = self.eqname()?;
        let optional = self.eat(K::Question)?.is_some();
        Ok(SingleType { name, optional })
    }

    /// `TransformWithExpr ::= ArrowExpr ("transform" "with" "{" Expr? "}")?`
    /// (XQuery Update Facility 3.0).
    fn transform_with(&mut self) -> PResult<Expr> {
        let e = self.arrow()?;
        if self.update && self.at_two_kw("transform", "with")? {
            self.bump_in(Mode::Operator)?;
            self.bump_in(Mode::Operator)?;
            let modify = self.enclosed_opt()?;
            let span = self.span_from(e.span);
            return Ok(Expr::new(
                ExprKind::TransformWith {
                    base: Box::new(e),
                    modify,
                },
                span,
            ));
        }
        Ok(e)
    }

    fn arrow(&mut self) -> PResult<Expr> {
        self.nested(Self::arrow_inner)
    }

    fn arrow_inner(&mut self) -> PResult<Expr> {
        let mut e = self.unary()?;
        while let Some(arrow) = self.eat(K::Arrow)? {
            self.require(Version::V3_1, arrow.span, "the arrow operator")?;
            self.enter(arrow.span)?;
            let t = self.peek()?;
            let target = match t.kind {
                K::Name | K::UriQualifiedName => ArrowTarget::Name(self.eqname()?),
                K::Dollar => {
                    let s = t.span;
                    let name = self.var_name()?;
                    ArrowTarget::Expr(Box::new(Expr::new(
                        ExprKind::VarRef(name),
                        self.span_from(s),
                    )))
                }
                K::LParen => ArrowTarget::Expr(Box::new(self.paren_or_empty()?)),
                _ => return Err(self.unexpected(t, "a function name, variable or '('")),
            };
            let args = self.argument_list()?;
            let span = self.span_from(e.span);
            e = Expr::new(
                ExprKind::Arrow {
                    base: Box::new(e),
                    target,
                    args,
                },
                span,
            );
        }
        Ok(e)
    }

    fn unary(&mut self) -> PResult<Expr> {
        let t = self.peek()?;
        let negate = match t.kind {
            K::Minus => true,
            K::Plus => false,
            _ => return self.value_expr(),
        };
        self.bump()?;
        self.enter(t.span)?;
        let operand = self.unary();
        self.leave();
        let operand = operand?;
        let span = self.span_from(t.span);
        Ok(Expr::new(
            ExprKind::Unary {
                negate,
                expr: Box::new(operand),
            },
            span,
        ))
    }

    fn value_expr(&mut self) -> PResult<Expr> {
        let [a, b, c] = self.peek_n::<3>()?;
        if self.xquery && self.is_kw(a, "validate") {
            let is_validate = b.kind == K::LBrace
                || ((self.is_kw(b, "lax") || self.is_kw(b, "strict")) && c.kind == K::LBrace)
                || (self.is_kw(b, "type") && matches!(c.kind, K::Name | K::UriQualifiedName));
            if is_validate {
                return self.validate();
            }
        }
        if a.kind == K::PragmaOpen {
            return self.extension();
        }
        self.simple_map()
    }

    fn validate(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let mode = if self.eat_kw("lax")? {
            ValidationMode::Lax
        } else if self.eat_kw("strict")? {
            ValidationMode::Strict
        } else if self.eat_kw("type")? {
            ValidationMode::Type(self.eqname()?)
        } else {
            ValidationMode::Default
        };
        self.expect(K::LBrace, "'{'")?;
        let body = Box::new(self.expr()?);
        self.expect_rbrace()?;
        Ok(Expr::new(
            ExprKind::Validate { mode, body },
            self.span_from(start),
        ))
    }

    fn extension(&mut self) -> PResult<Expr> {
        let start = self.peek()?.span;
        let pragmas = self.pragmas()?;
        let body = self.enclosed_opt()?;
        Ok(Expr::new(
            ExprKind::Extension { pragmas, body },
            self.span_from(start),
        ))
    }

    /// One or more pragmas, `(# name contents #)`.
    fn pragmas(&mut self) -> PResult<Vec<Pragma>> {
        let mut pragmas = Vec::new();
        while self.peek()?.kind == K::PragmaOpen {
            self.bump()?;
            let name = self.eqname()?;
            // Before 3.1 a pragma name had to have a namespace.
            if name.prefix.is_none() && name.uri.is_none() && self.version < Version::V3_1 {
                return Err(SyntaxError::new(
                    "XPST0081",
                    format!("the pragma name '{}' has no namespace prefix", name.local),
                    name.span,
                ));
            }
            let contents = self.bump_in(Mode::PragmaContents)?;
            let text = self.text(contents);
            if !text.is_empty() && !text.starts_with([' ', '\t', '\r', '\n']) {
                return Err(syntax(
                    contents.span,
                    "pragma contents must be separated from the name by whitespace",
                ));
            }
            pragmas.push(Pragma {
                name,
                contents: text.trim_start_matches([' ', '\t', '\r', '\n']).to_string(),
            });
            self.expect_in(K::PragmaClose, Mode::Operand, "'#)'")?;
        }
        Ok(pragmas)
    }

    fn simple_map(&mut self) -> PResult<Expr> {
        self.chain(Self::path, |_, t| {
            (t.kind == K::Bang).then_some(BinaryOp::SimpleMap)
        })
    }

    // ---- paths ----

    /// Whether a token (read in operand mode) can start a relative path expression.
    fn starts_relative_path(&self, t: Token) -> bool {
        matches!(
            t.kind,
            K::Name
                | K::UriQualifiedName
                | K::UriWildcard
                | K::PrefixWildcard
                | K::LocalWildcard
                | K::Star
                | K::At
                | K::Dot
                | K::DotDot
                | K::Dollar
                | K::LParen
                | K::LBracket
                | K::Question
                | K::Percent
                | K::IntegerLiteral
                | K::DecimalLiteral
                | K::DoubleLiteral
                | K::StringLiteral
                | K::StartTagOpen
                | K::XmlComment
                | K::XmlPi
                | K::StringConstructorOpen
        )
    }

    fn path(&mut self) -> PResult<Expr> {
        let t = self.peek()?;
        match t.kind {
            K::Slash => {
                self.bump()?;
                let next = self.peek()?;
                if self.xquery && matches!(next.kind, K::Lt | K::LtEq | K::LtLt) {
                    // xgc:leading-lone-slash: '<' could start a direct constructor.
                    return Err(syntax(
                        next.span,
                        "a lone '/' followed by '<' must be parenthesized: (/) < ...",
                    ));
                }
                if self.starts_relative_path(next) {
                    let steps = self.relative_steps(Vec::new())?;
                    Ok(Expr::new(
                        ExprKind::Path {
                            root: PathRoot::Root,
                            steps,
                        },
                        self.span_from(t.span),
                    ))
                } else {
                    Ok(Expr::new(
                        ExprKind::Path {
                            root: PathRoot::Root,
                            steps: Vec::new(),
                        },
                        t.span,
                    ))
                }
            }
            K::SlashSlash => {
                self.bump()?;
                let steps = self.relative_steps(Vec::new())?;
                Ok(Expr::new(
                    ExprKind::Path {
                        root: PathRoot::RootDescendants,
                        steps,
                    },
                    self.span_from(t.span),
                ))
            }
            _ => {
                let mut steps = self.relative_steps(Vec::new())?;
                if steps.len() == 1 {
                    if let Some(Step {
                        kind: StepKind::Expr(_),
                        ..
                    }) = steps.first()
                    {
                        if let Some(Step {
                            kind: StepKind::Expr(e),
                            ..
                        }) = steps.pop()
                        {
                            return Ok(*e);
                        }
                    }
                }
                Ok(Expr::new(
                    ExprKind::Path {
                        root: PathRoot::Relative,
                        steps,
                    },
                    self.span_from(t.span),
                ))
            }
        }
    }

    fn relative_steps(&mut self, mut steps: Vec<Step>) -> PResult<Vec<Step>> {
        steps.push(self.step(false)?);
        loop {
            let t = self.peek_op()?;
            let descendants = match t.kind {
                K::Slash => false,
                K::SlashSlash => true,
                _ => return Ok(steps),
            };
            self.bump_in(Mode::Operator)?;
            steps.push(self.step(descendants)?);
        }
    }

    fn step(&mut self, descendants: bool) -> PResult<Step> {
        let [a, b, c] = self.peek_n::<3>()?;
        let start = a.span;
        let axis_step = |axis: Axis, test: NodeTest, p: &mut Self| -> PResult<Step> {
            let predicates = p.predicates()?;
            Ok(Step {
                descendants,
                kind: StepKind::Axis {
                    axis,
                    test,
                    predicates,
                },
                span: p.span_from(start),
            })
        };
        match a.kind {
            K::At => {
                self.bump()?;
                let test = self.node_test()?;
                return axis_step(Axis::Attribute, test, self);
            }
            K::DotDot => {
                self.bump()?;
                return axis_step(Axis::Parent, NodeTest::Kind(KindTest::AnyKind), self);
            }
            K::Star | K::PrefixWildcard | K::LocalWildcard | K::UriWildcard => {
                let test = self.node_test()?;
                return axis_step(Axis::Child, test, self);
            }
            K::Name => {
                let text = self.text(a);
                if b.kind == K::ColonColon {
                    let Some(axis) = Axis::from_name(text) else {
                        return Err(syntax(a.span, format!("'{text}' is not an axis")));
                    };
                    if axis == Axis::Namespace && self.xquery {
                        return Err(syntax(a.span, "XQuery does not support the namespace axis"));
                    }
                    self.bump()?;
                    self.bump_in(Mode::Operator)?;
                    let test = self.node_test()?;
                    return axis_step(axis, test, self);
                }
                if b.kind == K::LParen && self.is_kind_test_name(text) {
                    let kind = self.kind_test()?;
                    let axis = match kind {
                        KindTest::Attribute { .. } | KindTest::SchemaAttribute(_) => {
                            Axis::Attribute
                        }
                        // The default axis for a namespace node test is the
                        // namespace axis, which XQuery does not support.
                        KindTest::NamespaceNode if self.xquery => {
                            return Err(SyntaxError::new(
                                "XQST0134",
                                "XQuery does not support the namespace axis",
                                a.span,
                            ));
                        }
                        KindTest::NamespaceNode => Axis::Namespace,
                        _ => Axis::Child,
                    };
                    return axis_step(axis, NodeTest::Kind(kind), self);
                }
                if !self.name_starts_primary(a, b, c) {
                    let test = self.node_test()?;
                    return axis_step(Axis::Child, test, self);
                }
            }
            K::UriQualifiedName if !matches!(b.kind, K::LParen | K::Hash) => {
                let test = self.node_test()?;
                return axis_step(Axis::Child, test, self);
            }
            _ => {}
        }
        let e = self.postfix()?;
        Ok(Step {
            descendants,
            kind: StepKind::Expr(Box::new(e)),
            span: self.span_from(start),
        })
    }

    /// Whether a name token starts a primary expression (function call, named
    /// function reference, constructor, ...) rather than a name test.
    fn name_starts_primary(&self, a: Token, b: Token, c: Token) -> bool {
        let text = self.text(a);
        if self.update && text == "invoke" && self.is_kw(b, "updating") {
            return true;
        }
        match b.kind {
            K::LParen | K::Hash => return true,
            K::LBrace => {
                return match text {
                    "map" | "array" => true,
                    "document"
                    | "text"
                    | "comment"
                    | "ordered"
                    | "unordered"
                    | "element"
                    | "attribute"
                    | "namespace"
                    | "processing-instruction" => self.xquery,
                    _ => false,
                };
            }
            K::Name | K::UriQualifiedName if self.xquery && c.kind == K::LBrace => {
                return match text {
                    "element" | "attribute" => true,
                    "namespace" | "processing-instruction" => b.kind == K::Name,
                    _ => false,
                };
            }
            _ => {}
        }
        false
    }

    fn predicates(&mut self) -> PResult<Vec<Expr>> {
        let mut out = Vec::new();
        while self.eat(K::LBracket)?.is_some() {
            out.push(self.expr()?);
            self.expect(K::RBracket, "']'")?;
        }
        Ok(out)
    }

    fn node_test(&mut self) -> PResult<NodeTest> {
        let [a, b] = self.peek_n::<2>()?;
        if a.kind == K::Name && b.kind == K::LParen && self.is_kind_test_name(self.text(a)) {
            return Ok(NodeTest::Kind(self.kind_test()?));
        }
        Ok(NodeTest::Name(self.name_test()?))
    }

    fn name_test(&mut self) -> PResult<NameTest> {
        let t = self.bump()?;
        let text = self.text(t);
        Ok(match t.kind {
            K::Star => NameTest::Any,
            K::PrefixWildcard => NameTest::Prefix(text.trim_end_matches(":*").to_string()),
            K::LocalWildcard => NameTest::Local(text.trim_start_matches("*:").to_string()),
            K::UriWildcard => {
                let raw = text.get(2..text.len().saturating_sub(2)).unwrap_or("");
                NameTest::Uri(self.braced_uri(raw, t.span)?)
            }
            K::Name | K::UriQualifiedName => NameTest::Name(self.name_from(t)?),
            _ => return Err(self.unexpected(t, "a name test")),
        })
    }

    // ---- postfix and primary expressions ----

    fn postfix(&mut self) -> PResult<Expr> {
        self.nested(Self::postfix_inner)
    }

    fn postfix_inner(&mut self) -> PResult<Expr> {
        let mut e = self.primary()?;
        loop {
            let t = self.peek_op()?;
            if matches!(t.kind, K::LBracket | K::LParen | K::Question) {
                self.enter(t.span)?;
            }
            match t.kind {
                K::LBracket => {
                    self.bump_in(Mode::Operator)?;
                    let predicate = Box::new(self.expr()?);
                    self.expect(K::RBracket, "']'")?;
                    let span = self.span_from(e.span);
                    e = Expr::new(
                        ExprKind::Filter {
                            base: Box::new(e),
                            predicate,
                        },
                        span,
                    );
                }
                K::LParen => {
                    self.require(Version::V3_0, t.span, "a dynamic function call")?;
                    let args = self.argument_list()?;
                    let span = self.span_from(e.span);
                    e = Expr::new(
                        ExprKind::DynamicCall {
                            base: Box::new(e),
                            args,
                        },
                        span,
                    );
                }
                K::Question => {
                    self.require(Version::V3_1, t.span, "a lookup")?;
                    self.bump_in(Mode::Operator)?;
                    let key = self.key_specifier()?;
                    let span = self.span_from(e.span);
                    e = Expr::new(
                        ExprKind::Lookup {
                            base: Box::new(e),
                            key,
                        },
                        span,
                    );
                }
                _ => return Ok(e),
            }
        }
    }

    fn key_specifier(&mut self) -> PResult<KeySpecifier> {
        let t = self.peek()?;
        Ok(match t.kind {
            K::Name if !self.text(t).contains(':') => {
                self.bump()?;
                KeySpecifier::Name(self.text(t).to_string())
            }
            K::IntegerLiteral => {
                self.bump()?;
                KeySpecifier::Integer(self.text(t).to_string())
            }
            K::Star => {
                self.bump()?;
                KeySpecifier::Wildcard
            }
            K::LParen => KeySpecifier::Expr(Box::new(self.paren_or_empty()?)),
            _ => return Err(self.unexpected(t, "a key specifier")),
        })
    }

    fn argument_list(&mut self) -> PResult<Vec<Argument>> {
        self.expect(K::LParen, "'('")?;
        let mut args = Vec::new();
        if self.eat(K::RParen)?.is_some() {
            return Ok(args);
        }
        loop {
            let [a, b] = self.peek_n::<2>()?;
            if a.kind == K::Question && matches!(b.kind, K::Comma | K::RParen) {
                self.bump()?;
                args.push(Argument::Placeholder(a.span));
            } else {
                args.push(Argument::Expr(self.expr_single()?));
            }
            if self.eat(K::Comma)?.is_none() {
                break;
            }
        }
        self.expect(K::RParen, "')'")?;
        Ok(args)
    }

    /// `( Expr? )`
    fn paren_or_empty(&mut self) -> PResult<Expr> {
        let open = self.expect_in(K::LParen, Mode::Operand, "'('")?;
        if let Some(close) = self.eat(K::RParen)? {
            return Ok(Expr::new(
                ExprKind::Sequence(Vec::new()),
                open.span.to(close.span),
            ));
        }
        self.enter(open.span)?;
        let e = self.expr();
        self.leave();
        let e = e?;
        self.expect(K::RParen, "')'")?;
        Ok(e)
    }

    fn primary(&mut self) -> PResult<Expr> {
        let [a, b, c] = self.peek_n::<3>()?;
        let start = a.span;
        let lit = |k| Ok(Expr::new(ExprKind::Literal(k), start));
        match a.kind {
            K::IntegerLiteral => {
                self.bump()?;
                lit(Literal::Integer(self.text(a).to_string()))
            }
            K::DecimalLiteral => {
                self.bump()?;
                lit(Literal::Decimal(self.text(a).to_string()))
            }
            K::DoubleLiteral => {
                self.bump()?;
                lit(Literal::Double(self.text(a).to_string()))
            }
            K::StringLiteral => {
                self.bump()?;
                lit(Literal::String(self.string_value(a)?))
            }
            K::Dollar => {
                let name = self.var_name()?;
                Ok(Expr::new(ExprKind::VarRef(name), self.span_from(start)))
            }
            K::LParen => self.paren_or_empty(),
            K::Dot => {
                self.bump()?;
                Ok(Expr::new(ExprKind::ContextItem, start))
            }
            K::Question => {
                self.require(Version::V3_1, a.span, "a lookup")?;
                self.bump()?;
                let key = self.key_specifier()?;
                Ok(Expr::new(ExprKind::UnaryLookup(key), self.span_from(start)))
            }
            K::LBracket => {
                self.require(Version::V3_1, a.span, "an array constructor")?;
                self.bump()?;
                let mut members = Vec::new();
                if self.eat(K::RBracket)?.is_none() {
                    loop {
                        members.push(self.expr_single()?);
                        if self.eat(K::Comma)?.is_none() {
                            break;
                        }
                    }
                    self.expect(K::RBracket, "']'")?;
                }
                Ok(Expr::new(
                    ExprKind::SquareArray(members),
                    self.span_from(start),
                ))
            }
            K::Percent if self.xquery => {
                self.require(Version::V3_0, a.span, "an inline function")?;
                self.inline_function()
            }
            K::StringConstructorOpen => {
                self.require(Version::V3_1, a.span, "a string constructor")?;
                self.string_constructor()
            }
            K::StartTagOpen => {
                self.bump()?;
                self.enter(start)?;
                let e = self.dir_element(start);
                self.leave();
                e
            }
            K::XmlComment => {
                self.bump()?;
                Ok(self.dir_comment(a))
            }
            K::XmlPi => {
                self.bump()?;
                Ok(self.dir_pi(a))
            }
            K::Name | K::UriQualifiedName => self.name_primary(a, b, c),
            _ => Err(self.unexpected(a, "an expression")),
        }
    }

    fn name_primary(&mut self, a: Token, b: Token, c: Token) -> PResult<Expr> {
        let start = a.span;
        let text = self.text(a);
        if self.update && a.kind == K::Name && text == "invoke" && self.is_kw(b, "updating") {
            return self.invoke_updating();
        }
        if a.kind == K::Name {
            let v30 = self.version >= Version::V3_0;
            let v31 = self.version >= Version::V3_1;
            match (text, b.kind) {
                ("function", K::LParen) if v30 => return self.inline_function(),
                ("map", K::LBrace) if v31 => return self.map_constructor(),
                ("array", K::LBrace) if v31 => {
                    self.bump()?;
                    let body = self.enclosed()?;
                    return Ok(Expr::new(ExprKind::CurlyArray(body), self.span_from(start)));
                }
                _ => {}
            }
            if self.xquery {
                let simple = |kind: fn(Option<Box<Expr>>) -> ExprKind| kind;
                let ctor = match (text, b.kind) {
                    ("document", K::LBrace) => Some(simple(ExprKind::CompDocument)),
                    ("text", K::LBrace) => Some(simple(ExprKind::CompText)),
                    ("comment", K::LBrace) => Some(simple(ExprKind::CompComment)),
                    ("ordered", K::LBrace) => Some(simple(ExprKind::Ordered)),
                    ("unordered", K::LBrace) => Some(simple(ExprKind::Unordered)),
                    _ => None,
                };
                if let Some(make) = ctor {
                    self.bump()?;
                    let body = self.enclosed()?;
                    return Ok(Expr::new(make(body), self.span_from(start)));
                }
                if (matches!(text, "element" | "attribute" | "processing-instruction")
                    || (text == "namespace" && v30))
                    && (b.kind == K::LBrace
                        || (matches!(b.kind, K::Name | K::UriQualifiedName) && c.kind == K::LBrace))
                {
                    return self.computed_named(text);
                }
            }
        }
        match b.kind {
            K::LParen => {
                let name = self.eqname()?;
                self.check_function_name(&name)?;
                let args = self.argument_list()?;
                Ok(Expr::new(
                    ExprKind::FunctionCall { name, args },
                    self.span_from(start),
                ))
            }
            K::Hash => {
                self.require(Version::V3_0, b.span, "a named function reference")?;
                let name = self.eqname()?;
                self.check_function_name(&name)?;
                self.bump_in(Mode::Operator)?;
                let arity = self.expect_in(K::IntegerLiteral, Mode::Operand, "an arity")?;
                Ok(Expr::new(
                    ExprKind::NamedFunctionRef {
                        name,
                        arity: self.text(arity).to_string(),
                    },
                    self.span_from(start),
                ))
            }
            _ => Err(self.unexpected(a, "an expression")),
        }
    }

    fn computed_named(&mut self, kw: &str) -> PResult<Expr> {
        let start = self.bump()?.span;
        let name = if self.peek_op()?.kind == K::LBrace {
            self.bump_in(Mode::Operator)?;
            let e = self.expr()?;
            self.expect_rbrace()?;
            CompName::Expr(Box::new(e))
        } else if matches!(kw, "namespace" | "processing-instruction") {
            let (local, span) = self.ncname()?;
            CompName::Name(Name {
                prefix: None,
                uri: None,
                local,
                span,
            })
        } else {
            CompName::Name(self.eqname()?)
        };
        let body = if kw == "namespace" {
            self.enclosed()?
        } else {
            self.enclosed_opt()?
        };
        let kind = match kw {
            "element" => ExprKind::CompElement(name, body),
            "attribute" => ExprKind::CompAttribute(name, body),
            "namespace" => ExprKind::CompNamespace(name, body),
            _ => ExprKind::CompPi(name, body),
        };
        Ok(Expr::new(kind, self.span_from(start)))
    }

    fn map_constructor(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        self.expect(K::LBrace, "'{'")?;
        let mut entries = Vec::new();
        if self.peek()?.kind != K::RBrace {
            loop {
                let k = self.expr_single()?;
                self.expect(K::Colon, "':'")?;
                let v = self.expr_single()?;
                entries.push((k, v));
                if self.eat(K::Comma)?.is_none() {
                    break;
                }
            }
        }
        self.expect_rbrace()?;
        Ok(Expr::new(ExprKind::Map(entries), self.span_from(start)))
    }

    fn inline_function(&mut self) -> PResult<Expr> {
        let start = self.peek()?.span;
        let annotations = self.annotations()?;
        let kw = self.bump()?;
        if !self.is_kw(kw, "function") {
            return Err(self.unexpected(kw, "'function'"));
        }
        let params = self.param_list()?;
        let ret = self.type_declaration()?.map(Box::new);
        let body = self.enclosed()?;
        Ok(Expr::new(
            ExprKind::InlineFunction {
                annotations,
                params,
                ret,
                body,
            },
            self.span_from(start),
        ))
    }

    fn string_constructor(&mut self) -> PResult<Expr> {
        let start = self.bump()?.span;
        let mut parts: Vec<StringPart> = Vec::new();
        loop {
            let t = self.bump_in(Mode::StringConstructor)?;
            match t.kind {
                K::Chars => {
                    let text = eol(self.text(t), self.xml11);
                    let text = &*text;
                    if let Some(StringPart::Text(prev)) = parts.last_mut() {
                        prev.push_str(text);
                    } else {
                        parts.push(StringPart::Text(text.to_string()));
                    }
                }
                K::InterpolationOpen => {
                    let inner = if self.peek()?.kind == K::InterpolationClose {
                        None
                    } else {
                        Some(Box::new(self.expr()?))
                    };
                    self.expect_in(K::InterpolationClose, Mode::Operator, "'}`'")?;
                    parts.push(StringPart::Interpolation(inner));
                }
                K::StringConstructorClose => break,
                _ => return Err(self.unexpected(t, "string constructor content")),
            }
        }
        Ok(Expr::new(
            ExprKind::StringConstructor(parts),
            self.span_from(start),
        ))
    }

    // ---- direct constructors ----

    fn dir_comment(&self, t: Token) -> Expr {
        let text = self.text(t);
        let inner = text.get(4..text.len().saturating_sub(3)).unwrap_or("");
        Expr::new(
            ExprKind::DirComment(eol(inner, self.xml11).into_owned()),
            t.span,
        )
    }

    fn dir_pi(&self, t: Token) -> Expr {
        let text = self.text(t);
        let inner = text.get(2..text.len().saturating_sub(2)).unwrap_or("");
        let split = inner.find([' ', '\t', '\r', '\n']).unwrap_or(inner.len());
        let (target, rest) = inner.split_at(split);
        Expr::new(
            ExprKind::DirPi {
                target: target.to_string(),
                content: eol(rest.trim_start_matches([' ', '\t', '\r', '\n']), self.xml11)
                    .into_owned(),
            },
            t.span,
        )
    }

    /// A direct element constructor, after its `<`.
    fn dir_element(&mut self, start: Span) -> PResult<Expr> {
        let name_tok = self.expect_in(K::Name, Mode::Tag, "an element name")?;
        let name = self.name_from(name_tok)?;
        let mut attributes = Vec::new();
        let mut had_space = false;
        loop {
            let t = self.bump_in(Mode::Tag)?;
            match t.kind {
                K::TagWhitespace => had_space = true,
                K::Name => {
                    if !had_space {
                        return Err(syntax(t.span, "attributes must be separated by whitespace"));
                    }
                    let attr_name = self.name_from(t)?;
                    let mut eq = self.bump_in(Mode::Tag)?;
                    if eq.kind == K::TagWhitespace {
                        eq = self.bump_in(Mode::Tag)?;
                    }
                    if eq.kind != K::Eq {
                        return Err(self.unexpected(eq, "'='"));
                    }
                    let mut q = self.bump_in(Mode::Tag)?;
                    if q.kind == K::TagWhitespace {
                        q = self.bump_in(Mode::Tag)?;
                    }
                    if q.kind != K::AttrQuote {
                        return Err(self.unexpected(q, "an attribute value"));
                    }
                    let quote = self.text(q).chars().next().unwrap_or('"');
                    let value = self.attr_value(quote)?;
                    attributes.push(DirAttribute {
                        name: attr_name,
                        value,
                    });
                    had_space = false;
                }
                K::EmptyTagClose => {
                    return Ok(Expr::new(
                        ExprKind::DirElement {
                            name,
                            attributes,
                            content: Vec::new(),
                        },
                        self.span_from(start),
                    ));
                }
                K::TagClose => break,
                _ => return Err(self.unexpected(t, "an attribute, '>' or '/>'")),
            }
        }
        let content = self.dir_content(&name_tok)?;
        Ok(Expr::new(
            ExprKind::DirElement {
                name,
                attributes,
                content,
            },
            self.span_from(start),
        ))
    }

    fn attr_value(&mut self, quote: char) -> PResult<Vec<DirAttrPart>> {
        let mut parts: Vec<DirAttrPart> = Vec::new();
        let push_text = |parts: &mut Vec<DirAttrPart>, s: &str| {
            if let Some(DirAttrPart::Text(prev)) = parts.last_mut() {
                prev.push_str(s);
            } else {
                parts.push(DirAttrPart::Text(s.to_string()));
            }
        };
        loop {
            let t = self.bump_in(Mode::AttrValue(quote))?;
            match t.kind {
                K::AttrQuote => return Ok(parts),
                K::Chars => push_text(&mut parts, &eol(self.text(t), self.xml11)),
                K::EscapedQuote => push_text(&mut parts, &quote.to_string()),
                K::EscapedLBrace => push_text(&mut parts, "{"),
                K::EscapedRBrace => push_text(&mut parts, "}"),
                K::EntityRef | K::CharRef => {
                    parts.push(DirAttrPart::Ref(resolve_refs(
                        self.text(t),
                        t.span,
                        self.xml11,
                    )?));
                }
                K::LBrace => parts.push(DirAttrPart::Enclosed(self.enclosed_rest()?)),
                _ => return Err(self.unexpected(t, "attribute value content")),
            }
        }
    }

    fn dir_content(&mut self, start_name: &Token) -> PResult<Vec<DirContent>> {
        let mut content: Vec<DirContent> = Vec::new();
        let push_text = |content: &mut Vec<DirContent>, s: &str| {
            if let Some(DirContent::Text(prev)) = content.last_mut() {
                prev.push_str(s);
            } else {
                content.push(DirContent::Text(s.to_string()));
            }
        };
        loop {
            let t = self.bump_in(Mode::ElementContent)?;
            match t.kind {
                K::Chars => push_text(&mut content, &eol(self.text(t), self.xml11)),
                K::EscapedLBrace => push_text(&mut content, "{"),
                K::EscapedRBrace => push_text(&mut content, "}"),
                K::EntityRef | K::CharRef => {
                    content.push(DirContent::Ref(resolve_refs(
                        self.text(t),
                        t.span,
                        self.xml11,
                    )?));
                }
                K::CData => {
                    let text = self.text(t);
                    let inner = text.get(9..text.len().saturating_sub(3)).unwrap_or("");
                    content.push(DirContent::CData(eol(inner, self.xml11).into_owned()));
                }
                K::LBrace => content.push(DirContent::Enclosed(self.enclosed_rest()?)),
                K::StartTagOpen => {
                    self.enter(t.span)?;
                    let e = self.dir_element(t.span);
                    self.leave();
                    content.push(DirContent::Constructor(Box::new(e?)));
                }
                K::XmlComment => {
                    content.push(DirContent::Constructor(Box::new(self.dir_comment(t))))
                }
                K::XmlPi => content.push(DirContent::Constructor(Box::new(self.dir_pi(t)))),
                K::EndTagOpen => {
                    let end = self.expect_in(K::Name, Mode::Tag, "an element name")?;
                    if self.text(end) != self.text(*start_name) {
                        return Err(SyntaxError::new(
                            "XQST0118",
                            format!(
                                "end tag '{}' does not match start tag '{}'",
                                self.text(end),
                                self.text(*start_name)
                            ),
                            end.span,
                        ));
                    }
                    let mut close = self.bump_in(Mode::Tag)?;
                    if close.kind == K::TagWhitespace {
                        close = self.bump_in(Mode::Tag)?;
                    }
                    if close.kind != K::TagClose {
                        return Err(self.unexpected(close, "'>'"));
                    }
                    return Ok(content);
                }
                _ => return Err(self.unexpected(t, "element content")),
            }
        }
    }

    // ---- types ----

    fn sequence_type(&mut self) -> PResult<SequenceType> {
        let [a, b, c] = self.peek_n::<3>()?;
        if self.is_kw(a, "empty-sequence") && b.kind == K::LParen && c.kind == K::RParen {
            self.bump()?;
            self.bump_in(Mode::Operator)?;
            self.bump_in(Mode::Operator)?;
            return Ok(SequenceType::Empty);
        }
        let item = self.item_type()?;
        let t = self.peek_op()?;
        let occ = match t.kind {
            K::Question => Occurrence::Optional,
            K::Star => Occurrence::ZeroOrMore,
            K::Plus => Occurrence::OneOrMore,
            _ => return Ok(SequenceType::Item(item, Occurrence::One)),
        };
        self.bump_in(Mode::Operator)?;
        Ok(SequenceType::Item(item, occ))
    }

    fn item_type(&mut self) -> PResult<ItemType> {
        let [a, b, c] = self.peek_n::<3>()?;
        self.enter(a.span)?;
        let r = self.item_type_inner(a, b, c);
        self.leave();
        r
    }

    fn item_type_inner(&mut self, a: Token, b: Token, c: Token) -> PResult<ItemType> {
        if a.kind == K::LParen {
            self.require(Version::V3_0, a.span, "a parenthesized item type")?;
            self.bump()?;
            let t = self.item_type()?;
            self.expect(K::RParen, "')'")?;
            return Ok(t);
        }
        if a.kind == K::Percent {
            self.require(Version::V3_0, a.span, "a function test")?;
            let annotations = self.annotations()?;
            return self.function_test(annotations);
        }
        if a.kind == K::Name && b.kind == K::LParen {
            let text = self.text(a);
            if self.is_kind_test_name(text) {
                return Ok(ItemType::Kind(self.kind_test()?));
            }
            match text {
                "function" => self.require(Version::V3_0, a.span, "a function test")?,
                "map" | "array" => self.require(Version::V3_1, a.span, "a map or array test")?,
                _ => {}
            }
            match text {
                "item" => {
                    self.bump()?;
                    self.bump_in(Mode::Operator)?;
                    self.expect(K::RParen, "')'")?;
                    return Ok(ItemType::AnyItem);
                }
                "function" => return self.function_test(Vec::new()),
                "map" => {
                    self.bump()?;
                    self.bump_in(Mode::Operator)?;
                    if c.kind == K::Star {
                        self.bump()?;
                        self.expect(K::RParen, "')'")?;
                        return Ok(ItemType::AnyMap);
                    }
                    let key = self.eqname()?;
                    self.expect(K::Comma, "','")?;
                    let value = self.sequence_type()?;
                    self.expect(K::RParen, "')'")?;
                    return Ok(ItemType::Map(key, Box::new(value)));
                }
                "array" => {
                    self.bump()?;
                    self.bump_in(Mode::Operator)?;
                    if c.kind == K::Star {
                        self.bump()?;
                        self.expect(K::RParen, "')'")?;
                        return Ok(ItemType::AnyArray);
                    }
                    let member = self.sequence_type()?;
                    self.expect(K::RParen, "')'")?;
                    return Ok(ItemType::Array(Box::new(member)));
                }
                "empty-sequence" => {
                    return Err(syntax(a.span, "empty-sequence() is not an item type"));
                }
                _ => {}
            }
        }
        Ok(ItemType::Atomic(self.eqname()?))
    }

    fn function_test(&mut self, annotations: Vec<Annotation>) -> PResult<ItemType> {
        let kw = self.bump()?;
        if !self.is_kw(kw, "function") {
            return Err(self.unexpected(kw, "'function'"));
        }
        self.expect(K::LParen, "'('")?;
        if self.peek()?.kind == K::Star {
            self.bump()?;
            self.expect(K::RParen, "')'")?;
            return Ok(ItemType::AnyFunction(annotations));
        }
        let mut params = Vec::new();
        if self.eat(K::RParen)?.is_none() {
            loop {
                params.push(self.sequence_type()?);
                if self.eat(K::Comma)?.is_none() {
                    break;
                }
            }
            self.expect(K::RParen, "')'")?;
        }
        self.expect_kw("as")?;
        let ret = Box::new(self.sequence_type()?);
        Ok(ItemType::Function {
            annotations,
            params,
            ret,
        })
    }

    fn kind_test(&mut self) -> PResult<KindTest> {
        let kw = self.bump()?;
        let name = self.text(kw);
        self.expect(K::LParen, "'('")?;
        let close = |p: &mut Self, k: KindTest| -> PResult<KindTest> {
            p.expect(K::RParen, "')'")?;
            Ok(k)
        };
        let empty = self.peek()?.kind == K::RParen;
        match name {
            "node" => close(self, KindTest::AnyKind),
            "text" => close(self, KindTest::Text),
            "comment" => close(self, KindTest::Comment),
            "namespace-node" => close(self, KindTest::NamespaceNode),
            "document-node" => {
                if empty {
                    return close(self, KindTest::Document(None));
                }
                let [a, b] = self.peek_n::<2>()?;
                let ok = (self.is_kw(a, "element") || self.is_kw(a, "schema-element"))
                    && b.kind == K::LParen;
                if !ok {
                    return Err(self.unexpected(a, "element() or schema-element()"));
                }
                let inner = self.kind_test()?;
                close(self, KindTest::Document(Some(Box::new(inner))))
            }
            "element" | "attribute" => {
                if empty {
                    let k = if name == "element" {
                        KindTest::Element {
                            name: None,
                            ty: None,
                        }
                    } else {
                        KindTest::Attribute {
                            name: None,
                            ty: None,
                        }
                    };
                    return close(self, k);
                }
                let test = match self.name_test()? {
                    t @ (NameTest::Any | NameTest::Name(_)) => t,
                    _ => return Err(syntax(kw.span, "expected a name or '*'")),
                };
                let mut ty = None;
                if self.eat(K::Comma)?.is_some() {
                    let tn = self.eqname()?;
                    let nillable = name == "element" && self.eat(K::Question)?.is_some();
                    ty = Some((tn, nillable));
                }
                let k = if name == "element" {
                    KindTest::Element {
                        name: Some(test),
                        ty,
                    }
                } else {
                    KindTest::Attribute {
                        name: Some(test),
                        ty: ty.map(|(n, _)| n),
                    }
                };
                close(self, k)
            }
            "schema-element" => {
                let n = self.eqname()?;
                close(self, KindTest::SchemaElement(n))
            }
            "schema-attribute" => {
                let n = self.eqname()?;
                close(self, KindTest::SchemaAttribute(n))
            }
            _ => {
                // processing-instruction
                if empty {
                    return close(self, KindTest::Pi(None));
                }
                let t = self.bump()?;
                let target = match t.kind {
                    K::Name if !self.text(t).contains(':') => self.text(t).to_string(),
                    K::StringLiteral => {
                        // The literal's spaces are normalized, and what is
                        // left must be an NCName (XPTY0004).
                        let value = self.string_value(t)?;
                        let target = value.split_whitespace().collect::<Vec<_>>().join(" ");
                        let mut chars = target.chars();
                        let ncname =
                            chars.next().is_some_and(is_name_start) && chars.all(is_name_char);
                        if !ncname {
                            return Err(SyntaxError::new(
                                "XPTY0004",
                                format!("'{target}' is not a valid processing-instruction target"),
                                t.span,
                            ));
                        }
                        target
                    }
                    _ => return Err(self.unexpected(t, "an NCName or string literal")),
                };
                close(self, KindTest::Pi(Some(target)))
            }
        }
    }
}

/// Resolves predefined entity and character references in `text`.
fn resolve_refs(text: &str, span: Span, xml11: bool) -> PResult<String> {
    if !text.contains('&') {
        return Ok(text.to_string());
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            return Err(syntax(
                span,
                "'&' must start an entity or character reference",
            ));
        };
        let name = &after[..semi];
        let value = match name {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let digits_ok = |d: &str, hex: bool| {
                    !d.is_empty()
                        && d.chars().all(|c| {
                            if hex {
                                c.is_ascii_hexdigit()
                            } else {
                                c.is_ascii_digit()
                            }
                        })
                };
                let code = if let Some(hex) = name.strip_prefix("#x") {
                    if !digits_ok(hex, true) {
                        return Err(syntax(
                            span,
                            format!("malformed character reference '&{name};'"),
                        ));
                    }
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(dec) = name.strip_prefix('#') {
                    if !digits_ok(dec, false) {
                        return Err(syntax(
                            span,
                            format!("malformed character reference '&{name};'"),
                        ));
                    }
                    dec.parse::<u32>().ok()
                } else {
                    return Err(syntax(span, format!("unknown entity reference '&{name};'")));
                };
                match code
                    .and_then(char::from_u32)
                    .filter(|c| crate::chars::is_referable_char(*c, xml11))
                {
                    Some(c) => c,
                    None => {
                        return Err(SyntaxError::new(
                            "XQST0090",
                            format!("'&{name};' does not denote a valid XML character"),
                            span,
                        ));
                    }
                }
            }
        };
        out.push(value);
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}
