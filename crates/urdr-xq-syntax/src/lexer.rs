//! The context-sensitive XPath/XQuery lexer.
//!
//! The same characters lex differently by context: `<` is less-than after an
//! operand but opens a direct element constructor where an operand may start,
//! `{` opens an enclosed expression in element content, and `(:` inside a string
//! is not a comment. Only the parser knows the context, so it drives the lexer:
//! each call to [`Lexer::next_token`] names the [`Mode`] to lex in.
//!
//! [`tokenize`] is a stand-alone driver that guesses the mode from the previous
//! tokens. It is meant for tests, fuzzing and syntax highlighting; the parser
//! never uses it.

use crate::chars::{is_name_char, is_name_start, is_xml_char, is_xml_space};
use crate::error::SyntaxError;
use crate::span::Span;
use crate::token::{Token, TokenKind};

/// The lexical context to read the next token in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Inside an expression, where an operand may start. `<` followed by a name
    /// opens a direct element constructor; `<!--` and `<?` are direct comment and
    /// processing-instruction constructors.
    Operand,
    /// Inside an expression, after an operand. `<` is an operator.
    Operator,
    /// Inside a start or end tag of a direct element constructor.
    Tag,
    /// Inside the content of a direct element constructor.
    ElementContent,
    /// Inside an attribute value delimited by the given quote (`"` or `'`).
    AttrValue(char),
    /// Inside the literal text of a string constructor.
    StringConstructor,
    /// After a pragma's name: everything up to `#)`.
    PragmaContents,
}

/// The language a query is written in. XPath has no direct or computed
/// constructors, pragmas or string constructors, so it lexes `<`, `(#` and
/// ``` `` ``` differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    /// XPath.
    XPath,
    /// XQuery.
    XQuery,
}

/// Lexes XPath and XQuery source text on demand.
///
/// Comments in expression modes are skipped and recorded as trivia (see
/// [`Lexer::trivia`]), so tools such as a formatter can put them back.
#[derive(Debug, Clone)]
pub struct Lexer<'s> {
    src: &'s str,
    language: Language,
    pos: usize,
    trivia: Vec<Span>,
    xml11: bool,
}

type LexResult = Result<Token, SyntaxError>;

const PREDEFINED_ENTITIES: [&str; 5] = ["lt", "gt", "amp", "quot", "apos"];

impl<'s> Lexer<'s> {
    /// Creates a lexer at the start of `src`.
    pub fn new(src: &'s str, language: Language) -> Self {
        Self {
            src,
            language,
            pos: 0,
            trivia: Vec::new(),
            xml11: false,
        }
    }

    /// Follows XML 1.1 rules for character references: they may denote
    /// the C0 controls other than NUL.
    #[must_use]
    pub fn with_xml11(mut self, xml11: bool) -> Self {
        self.xml11 = xml11;
        self
    }

