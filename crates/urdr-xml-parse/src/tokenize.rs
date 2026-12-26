//! The tokenizer: cuts UTF-8 text held in memory into markup and text
//! without copying anything, and a stream in a window ([`Stream`]).
//!
//! It finds where each piece of the document starts and ends, as
//! `quick-xml` does, and gives exactly the pieces, positions and errors
//! that `quick-xml`'s reader over a byte slice gives with the parser's
//! settings (see the tests): no end-name checks, no comment
//! checks, empty-element tags kept as they are, text not trimmed.
//! Everything else (names, characters, attributes, references) is
//! checked by the parser, as for a stream. The tests below hold the
//! two tokenizers to the same pieces over the conformance suite, the
//! benchmark documents and random documents.
//!
//! Two things make it cheaper than the reader it stands in for. The text
//! is checked for UTF-8 once, in one pass over the whole document, where
//! the reader checks every piece on its own; a piece that reaches past
//! the first byte that is not UTF-8 gives the reader's error, in the same
//! place. And the markup is found with `memchr`, which looks at many
//! bytes at a time (SIMD), from safe code.

use std::io::{self, BufRead};

use memchr::{memchr, memchr2, memchr3, memchr3_iter};
use quick_xml::errors::{Error, IllFormedError, SyntaxError};

