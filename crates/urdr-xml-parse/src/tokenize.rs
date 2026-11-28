//! The tokenizer for UTF-8 text held in memory: cuts a document into
//! markup and text without copying anything.
//!
//! It finds where each piece of the document starts and ends, as
//! `quick-xml` does, and gives exactly the pieces, positions and errors
//! that `quick-xml`'s reader over a byte slice gives with the parser's
//! settings (see `quick` in `parser.rs`): no end-name checks, no comment
//! checks, empty-element tags kept as they are, text not trimmed.
//! Everything else (names, characters, attributes, references) is
//! checked by the parser, as for a stream. `tests/tokenize.rs` holds the
//! two tokenizers to the same pieces over the conformance suite, the
//! benchmark documents and random documents.
//!
//! Two things make it cheaper than the reader it stands in for. The text
//! is checked for UTF-8 once, in one pass over the whole document, where
//! the reader checks every piece on its own; a piece that reaches past
//! the first byte that is not UTF-8 gives the reader's error, in the same
//! place. And the markup is found with `memchr`, which looks at many
//! bytes at a time (SIMD), from safe code.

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
        }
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
            None => Err(SyntaxError::UnclosedTag.into()),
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
            _ => return Err(SyntaxError::InvalidBangMarkup.into()),
        };
        let Some(i) = end else {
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

    use super::{Token, Tokenizer};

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
        fn random_bytes(doc in proptest::collection::vec(any::<u8>(), 0..64)) {
            same(&doc);
        }
    }
}