    /// The source text.
    pub fn source(&self) -> &'s str {
        self.src
    }

    /// The current byte offset.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Moves the lexer back (or forward) to a byte offset previously returned by
    /// [`Lexer::position`], for lookahead. Offsets that are not character
    /// boundaries are clamped to the end of the source.
    pub fn reset(&mut self, pos: usize) {
        self.pos = if self.src.is_char_boundary(pos) {
            pos
        } else {
            self.src.len()
        };
    }

    /// Spans of the comments skipped so far, in source order.
    pub fn trivia(&self) -> &[Span] {
        &self.trivia
    }

    /// Consumes the lexer and returns the comment spans.
    pub fn into_trivia(self) -> Vec<Span> {
        self.trivia
    }

    /// Reads the next token in the given mode.
    pub fn next_token(&mut self, mode: Mode) -> LexResult {
        match mode {
            Mode::Operand => self.expr(self.language == Language::XQuery),
            Mode::Operator => self.expr(false),
            Mode::Tag => self.tag(),
            Mode::ElementContent => self.element_content(),
            Mode::AttrValue(q) => self.attr_value(q),
            Mode::StringConstructor => self.string_constructor(),
            Mode::PragmaContents => self.pragma_contents(),
        }
    }

    // ---- helpers ----

    fn rest(&self) -> &'s str {
        self.src.get(self.pos..).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek_nth(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }

    fn starts_with(&self, s: &str) -> bool {
        self.rest().starts_with(s)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn token(&self, kind: TokenKind, start: usize) -> LexResult {
        Ok(Token {
            kind,
            span: Span::new(start, self.pos),
        })
    }

    fn fixed(&mut self, kind: TokenKind, len: usize) -> LexResult {
        let start = self.pos;
        self.pos += len;
        self.token(kind, start)
    }

    fn error(&self, start: usize, message: impl Into<String>) -> SyntaxError {
        let end = (self.pos.max(start)).min(self.src.len());
        SyntaxError::new("XPST0003", message, Span::new(start, end))
    }

    fn check_char(&self, c: char, at: usize) -> Result<(), SyntaxError> {
        if is_xml_char(c) {
            Ok(())
        } else {
            Err(SyntaxError::new(
                "XPST0003",
                format!("character U+{:04X} is not allowed in a query", c as u32),
                Span::new(at, at + c.len_utf8()),
            ))
        }
    }

    /// Skips whitespace and (nested) comments, recording comments as trivia.
    fn skip_trivia(&mut self) -> Result<(), SyntaxError> {
        loop {
            while self.peek().is_some_and(is_xml_space) {
                self.pos += 1;
            }
            if !self.starts_with("(:") {
                return Ok(());
            }
            let start = self.pos;
            self.pos += 2;
            let mut depth = 1u32;
            while depth > 0 {
                if self.starts_with("(:") {
                    depth += 1;
                    self.pos += 2;
                } else if self.starts_with(":)") {
                    depth -= 1;
                    self.pos += 2;
                } else {
                    let at = self.pos;
                    match self.bump() {
                        Some(c) => self.check_char(c, at)?,
                        None => return Err(self.error(start, "unterminated comment")),
                    }
                }
            }
            let span = Span::new(start, self.pos);
            // Lookahead may lex the same comment twice; record it once.
            if self
                .trivia
                .last()
                .is_none_or(|last| last.start < span.start)
            {
                self.trivia.push(span);
            }
        }
    }

    fn ncname(&mut self) {
        while self.peek().is_some_and(is_name_char) {
            self.bump();
        }
    }

    /// An NCName or `prefix:local`, starting at a name start character.
    fn qname(&mut self) {
        self.ncname();
        if self.peek() == Some(':') && self.peek_nth(1).is_some_and(is_name_start) {
            self.pos += 1;
            self.ncname();
        }
    }

    // ---- expression modes ----

    fn expr(&mut self, operand: bool) -> LexResult {
        use TokenKind as K;
        let xquery = self.language == Language::XQuery;
        self.skip_trivia()?;
        let start = self.pos;
        let Some(c) = self.peek() else {
            return self.token(K::Eof, start);
        };
        let next = self.peek_nth(1);
        match c {
            '0'..='9' => self.number(),
            '.' if next.is_some_and(|n| n.is_ascii_digit()) => self.number(),
            '"' | '\'' => self.string_literal(c),
            'Q' if next == Some('{') => self.braced_uri(),
            c if is_name_start(c) => {
                self.ncname();
                if self.peek() == Some(':') {
                    if self.peek_nth(1) == Some('*') {
                        self.pos += 2;
                        return self.token(K::PrefixWildcard, start);
                    }
                    if self.peek_nth(1).is_some_and(is_name_start) {
                        self.pos += 1;
                        self.ncname();
                    }
                }
                self.token(K::Name, start)
            }
            '*' if next == Some(':') && self.peek_nth(2).is_some_and(is_name_start) => {
                self.pos += 2;
                self.ncname();
                self.token(K::LocalWildcard, start)
            }
            '<' if operand => {
                if self.starts_with("<!--") {
                    self.xml_comment()
                } else if self.starts_with("<?") {
                    self.xml_pi()
                } else if next.is_some_and(is_name_start) {
                    self.fixed(K::StartTagOpen, 1)
                } else {
                    self.fixed(K::Lt, 1)
                }
            }
            '<' => match next {
                Some('<') => self.fixed(K::LtLt, 2),
                Some('=') => self.fixed(K::LtEq, 2),
                _ => self.fixed(K::Lt, 1),
            },
            '>' => match next {
                Some('>') => self.fixed(K::GtGt, 2),
                Some('=') => self.fixed(K::GtEq, 2),
                _ => self.fixed(K::Gt, 1),
            },
            '(' if next == Some('#') && xquery => self.fixed(K::PragmaOpen, 2),
            '(' => self.fixed(K::LParen, 1),
            ')' => self.fixed(K::RParen, 1),
            '[' => self.fixed(K::LBracket, 1),
            ']' => self.fixed(K::RBracket, 1),
            '{' => self.fixed(K::LBrace, 1),
            '}' if xquery && next == Some('`') => self.fixed(K::InterpolationClose, 2),
            '}' => self.fixed(K::RBrace, 1),
            ',' => self.fixed(K::Comma, 1),
            ';' => self.fixed(K::Semicolon, 1),
            '.' if next == Some('.') => self.fixed(K::DotDot, 2),
            '.' => self.fixed(K::Dot, 1),
            '@' => self.fixed(K::At, 1),
            '$' => self.fixed(K::Dollar, 1),
            '/' if next == Some('/') => self.fixed(K::SlashSlash, 2),
            '/' => self.fixed(K::Slash, 1),
            '|' if next == Some('|') => self.fixed(K::BarBar, 2),
            '|' => self.fixed(K::Bar, 1),
            '!' if next == Some('=') => self.fixed(K::NotEq, 2),
            '!' => self.fixed(K::Bang, 1),
            '=' if next == Some('>') => self.fixed(K::Arrow, 2),
            '=' => self.fixed(K::Eq, 1),
            '+' => self.fixed(K::Plus, 1),
            '-' => self.fixed(K::Minus, 1),
            '*' => self.fixed(K::Star, 1),
            '?' => self.fixed(K::Question, 1),
            '#' if next == Some(')') && xquery => self.fixed(K::PragmaClose, 2),
            '#' => self.fixed(K::Hash, 1),
            '%' => self.fixed(K::Percent, 1),
            ':' => match next {
                Some(':') => self.fixed(K::ColonColon, 2),
                Some('=') => self.fixed(K::Assign, 2),
                _ => self.fixed(K::Colon, 1),
            },
            '`' if xquery && self.starts_with("``[") => self.fixed(K::StringConstructorOpen, 3),
            _ => {
                self.bump();
                Err(self.error(start, format!("unexpected character {c:?}")))
            }
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        self.pos - start
    }

    fn number(&mut self) -> LexResult {
        let start = self.pos;
        let mut kind = TokenKind::IntegerLiteral;
        self.digits();
        if self.peek() == Some('.') && self.peek_nth(1) != Some('.') {
            self.pos += 1;
            self.digits();
            kind = TokenKind::DecimalLiteral;
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            let save = self.pos;
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if self.digits() == 0 {
                self.pos = save;
                self.bump();
                return Err(self.error(start, "malformed exponent in numeric literal"));
            }
            kind = TokenKind::DoubleLiteral;
        }
        if self.peek().is_some_and(is_name_start) {
            self.bump();
            return Err(self.error(
                start,
                "a numeric literal must not be followed directly by a name",
            ));
        }
        self.token(kind, start)
    }

    fn string_literal(&mut self, quote: char) -> LexResult {
        let start = self.pos;
        self.pos += 1;
        loop {
            let at = self.pos;
            match self.bump() {
                None => return Err(self.error(start, "unterminated string literal")),
                Some(c) if c == quote => {
                    if self.peek() == Some(quote) {
                        self.pos += 1;
                    } else {
                        return self.token(TokenKind::StringLiteral, start);
                    }
                }
                Some(c) => self.check_char(c, at)?,
            }
        }
    }

    fn braced_uri(&mut self) -> LexResult {
        let start = self.pos;
        self.pos += 2;
        loop {
            let at = self.pos;
            match self.bump() {
                Some('}') => break,
                Some('{') | None => {
                    return Err(self.error(start, "unterminated braced URI literal"));
                }
                Some(c) => self.check_char(c, at)?,
            }
        }
        match self.peek() {
            Some('*') => {
                self.pos += 1;
                self.token(TokenKind::UriWildcard, start)
            }
            Some(c) if is_name_start(c) => {
                self.ncname();
                self.token(TokenKind::UriQualifiedName, start)
            }
            _ => Err(self.error(start, "expected a local name or '*' after Q{...}")),
        }
    }

    // ---- direct constructors ----

    fn xml_comment(&mut self) -> LexResult {
        let start = self.pos;
        self.pos += 4;
        loop {
            if self.starts_with("-->") {
                self.pos += 3;
                return self.token(TokenKind::XmlComment, start);
            }
            if self.starts_with("--") {
                self.pos += 2;
                return Err(self.error(start, "'--' is not allowed inside a comment"));
            }
            let at = self.pos;
            match self.bump() {
                Some(c) => self.check_char(c, at)?,
                None => return Err(self.error(start, "unterminated comment constructor")),
            }
        }
    }

    fn xml_pi(&mut self) -> LexResult {
        let start = self.pos;
        self.pos += 2;
        if !self.peek().is_some_and(is_name_start) {
            return Err(self.error(start, "expected a processing-instruction target"));
        }
        let target_start = self.pos;
        self.ncname();
        let target = self.src.get(target_start..self.pos).unwrap_or("");
        if target.eq_ignore_ascii_case("xml") {
            return Err(self.error(start, "'xml' is a reserved processing-instruction target"));
        }
        if !self.starts_with("?>") && !self.peek().is_some_and(is_xml_space) {
            return Err(self.error(start, "expected whitespace after the target"));
        }
        loop {
            if self.starts_with("?>") {
                self.pos += 2;
                return self.token(TokenKind::XmlPi, start);
            }
            let at = self.pos;
            match self.bump() {
                Some(c) => self.check_char(c, at)?,
                None => return Err(self.error(start, "unterminated processing instruction")),
            }
        }
    }

    fn cdata(&mut self) -> LexResult {
        let start = self.pos;
        self.pos += "<![CDATA[".len();
        loop {
            if self.starts_with("]]>") {
                self.pos += 3;
                return self.token(TokenKind::CData, start);
            }
            let at = self.pos;
            match self.bump() {
                Some(c) => self.check_char(c, at)?,
                None => return Err(self.error(start, "unterminated CDATA section")),
            }
        }
    }

    fn reference(&mut self) -> LexResult {
        let start = self.pos;
        self.pos += 1;
        if self.peek() == Some('#') {
            self.pos += 1;
            let hex = self.peek() == Some('x');
            if hex {
                self.pos += 1;
            }
            let digits_start = self.pos;
            while self.peek().is_some_and(|c| {
                if hex {
                    c.is_ascii_hexdigit()
                } else {
                    c.is_ascii_digit()
                }
            }) {
                self.pos += 1;
            }
            let digits = self.src.get(digits_start..self.pos).unwrap_or("");
            if digits.is_empty() || self.peek() != Some(';') {
                return Err(self.error(start, "malformed character reference"));
            }
            self.pos += 1;
            let value = u32::from_str_radix(digits, if hex { 16 } else { 10 }).ok();
            if !value
                .and_then(char::from_u32)
                .is_some_and(|c| crate::chars::is_referable_char(c, self.xml11))
            {
                return Err(SyntaxError::new(
                    "XQST0090",
                    "character reference does not denote a valid XML character",
                    Span::new(start, self.pos),
                ));
            }
            return self.token(TokenKind::CharRef, start);
        }
        let name_start = self.pos;
        self.ncname();
        let name = self.src.get(name_start..self.pos).unwrap_or("");
        if self.peek() != Some(';') || !PREDEFINED_ENTITIES.contains(&name) {
            return Err(self.error(start, "unknown entity reference"));
        }
        self.pos += 1;
        self.token(TokenKind::EntityRef, start)
    }

    fn tag(&mut self) -> LexResult {
        use TokenKind as K;
        let start = self.pos;
        match self.peek() {
            None => self.token(K::Eof, start),
            Some(c) if is_xml_space(c) => {
                while self.peek().is_some_and(is_xml_space) {
                    self.pos += 1;
                }
                self.token(K::TagWhitespace, start)
            }
            Some(c) if is_name_start(c) => {
                self.qname();
                self.token(K::Name, start)
            }
            Some('=') => self.fixed(K::Eq, 1),
            Some('"' | '\'') => self.fixed(K::AttrQuote, 1),
            Some('>') => self.fixed(K::TagClose, 1),
            Some('/') if self.peek_nth(1) == Some('>') => self.fixed(K::EmptyTagClose, 2),
            Some(c) => {
                self.bump();
                Err(self.error(start, format!("unexpected character {c:?} in a tag")))
            }
        }
    }

    /// Literal characters up to (not including) any of `stops`.
    fn chars_until(&mut self, stops: &[char]) -> LexResult {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if stops.contains(&c) {
                break;
            }
            self.check_char(c, self.pos)?;
            self.pos += c.len_utf8();
        }
        self.token(TokenKind::Chars, start)
    }

    fn element_content(&mut self) -> LexResult {
        use TokenKind as K;
        let start = self.pos;
        match self.peek() {
            None => self.token(K::Eof, start),
            Some('{') if self.peek_nth(1) == Some('{') => self.fixed(K::EscapedLBrace, 2),
            Some('{') => self.fixed(K::LBrace, 1),
            Some('}') if self.peek_nth(1) == Some('}') => self.fixed(K::EscapedRBrace, 2),
            Some('}') => {
                self.pos += 1;
                Err(self.error(start, "'}' in element content must be written '}}'"))
            }
            Some('<') => {
                if self.starts_with("</") {
                    self.fixed(K::EndTagOpen, 2)
                } else if self.starts_with("<!--") {
                    self.xml_comment()
                } else if self.starts_with("<![CDATA[") {
                    self.cdata()
                } else if self.starts_with("<?") {
                    self.xml_pi()
                } else if self.peek_nth(1).is_some_and(is_name_start) {
                    self.fixed(K::StartTagOpen, 1)
                } else {
                    self.pos += 1;
                    Err(self.error(start, "'<' in element content must start a tag"))
                }
            }
            Some('&') => self.reference(),
            Some(_) => self.chars_until(&['{', '}', '<', '&']),
        }
    }

    fn attr_value(&mut self, quote: char) -> LexResult {
        use TokenKind as K;
        let start = self.pos;
        match self.peek() {
            None => Err(self.error(start, "unterminated attribute value")),
            Some(c) if c == quote => {
                if self.peek_nth(1) == Some(quote) {
                    self.fixed(K::EscapedQuote, 2)
                } else {
                    self.fixed(K::AttrQuote, 1)
                }
            }
            Some('{') if self.peek_nth(1) == Some('{') => self.fixed(K::EscapedLBrace, 2),
            Some('{') => self.fixed(K::LBrace, 1),
            Some('}') if self.peek_nth(1) == Some('}') => self.fixed(K::EscapedRBrace, 2),
            Some('}') => {
                self.pos += 1;
                Err(self.error(start, "'}' in an attribute value must be written '}}'"))
            }
            Some('<') => {
                self.pos += 1;
                Err(self.error(start, "'<' is not allowed in an attribute value"))
            }
            Some('&') => self.reference(),
            Some(_) => self.chars_until(&[quote, '{', '}', '<', '&']),
        }
    }

    fn string_constructor(&mut self) -> LexResult {
        use TokenKind as K;
        let start = self.pos;
        if self.starts_with("]``") {
            return self.fixed(K::StringConstructorClose, 3);
        }
        if self.starts_with("`{") {
            return self.fixed(K::InterpolationOpen, 2);
        }
        while !self.starts_with("]``") && !self.starts_with("`{") {
            let at = self.pos;
            match self.bump() {
                Some(c) => self.check_char(c, at)?,
                None => return Err(self.error(start, "unterminated string constructor")),
            }
        }
        self.token(K::Chars, start)
    }

    fn pragma_contents(&mut self) -> LexResult {
        let start = self.pos;
        while !self.starts_with("#)") {
            let at = self.pos;
            match self.bump() {
                Some(c) => self.check_char(c, at)?,
                None => return Err(self.error(start, "unterminated pragma")),
            }
        }
        self.token(TokenKind::PragmaContents, start)
    }
}