/// A piece of the document. Each borrows the document; the names follow
/// `quick-xml`'s events, whose text they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    /// `<?xml ...?>`: what is between `<?` and `?>`.
    Decl(&'a str),
    /// `<!DOCTYPE ...>`: what follows `<!DOCTYPE` and its whitespace.
    DocType(&'a str),
    /// A start tag: what is between `<` and `>`.
    Start(&'a str),
    /// An empty-element tag: what is between `<` and `/>`.
    Empty(&'a str),
    /// An end tag: what is between `</` and `>`, without whitespace at
    /// the end.
    End(&'a str),
    /// Text up to the next `<` or `&`, never empty.
    Text(&'a str),
    /// A CDATA section's content.
    CData(&'a str),
    /// A comment's content.
    Comment(&'a str),
    /// A processing instruction: what is between `<?` and `?>`.
    Pi(&'a str),
    /// A reference: what is between `&` and `;`.
    Ref(&'a str),
    /// The end of the document.
    Eof,
}

/// Why the document cannot be cut into pieces: the errors of
/// `quick-xml` that the tokenizer can meet, small enough to return
/// cheaply. [`quick_xml::Error::from`] gives the reader's own error, and
/// so its message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenError {
    Syntax(SyntaxError),
    UnclosedReference,
    MissingDoctypeName,
    Utf8(std::str::Utf8Error),
}

impl From<SyntaxError> for TokenError {
    fn from(e: SyntaxError) -> Self {
        Self::Syntax(e)
    }
}

impl From<TokenError> for Error {
    fn from(e: TokenError) -> Self {
        match e {
            TokenError::Syntax(e) => e.into(),
            TokenError::UnclosedReference => IllFormedError::UnclosedReference.into(),
            TokenError::MissingDoctypeName => IllFormedError::MissingDoctypeName.into(),
            TokenError::Utf8(e) => e.into(),
        }
    }
}

/// Where the tokenizer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// In text, or at the `<` or `&` that ends it.
    Text,
    /// At a `&`.
    Ref,
    /// At a `<`.
    Markup,
    /// Past the end.
    Done,
}

/// Cuts UTF-8 text in memory into [`Token`]s.
#[derive(Debug, Clone)]
pub(crate) struct Tokenizer<'a> {
    input: &'a [u8],
    /// The longest start of `input` that is UTF-8.
    text: &'a str,
    pos: usize,
    state: State,
    /// The piece last asked for reaches the end of `input`: with more
    /// input it could be another piece, or none of the error it gave.
    short: bool,
}

/// XML whitespace, as `quick-xml` has it.
const fn is_whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\r' | b'\n' | b'\t')
}

impl<'a> Tokenizer<'a> {
    /// A tokenizer at the start of `input`, which must not start with a
    /// byte order mark (the parser has taken it off).
    ///
    /// The whole input is checked for UTF-8 once here. `simdutf8` does it
    /// several bytes at a step and only says yes or no; on a no, the
    /// standard library's check finds the place, so the errors are the
    /// ones it always gave.
    pub(crate) fn new(input: &'a [u8]) -> Self {
        let text = match simdutf8::basic::from_utf8(input)
            .map_err(|_| ())
            .or_else(|()| std::str::from_utf8(input))
        {
            Ok(text) => text,
            // The start up to the error is UTF-8, so this cannot fail.
            Err(e) => std::str::from_utf8(input.get(..e.valid_up_to()).unwrap_or_default())
                .unwrap_or_default(),
        };
        Self {
            input,
            text,
            pos: 0,
            state: State::Text,
            short: false,
        }
    }

    /// A tokenizer that goes on in `text` where another one stopped
    /// ([`Tokenizer::place`]).
    fn resume(text: &'a str, place: Place) -> Self {
        Self {
            input: text.as_bytes(),
            text,
            pos: place.pos,
            state: place.state,
            short: false,
        }
    }

    /// Where the tokenizer is.
    fn place(&self) -> Place {
        Place {
            pos: self.pos,
            state: self.state,
        }
    }

    /// The document from `from` to `to`, as written. Every piece the
    /// tokenizer gave is UTF-8, so between two of its positions there is
    /// always text.
    pub(crate) fn written(&self, from: usize, to: usize) -> &'a str {
        self.text.get(from..to).unwrap_or_default()
    }

    /// Whether the next piece is markup: the text before it is complete.
    pub(crate) fn at_markup(&self) -> bool {
        self.state == State::Markup
    }

    /// Reads the end tag `</name>`, written without whitespace, if it is
    /// what comes next. Otherwise nothing is read, and [`Tokenizer::next`]
    /// says what is there. Most end tags are read this way: knowing the
    /// name, nothing has to be searched for or compared twice.
    pub(crate) fn end_tag(&mut self, name: &str) -> bool {
        let rest = self.input.get(self.pos..).unwrap_or_default();
        let found = rest
            .strip_prefix(b"</")
            .and_then(|r| r.strip_prefix(name.as_bytes()))
            .is_some_and(|r| r.first() == Some(&b'>'));
        // In any other state a `<` here is not the start of a piece.
        let found = found && matches!(self.state, State::Text | State::Markup);
        if found {
            self.pos += name.len() + 3;
            self.state = State::Text;
        }
        found
    }

    /// How far the tokenizer has read, in bytes.
    pub(crate) fn position(&self) -> usize {
        self.pos
    }

    /// The text from `from` to `to`, or the error of a piece that holds
    /// bytes that are not UTF-8.
    fn str(&self, from: usize, to: usize) -> Result<&'a str, TokenError> {
        if let Some(s) = self.text.get(from..to) {
            return Ok(s);
        }
        let bytes = self.input.get(from..to).unwrap_or_default();
        std::str::from_utf8(bytes).map_err(TokenError::Utf8)
    }

    /// The next piece of the document.
    ///
    /// # Errors
    /// The error `quick-xml` gives at the same place: a construct that is
    /// not closed, a reference without `;`, markup that is not known, or
    /// bytes that are not UTF-8.
    pub(crate) fn next(&mut self) -> Result<Token<'a>, TokenError> {
        self.short = false;
        loop {
            match self.state {
                State::Done => return Ok(Token::Eof),
                State::Text => {
                    let rest = self.input.get(self.pos..).unwrap_or_default();
                    match memchr2(b'<', b'&', rest) {
                        Some(0) => {
                            self.state = if rest.first() == Some(&b'<') {
                                State::Markup
                            } else {
                                State::Ref
                            };
                        }
                        Some(i) => {
                            let from = self.pos;
                            self.pos += i;
                            self.state = if rest.get(i) == Some(&b'<') {
                                State::Markup
                            } else {
                                State::Ref
                            };
                            return self.str(from, self.pos).map(Token::Text);
                        }
                        None => {
                            self.short = true;
                            let from = self.pos;
                            self.pos = self.input.len();
                            self.state = State::Done;
                            let text = self.str(from, self.pos)?;
                            return Ok(if text.is_empty() {
                                Token::Eof
                            } else {
                                Token::Text(text)
                            });
                        }
                    }
                }
                State::Ref => return self.reference(),
                State::Markup => {
                    // Whatever happens, the next piece starts as text.
                    self.state = State::Text;
                    return self.markup();
                }
            }
        }
    }

    /// Reads a reference, at its `&`.
    fn reference(&mut self) -> Result<Token<'a>, TokenError> {
        let from = self.pos;
        let rest = self.input.get(from + 1..).unwrap_or_default();
        match memchr3(b';', b'&', b'<', rest) {
            Some(i) if rest.get(i) == Some(&b';') => {
                self.pos = from + i + 2;
                self.state = State::Text;
                let all = self.str(from, self.pos)?;
                Ok(Token::Ref(all.get(1..all.len() - 1).unwrap_or_default()))
            }
            Some(i) => {
                // A `&` stays in this state; a `<` goes on to markup.
                if rest.get(i) == Some(&b'<') {
                    self.state = State::Markup;
                }
                self.pos = from + i + 1;
                self.str(from, self.pos)?;
                Err(TokenError::UnclosedReference)
            }
            None => {
                self.short = true;
                self.pos = self.input.len();
                self.state = State::Done;
                self.str(from, self.pos)?;
                Err(TokenError::UnclosedReference)
            }
        }
    }

    /// Reads markup, at its `<`.
    fn markup(&mut self) -> Result<Token<'a>, TokenError> {
        let from = self.pos;
        let rest = self.input.get(from..).unwrap_or_default();
        match rest.get(1) {
            None => {
                self.short = true;
                Err(SyntaxError::UnclosedTag.into())
            }
            Some(b'!') => self.bang(),
            Some(b'/') => {
                let len = self.tag_end()?;
                let all = self.str(from, from + len)?;
                let content = all.get(2..len - 1).unwrap_or_default();
                // Whitespace at the end is dropped, unless that is all
                // there is.
                let name = match content.bytes().rposition(|b| !is_whitespace(b)) {
                    Some(last) => content.get(..=last).unwrap_or_default(),
                    None => content,
                };
                Ok(Token::End(name))
            }
            Some(b'?') => self.question_mark(),
            Some(_) => {
                let len = self.tag_end()?;
                let all = self.str(from, from + len)?;
                Ok(match all.strip_suffix("/>") {
                    Some(content) => Token::Empty(content.get(1..).unwrap_or_default()),
                    None => Token::Start(all.get(1..len - 1).unwrap_or_default()),
                })
            }
        }
    }

    /// Finds the `>` that ends a tag at `self.pos`, outside quotes, and
    /// moves past it. Returns the length of the tag with `<` and `>`.
    fn tag_end(&mut self) -> Result<usize, TokenError> {
        let rest = self.input.get(self.pos..).unwrap_or_default();
        let mut quote = 0u8;
        for i in memchr3_iter(b'>', b'\'', b'"', rest) {
            let b = rest.get(i).copied().unwrap_or_default();
            match (quote, b) {
                (0, b'>') => {
                    self.pos += i + 1;
                    return Ok(i + 1);
                }
                (0, q) => quote = q,
                (q, b) if q == b => quote = 0,
                _ => {}
            }
        }
        self.short = true;
        Err(match quote {
            b'\'' => SyntaxError::UnclosedSingleQuotedAttributeValue,
            b'"' => SyntaxError::UnclosedDoubleQuotedAttributeValue,
            _ => SyntaxError::UnclosedTag,
        }
        .into())
    }

    /// Reads a processing instruction or an XML declaration, at its `<`.
    fn question_mark(&mut self) -> Result<Token<'a>, TokenError> {
        let from = self.pos;
        let rest = self.input.get(from..).unwrap_or_default();
        let end =
            memchr::memchr_iter(b'>', rest).find(|&i| i > 0 && rest.get(i - 1) == Some(&b'?'));
        let unclosed = || {
            let decl = rest.starts_with(b"<?xml")
                && rest.get(5).is_none_or(|&b| is_whitespace(b) || b == b'?');
            if decl {
                SyntaxError::UnclosedXmlDecl
            } else {
                SyntaxError::UnclosedPI
            }
        };
        let Some(i) = end else {
            self.short = true;
            return Err(unclosed().into());
        };
        let len = i + 1;
        self.pos += len;
        let all = self.str(from, from + len)?;
        if len <= 3 {
            return Err(unclosed().into());
        }
        let content = all.get(2..len - 2).unwrap_or_default();
        let bytes = content.as_bytes();
        if bytes.starts_with(b"xml") && bytes.get(3).is_none_or(|&b| is_whitespace(b)) {
            Ok(Token::Decl(content))
        } else {
            Ok(Token::Pi(content))
        }
    }

    /// Reads a comment, a CDATA section or a document type declaration,
    /// at its `<`.
    fn bang(&mut self) -> Result<Token<'a>, TokenError> {
        let from = self.pos;
        let rest = self.input.get(from..).unwrap_or_default();
        let (end, unclosed) = match rest.get(2) {
            Some(b'[') => (
                memchr::memchr_iter(b'>', rest)
                    .find(|&i| rest.get(..i).is_some_and(|r| r.ends_with(b"]]"))),
                SyntaxError::UnclosedCData,
            ),
            Some(b'-') => (
                memchr::memchr_iter(b'>', rest)
                    .find(|&i| i > 5 && rest.get(..i).is_some_and(|r| r.ends_with(b"--"))),
                SyntaxError::UnclosedComment,
            ),
            Some(b'D' | b'd') => (doctype_end(rest), SyntaxError::UnclosedDoctype),
            other => {
                self.short = other.is_none();
                return Err(SyntaxError::InvalidBangMarkup.into());
            }
        };
        let Some(i) = end else {
            self.short = true;
            self.pos = self.input.len();
            return Err(unclosed.into());
        };
        let len = i + 1;
        self.pos += len;
        let all = self.str(from, from + len)?;
        let bytes = all.as_bytes();
        match unclosed {
            SyntaxError::UnclosedComment if bytes.starts_with(b"<!--") => {
                Ok(Token::Comment(all.get(4..len - 3).unwrap_or_default()))
            }
            SyntaxError::UnclosedCData if bytes.starts_with(b"<![CDATA[") => {
                Ok(Token::CData(all.get(9..len - 3).unwrap_or_default()))
            }
            SyntaxError::UnclosedDoctype
                if bytes
                    .get(..9)
                    .is_some_and(|b| b.eq_ignore_ascii_case(b"<!DOCTYPE")) =>
            {
                let body = all.get(9..len - 1).unwrap_or_default();
                match body.bytes().position(|b| !is_whitespace(b)) {
                    Some(start) => Ok(Token::DocType(body.get(start..).unwrap_or_default())),
                    None => Err(TokenError::MissingDoctypeName),
                }
            }
            other => Err(other.into()),
        }
    }
}