/// Names after which an operand is expected, so that a following `<` opens a
/// direct constructor. Used only by [`tokenize`].
const OPERAND_PRECEDING_NAMES: &[&str] = &[
    "return",
    "then",
    "else",
    "in",
    "satisfies",
    "and",
    "or",
    "div",
    "idiv",
    "mod",
    "union",
    "intersect",
    "except",
    "to",
    "eq",
    "ne",
    "lt",
    "le",
    "gt",
    "ge",
    "is",
    "where",
    "by",
    "at",
    "default",
    "collation",
    "of",
    "otherwise",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Expr,
    Tag { end: bool },
    Content,
    Attr(char),
    StringConstructor,
}

/// Tokenizes a whole query without a parser, guessing each token's mode from
/// the tokens before it.
///
/// The guess follows the structure of direct constructors, string constructors
/// and pragmas exactly; the only heuristic is whether `<` after a name is
/// less-than or a constructor. Use it for tests, fuzzing and highlighting; the
/// parser drives [`Lexer`] directly. Comments are not returned as tokens.
pub fn tokenize(src: &str, language: Language) -> Result<Vec<Token>, SyntaxError> {
    use TokenKind as K;
    let mut lexer = Lexer::new(src, language);
    let mut stack = vec![Ctx::Expr];
    let mut tokens = Vec::new();
    let mut after_operand = false;
    let mut pragma_name_pending = false;
    loop {
        let ctx = stack.last().copied().unwrap_or(Ctx::Expr);
        let mode = match ctx {
            Ctx::Expr if after_operand => Mode::Operator,
            Ctx::Expr => Mode::Operand,
            Ctx::Tag { .. } => Mode::Tag,
            Ctx::Content => Mode::ElementContent,
            Ctx::Attr(q) => Mode::AttrValue(q),
            Ctx::StringConstructor => Mode::StringConstructor,
        };
        let tok = lexer.next_token(mode)?;
        tokens.push(tok);
        match (ctx, tok.kind) {
            (_, K::Eof) => {
                if stack.len() == 1 {
                    return Ok(tokens);
                }
                return Err(SyntaxError::new(
                    "XPST0003",
                    "unexpected end of query",
                    tok.span,
                ));
            }
            (Ctx::Expr, kind) => {
                after_operand = match kind {
                    K::LBrace => {
                        stack.push(Ctx::Expr);
                        false
                    }
                    K::RBrace | K::InterpolationClose => {
                        stack.pop();
                        true
                    }
                    K::StartTagOpen => {
                        stack.push(Ctx::Tag { end: false });
                        false
                    }
                    K::StringConstructorOpen => {
                        stack.push(Ctx::StringConstructor);
                        false
                    }
                    K::PragmaOpen => {
                        pragma_name_pending = true;
                        false
                    }
                    K::Name if pragma_name_pending => {
                        pragma_name_pending = false;
                        let contents = lexer.next_token(Mode::PragmaContents)?;
                        tokens.push(contents);
                        false
                    }
                    K::UriQualifiedName if pragma_name_pending => {
                        pragma_name_pending = false;
                        let contents = lexer.next_token(Mode::PragmaContents)?;
                        tokens.push(contents);
                        false
                    }
                    K::Name => !OPERAND_PRECEDING_NAMES.contains(&tok.text(src)),
                    K::Star => !after_operand,
                    K::UriQualifiedName
                    | K::UriWildcard
                    | K::PrefixWildcard
                    | K::LocalWildcard
                    | K::IntegerLiteral
                    | K::DecimalLiteral
                    | K::DoubleLiteral
                    | K::StringLiteral
                    | K::RParen
                    | K::RBracket
                    | K::Dot
                    | K::DotDot
                    | K::PragmaClose
                    | K::XmlComment
                    | K::XmlPi => true,
                    _ => false,
                };
            }
            (Ctx::Tag { end }, K::TagClose) => {
                stack.pop();
                if end {
                    // The end tag closes the element's content.
                    stack.pop();
                    after_operand = true;
                } else {
                    stack.push(Ctx::Content);
                }
            }
            (Ctx::Tag { .. }, K::EmptyTagClose) => {
                stack.pop();
                after_operand = true;
            }
            (Ctx::Tag { .. }, K::AttrQuote) => {
                let quote = tok.text(src).chars().next().unwrap_or('"');
                stack.push(Ctx::Attr(quote));
            }
            (Ctx::Attr(_), K::AttrQuote) => {
                stack.pop();
            }
            (Ctx::Content | Ctx::Attr(_), K::LBrace) => {
                stack.push(Ctx::Expr);
                after_operand = false;
            }
            (Ctx::Content, K::StartTagOpen) => stack.push(Ctx::Tag { end: false }),
            (Ctx::Content, K::EndTagOpen) => stack.push(Ctx::Tag { end: true }),
            (Ctx::StringConstructor, K::InterpolationOpen) => {
                stack.push(Ctx::Expr);
                after_operand = false;
            }
            (Ctx::StringConstructor, K::StringConstructorClose) => {
                stack.pop();
                after_operand = true;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TokenKind as K;

    fn kinds(src: &str) -> Vec<TokenKind> {
        match tokenize(src, Language::XQuery) {
            Ok(tokens) => tokens.into_iter().map(|t| t.kind).collect(),
            Err(e) => panic!("{src:?}: {e}"),
        }
    }

    fn texts(src: &str) -> Vec<&str> {
        match tokenize(src, Language::XQuery) {
            Ok(tokens) => tokens.into_iter().map(|t| t.text(src)).collect(),
            Err(e) => panic!("{src:?}: {e}"),
        }
    }

    fn err(src: &str) -> SyntaxError {
        match tokenize(src, Language::XQuery) {
            Ok(t) => panic!("{src:?} tokenized: {t:?}"),
            Err(e) => e,
        }
    }

    #[test]
    fn names_and_operators() {
        assert_eq!(
            texts("a-b - c:d!=$e, *:f, g:*, Q{u}h, Q{u}*"),
            vec![
                "a-b", "-", "c:d", "!=", "$", "e", ",", "*:f", ",", "g:*", ",", "Q{u}h", ",",
                "Q{u}*", ""
            ]
        );
        assert_eq!(
            texts("child::x/@y//z[1]"),
            vec![
                "child", "::", "x", "/", "@", "y", "//", "z", "[", "1", "]", ""
            ]
        );
        assert_eq!(texts("let $a:=1"), vec!["let", "$", "a", ":=", "1", ""]);
        assert_eq!(
            texts("$m?a=>f()"),
            vec!["$", "m", "?", "a", "=>", "f", "(", ")", ""]
        );
    }

    #[test]
    fn numbers() {
        assert_eq!(
            kinds("1 1.5 .5 1. 1e3 1.5E-2"),
            vec![
                K::IntegerLiteral,
                K::DecimalLiteral,
                K::DecimalLiteral,
                K::DecimalLiteral,
                K::DoubleLiteral,
                K::DoubleLiteral,
                K::Eof
            ]
        );
        assert_eq!(texts("1 to 3"), vec!["1", "to", "3", ""]);
        assert_eq!(err("10div 3").code(), "XPST0003");
        assert_eq!(err("1e").code(), "XPST0003");
    }

    #[test]
    fn strings_and_comments() {
        assert_eq!(texts(r#""a""b" 'c''d'"#), vec![r#""a""b""#, "'c''d'", ""]);
        assert_eq!(
            texts("1 (: a (: nested :) comment :) + 2"),
            vec!["1", "+", "2", ""]
        );
        assert_eq!(
            texts("'(: not a comment :)'"),
            vec!["'(: not a comment :)'", ""]
        );
        assert!(err("'open").message().contains("unterminated"));
        assert!(err("(: open").message().contains("unterminated"));
        let mut lexer = Lexer::new("1 (:x:) (:y:)", Language::XQuery);
        while lexer.next_token(Mode::Operand).map(|t| t.kind) != Ok(K::Eof) {}
        assert_eq!(lexer.trivia(), &[Span::new(2, 7), Span::new(8, 13)]);
    }

    #[test]
    fn less_than_vs_constructor() {
        assert_eq!(
            kinds("$a<b"),
            vec![K::Dollar, K::Name, K::Lt, K::Name, K::Eof]
        );
        assert_eq!(kinds("a <b"), vec![K::Name, K::Lt, K::Name, K::Eof]);
        assert_eq!(
            kinds("return <b/>"),
            vec![K::Name, K::StartTagOpen, K::Name, K::EmptyTagClose, K::Eof]
        );
        assert_eq!(
            kinds("1 << 2"),
            vec![K::IntegerLiteral, K::LtLt, K::IntegerLiteral, K::Eof]
        );
    }

    #[test]
    fn direct_constructors() {
        let src = r#"<a x="1{$v}""" y='{{'>t{1}&lt;&#x20;<b/><!--c--><?p d?><![CDATA[<]]></a>"#;
        assert_eq!(
            texts(src),
            vec![
                "<",
                "a",
                " ",
                "x",
                "=",
                "\"",
                "1",
                "{",
                "$",
                "v",
                "}",
                "\"\"",
                "\"",
                " ",
                "y",
                "=",
                "'",
                "{{",
                "'",
                ">",
                "t",
                "{",
                "1",
                "}",
                "&lt;",
                "&#x20;",
                "<",
                "b",
                "/>",
                "<!--c-->",
                "<?p d?>",
                "<![CDATA[<]]>",
                "</",
                "a",
                ">",
                ""
            ]
        );
        assert_eq!(err("<a>}</a>").code(), "XPST0003");
        assert_eq!(err("<a>&bogus;</a>").code(), "XPST0003");
        assert_eq!(err("<a>&#0;</a>").code(), "XQST0090");
        assert_eq!(err("<?xml x?>").code(), "XPST0003");
        assert_eq!(err("<!-- a -- b -->").code(), "XPST0003");
    }

    #[test]
    fn string_constructors_and_pragmas() {
        assert_eq!(
            texts("``[a `{1}` b]``"),
            vec!["``[", "a ", "`{", "1", "}`", " b", "]``", ""]
        );
        assert_eq!(
            texts("(# p:x some stuff #) {1}"),
            vec!["(#", "p:x", " some stuff ", "#)", "{", "1", "}", ""]
        );
    }

    #[test]
    fn xpath_has_no_constructors() {
        let xpath = |src| {
            tokenize(src, Language::XPath)
                .map(|t| t.into_iter().map(|t| t.kind).collect::<Vec<_>>())
        };
        assert_eq!(xpath("/<a"), Ok(vec![K::Slash, K::Lt, K::Name, K::Eof]));
        assert_eq!(
            xpath("(# p #)"),
            Ok(vec![
                K::LParen,
                K::Hash,
                K::Name,
                K::Hash,
                K::RParen,
                K::Eof
            ])
        );
    }

    #[test]
    fn rejects_invalid_characters() {
        assert_eq!(err("'\u{1}'").code(), "XPST0003");
        assert_eq!(err("1 ~ 2").code(), "XPST0003");
    }
}