/// A place in the text a [`Tokenizer`] reads.
#[derive(Debug, Clone, Copy)]
struct Place {
    pos: usize,
    state: State,
}

/// Up to this many bytes of an unfinished piece are looked at again after
/// every read. A longer piece is looked at again only when it has doubled,
/// so that the work stays in proportion to its length.
const RETRY: usize = 64 << 10;

/// Cuts a stream of UTF-8 into the [`Token`]s a [`Tokenizer`] gives for the
/// same bytes in memory.
///
/// The text read and not yet used lies in a window, a `String` that the
/// caller keeps, so that a token can borrow it while the parser works. The
/// tokenizer reads in the window; a piece that reaches the window's end is
/// not trusted until the stream has ended: more is read and the piece is
/// looked at again. The window therefore holds one read, or the longest
/// piece of the document when that is longer.
pub(crate) struct Stream<'a> {
    /// `None` once the end was reached.
    reader: Option<Box<dyn BufRead + 'a>>,
    place: Place,
    /// Where the window starts in the stream.
    base: u64,
    /// Bytes read that do not go into the window: the start of a character
    /// cut by the end of a read, or everything from the first bytes that
    /// are not UTF-8 (`broken`).
    rest: Vec<u8>,
    broken: bool,
    /// A read error met after bytes that are still to be looked at.
    failed: Option<io::Error>,
}

impl<'a> Stream<'a> {
    /// A stream over `reader`; `None` when the window that the caller
    /// passes holds the whole text already.
    pub(crate) fn new(reader: Option<Box<dyn BufRead + 'a>>) -> Self {
        Self {
            reader,
            place: Place {
                pos: 0,
                state: State::Text,
            },
            base: 0,
            rest: Vec::new(),
            broken: false,
            failed: None,
        }
    }

    /// How far the stream has been cut, in bytes.
    pub(crate) fn position(&self) -> u64 {
        self.base + self.place.pos as u64
    }

    /// As [`Tokenizer::at_markup`].
    pub(crate) fn at_markup(&self) -> bool {
        self.place.state == State::Markup
    }

    /// As [`Tokenizer::end_tag`], for what `window` holds.
    pub(crate) fn end_tag(&mut self, window: &str, name: &str) -> bool {
        let mut tokenizer = Tokenizer::resume(window, self.place);
        let found = tokenizer.end_tag(name);
        self.place = tokenizer.place();
        found
    }

    /// The next piece of the document, with its text as written, when
    /// `window` holds all of it. `None` asks for a [`Stream::fill`].
    pub(crate) fn next<'w>(
        &mut self,
        window: &'w str,
    ) -> Option<Result<(Token<'w>, &'w str), TokenError>> {
        let mut tokenizer = Tokenizer::resume(window, self.place);
        let token = tokenizer.next();
        if tokenizer.short && (self.reader.is_some() || self.broken) {
            return None;
        }
        let from = self.place.pos;
        self.place = tokenizer.place();
        Some(token.map(|t| (t, tokenizer.written(from, self.place.pos))))
    }

    /// Drops the used part of `window` and reads more into it.
    ///
    /// # Errors
    /// What reading gives, and for a piece that holds bytes that are not
    /// UTF-8 the error the tokenizer gives for it.
    pub(crate) fn fill(&mut self, window: &mut String) -> Result<(), Error> {
        // After an error the parser may have lost the window.
        window.drain(..self.place.pos.min(window.len()));
        self.base += self.place.pos as u64;
        self.place.pos = 0;
        if self.broken {
            return Err(self.broken_piece(window));
        }
        let pending = window.len();
        let enough = if pending > RETRY { 2 * pending } else { 0 };
        loop {
            if let Some(e) = self.failed.take() {
                return Err(e.into());
            }
            let before = window.len();
            if let Err(e) = self.read(window) {
                if window.len() == pending {
                    return Err(e.into());
                }
                self.failed = Some(e);
                return Ok(());
            }
            let ended = self.reader.is_none() || self.broken;
            if ended || (window.len() > before && window.len() >= enough) {
                return Ok(());
            }
        }
    }

    /// Reads once, and moves what is UTF-8 into `window`.
    fn read(&mut self, window: &mut String) -> io::Result<()> {
        let Some(reader) = &mut self.reader else {
            return Ok(());
        };
        while let Err(e) = reader.fill_buf() {
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        // What the loop has read is still there.
        let chunk = reader.fill_buf()?;
        let n = chunk.len();
        if n == 0 {
            self.reader = None;
            self.broken = !self.rest.is_empty();
            return Ok(());
        }
        let joined;
        let bytes = if self.rest.is_empty() {
            chunk
        } else {
            self.rest.extend_from_slice(chunk);
            joined = std::mem::take(&mut self.rest);
            &joined
        };
        match simdutf8::basic::from_utf8(bytes) {
            Ok(text) => window.push_str(text),
            Err(_) => {
                // The slower check says where the first bad bytes are.
                if let Some(part) = bytes.utf8_chunks().next() {
                    window.push_str(part.valid());
                    let rest = bytes.get(part.valid().len()..).unwrap_or_default();
                    self.rest = rest.to_vec();
                    self.broken = std::str::from_utf8(rest).is_err_and(|e| e.error_len().is_some());
                }
            }
        }
        reader.consume(n);
        Ok(())
    }

    /// The error of the piece that starts in `window` and reaches the bytes
    /// that are not UTF-8. The piece is read to its end, as it is in
    /// memory: one that is not closed gives that error.
    fn broken_piece(&mut self, window: &str) -> Error {
        let mut bytes = window.as_bytes().to_vec();
        bytes.append(&mut self.rest);
        loop {
            let mut tokenizer = Tokenizer::new(&bytes);
            tokenizer.state = self.place.state;
            let token = tokenizer.next();
            let Some(reader) = self.reader.as_mut().filter(|_| tokenizer.short) else {
                return match token {
                    Err(e) => e.into(),
                    // Not reached: the piece holds the bad bytes.
                    Ok(_) => io::Error::from(io::ErrorKind::InvalidData).into(),
                };
            };
            let enough = bytes.len() + bytes.len().max(RETRY);
            while bytes.len() < enough {
                let n = match reader.fill_buf() {
                    Ok([]) => {
                        self.reader = None;
                        break;
                    }
                    Ok(chunk) => {
                        bytes.extend_from_slice(chunk);
                        chunk.len()
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => 0,
                    Err(e) => return e.into(),
                };
                reader.consume(n);
            }
        }
    }
}

/// Where the `>` that ends a document type declaration is, in `rest`
/// (which starts at its `<`): outside the quoted identifiers, after the
/// internal subset, whose own declarations, comments and processing
/// instructions may hold `>`. This is `quick-xml`'s reading of a DOCTYPE
/// with the whole document at hand; the parser reads the declaration
/// itself afterwards, and checks it.
fn doctype_end(rest: &[u8]) -> Option<usize> {
    let mut i = 0;
    // Before the internal subset: quoted literals hide `[` and `>`.
    loop {
        let j = i + rest
            .get(i..)?
            .iter()
            .position(|&b| matches!(b, b'\'' | b'"' | b'[' | b'>'))?;
        match rest.get(j)? {
            b'>' => return Some(j),
            b'[' => {
                i = j + 1;
                break;
            }
            &q => i = j + 1 + memchr(q, rest.get(j + 1..)?)? + 1,
        }
    }
    // Inside the internal subset.
    loop {
        let j = i + memchr2(b']', b'<', rest.get(i..)?)?;
        if rest.get(j)? == &b']' {
            return Some(j + 1 + memchr(b'>', rest.get(j + 1..)?)?);
        }
        let markup = rest.get(j + 1..)?;
        i = j + 1 + subset_markup_end(markup)?;
    }
}

/// How far a piece of markup in the internal subset reaches: `markup`
/// starts after its `<`. Returns where the subset goes on.
fn subset_markup_end(markup: &[u8]) -> Option<usize> {
    if let Some(body) = markup.strip_prefix(b"?") {
        // `?>` ends a processing instruction, with a `?` after the one
        // that starts it.
        let i =
            memchr::memchr_iter(b'>', body).find(|&i| i > 0 && body.get(i - 1) == Some(&b'?'))?;
        return Some(1 + i + 1);
    }
    if markup.starts_with(b"!--") {
        let body = markup.get(3..)?;
        let i = memchr::memchr_iter(b'>', body)
            .find(|&i| body.get(..i).is_some_and(|b| b.ends_with(b"--")))?;
        return Some(3 + i + 1);
    }
    if markup.starts_with(b"!ELEMENT") {
        return Some(8 + memchr(b'>', markup.get(8..)?)? + 1);
    }
    let keyword = [&b"!ENTITY"[..], b"!ATTLIST", b"!NOTATION"]
        .into_iter()
        .find(|k| markup.starts_with(k));
    if let Some(k) = keyword {
        // Quoted values may hold `>`.
        let body = markup.get(k.len()..)?;
        let mut quote = 0u8;
        for i in memchr3_iter(b'>', b'\'', b'"', body) {
            match (quote, *body.get(i)?) {
                (0, b'>') => return Some(k.len() + i + 1),
                (0, q) => quote = q,
                (q, b) if q == b => quote = 0,
                _ => {}
            }
        }
        return None;
    }
    // Not known: up to the next `>`. (The parser reads the internal
    // subset again itself, and rejects what is not a declaration.)
    Some(memchr(b'>', markup)? + 1)
}

#[cfg(test)]
mod tests {
    //! The tokenizer against `quick-xml`'s reader over a byte slice, with
    //! the parser's settings: the same pieces, positions and errors.
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use proptest::prelude::*;
    use quick_xml::events::Event as Raw;

    use std::io::{self, BufRead, Read};

    use super::{Stream, Token, Tokenizer};

    /// Each piece as text, with the position after it, up to the end or
    /// the first error (as its message).
    fn ours(input: &[u8]) -> Vec<String> {
        let mut t = Tokenizer::new(input);
        let mut out = Vec::new();
        loop {
            match t.next() {
                Ok(Token::Eof) => {
                    out.push(format!("Eof @{}", t.position()));
                    return out;
                }
                Ok(token) => out.push(format!("{token:?} @{}", t.position())),
                Err(e) => {
                    out.push(format!("error: {}", quick_xml::Error::from(e)));
                    return out;
                }
            }
        }
    }

    fn reference(input: &[u8]) -> Vec<String> {
        let mut r = quick_xml::Reader::from_reader(input);
        let c = r.config_mut();
        c.check_end_names = false;
        c.allow_unmatched_ends = true;
        c.check_comments = false;
        c.expand_empty_elements = false;
        c.trim_text(false);
        let mut out = Vec::new();
        loop {
            match r.read_event() {
                Ok(Raw::Eof) => {
                    out.push(format!("Eof @{}", r.buffer_position()));
                    return out;
                }
                Ok(raw) => out.push(format!(
                    "{:?} @{}",
                    crate::parser::token(&raw),
                    r.buffer_position()
                )),
                Err(e) => {
                    out.push(format!("error: {e}"));
                    return out;
                }
            }
        }
    }

    /// Gives its bytes in reads of the sizes in `sizes`, over and over,
    /// then `end`: the end, or an error.
    struct Pieces<'a> {
        bytes: &'a [u8],
        sizes: Vec<usize>,
        at: usize,
        end: Option<io::ErrorKind>,
    }

    impl Read for Pieces<'_> {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    impl BufRead for Pieces<'_> {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            if let (true, Some(kind)) = (self.bytes.is_empty(), self.end) {
                return Err(kind.into());
            }
            let n = self.sizes[self.at % self.sizes.len()].min(self.bytes.len());
            Ok(&self.bytes[..n])
        }

        fn consume(&mut self, n: usize) {
            self.bytes = &self.bytes[n..];
            self.at += 1;
        }
    }

    /// As [`ours`], for the document read as a stream.
    fn streamed(input: &[u8], sizes: Vec<usize>, end: Option<io::ErrorKind>) -> Vec<String> {
        let mut t = Stream::new(Some(Box::new(Pieces {
            bytes: input,
            sizes,
            at: 0,
            end,
        })));
        let mut window = String::new();
        let mut out = Vec::new();
        loop {
            match t.next(&window) {
                Some(Ok((Token::Eof, _))) => {
                    out.push(format!("Eof @{}", t.position()));
                    return out;
                }
                Some(Ok((token, _))) => out.push(format!("{token:?} @{}", t.position())),
                Some(Err(e)) => {
                    out.push(format!("error: {}", quick_xml::Error::from(e)));
                    return out;
                }
                None => {
                    if let Err(e) = t.fill(&mut window) {
                        out.push(format!("error: {e}"));
                        return out;
                    }
                }
            }
        }
    }

    /// A stream gives what the document in memory gives, however it is cut
    /// into reads.
    fn same_streamed(input: &[u8], sizes: &[usize]) {
        assert_eq!(
            streamed(input, sizes.to_vec(), None),
            ours(input),
            "input: {:?}, reads: {sizes:?}",
            String::from_utf8_lossy(input)
        );
    }

    #[test]
    fn a_read_error_comes_after_the_pieces_before_it() {
        let end = io::ErrorKind::TimedOut;
        for size in [1, 2, 100] {
            let got = streamed(b"<a>text</a>more", vec![size], Some(end));
            let error = format!("error: {}", quick_xml::Error::from(io::Error::from(end)));
            assert_eq!(got[..3], ours(b"<a>text</a>more")[..3], "{size}");
            assert_eq!(got[3..], [error], "{size}");
        }
    }

    #[test]
    fn long_pieces_cross_reads() {
        let long = "é>-".repeat(200_000);
        let doc = format!("<a b='{long}'>{long}<!--{long}--><![CDATA[{long}]]></a>");
        for sizes in [vec![8 << 10], vec![64 << 10], vec![65_537, 3]] {
            assert!(streamed(doc.as_bytes(), sizes, None) == ours(doc.as_bytes()));
        }
        // Bytes that are not UTF-8 far into a long piece, closed or not.
        for tail in [&b"\xFF--></a>"[..], b"\xFF", b"\xC3"] {
            let mut doc = format!("<a><!--{long}").into_bytes();
            doc.extend_from_slice(tail);
            assert!(streamed(&doc, vec![64 << 10], None) == ours(&doc));
        }
    }

    #[test]
    fn an_error_does_not_wait_for_the_end_of_the_stream() {
        // The stream fails if it is read on.
        for doc in ["<a>x & y<", "<a><!x", "<a><?>", "<a>&b<"] {
            let doc = format!("{doc}{}", " ".repeat(200));
            let got = streamed(doc.as_bytes(), vec![100], Some(io::ErrorKind::TimedOut));
            assert_eq!(got.last(), ours(doc.as_bytes()).last(), "{doc}");
        }
    }

    #[test]
    fn an_end_tag_is_read_by_its_name() {
        let mut t = Tokenizer::new(b"<a>x</a></ab></a >");
        t.next().unwrap();
        assert!(!t.end_tag("a"));
        t.next().unwrap();
        assert!(!t.end_tag("ab"));
        assert!(t.end_tag("a"));
        assert_eq!(t.position(), 8);
        assert!(!t.end_tag("a"));
        assert_eq!(t.next(), Ok(Token::End("ab")));
        assert!(!t.end_tag("a"));
        assert_eq!(t.next(), Ok(Token::End("a")));
    }

    fn same(input: &[u8]) {
        // The parser takes a byte order mark off before tokenizing, and
        // rejects a second one (which the reader would drop as well).
        let input = input.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(input);
        if input.starts_with(b"\xEF\xBB\xBF") {
            return;
        }
        assert_eq!(
            ours(input),
            reference(input),
            "input: {:?}",
            String::from_utf8_lossy(input)
        );
        if input.len() < 1 << 10 {
            same_streamed(input, &[1]);
        }
        same_streamed(input, &[7, 64, 1]);
    }

    #[test]
    fn known_documents() {
        for doc in [
            "",
            "text",
            "<a/>",
            "<a b='1' c=\"2>\">x&amp;y&#10;z</a>",
            "<?xml version='1.0'?><!DOCTYPE a [<!ENTITY e '<b>]>'><!-- ] --><?p ]?>]><a>&e;</a>",
            "<!DOCTYPE a PUBLIC '-//x//[>' \"y>\"><a/>",
            "<!doctype a><a/>",
            "<!DOCTYPE>",
            "<!DOCTYPE    >",
            "<![CDATA[x]]y]]><!---->",
            "<!-->--><!-x-->",
            "<![cdata[x]]>",
            "<?xml?><?xml-stylesheet x?><??><?>",
            "</a  ><  /a></ >",
            "<a/ ><a / /><>",
            "<a b='>",
            "<a b=\">",
            "<a",
            "<",
            "<!",
            "<!x>",
            "&",
            "a&b",
            "a&b<c>",
            "a&b&c;",
            "&;",
            "x\u{e9}\u{ffff}<\u{e9}/>",
            "<!DOCTYPE a [<!ELEMENT a (#PCDATA)><!ATTLIST a b CDATA '>'><!NOTATION n SYSTEM '>'>]><a/>",
            "<!DOCTYPE a [<!x>]><a/>",
            "<!DOCTYPE a [<!x]>",
            "<!DOCTYPE a [<?p?>]>",
            "<!DOCTYPE a [<?>?>]>",
            "<!DOCTYPE a [<!-->-->]>",
        ] {
            same(doc.as_bytes());
        }
        for doc in [
            &b"a\xFFb<c/>"[..],
            b"<a\xC3>",
            b"<a>\xE2\x82</a>",
            b"&\xFF;",
            b"<!--\xFF-->",
            b"<!--\xFF",
            b"\xFF\xFE<\x00a\x00/\x00>\x00",
        ] {
            same(doc);
        }
    }

    /// Every file of the XML conformance suite, when it is there.
    #[test]
    fn conformance_suite_files() {
        let dir = std::env::var_os("URDR_XMLCONF_DIR").map_or_else(
            || std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xmlconf"),
            std::path::PathBuf::from,
        );
        let mut stack = vec![dir];
        let mut files = 0;
        while let Some(d) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    same(&bytes);
                    files += 1;
                }
            }
        }
        println!("{files} files compared");
    }

    /// Pieces that markup is made of, so that random documents are mostly
    /// markup, often almost right.
    const PIECES: &[&[u8]] = &[
        b"<",
        b">",
        b"/",
        b"/>",
        b"</",
        b"!",
        b"?",
        b"[",
        b"]",
        b"-",
        b"--",
        b"&",
        b";",
        b"'",
        b"\"",
        b"=",
        b"a",
        b"b:c",
        b" ",
        b"\n",
        b"\r",
        b"\t",
        b"<!DOCTYPE",
        b"<!doctype",
        b"<![CDATA[",
        b"]]>",
        b"<!--",
        b"-->",
        b"<?xml",
        b"?>",
        b"<!ENTITY",
        b"<!ELEMENT",
        b"<!ATTLIST",
        b"<!NOTATION",
        b"<?",
        b"\xC3\xA9",
        b"\xEF\xBF\xBF",
        b"\xFF",
        b"\xC3",
        b"&amp;",
        b"&#10;",
        b"<a>",
        b"</a>",
        b"<a b='c'>",
        b"<a/>",
    ];

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(20_000))]

        #[test]
        fn random_documents(picks in proptest::collection::vec(0..PIECES.len(), 0..40)) {
            let doc: Vec<u8> = picks.iter().flat_map(|&i| PIECES[i].iter().copied()).collect();
            same(&doc);
        }

        #[test]
        fn random_reads(
            picks in proptest::collection::vec(0..PIECES.len(), 0..40),
            sizes in proptest::collection::vec(1usize..12, 1..6),
        ) {
            let doc: Vec<u8> = picks.iter().flat_map(|&i| PIECES[i].iter().copied()).collect();
            same_streamed(&doc, &sizes);
        }

        #[test]
        fn random_bytes(doc in proptest::collection::vec(any::<u8>(), 0..64)) {
            same(&doc);
        }
    }
}
