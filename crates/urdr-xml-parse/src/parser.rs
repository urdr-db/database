//! The pull parser: drives `quick-xml` over the document and over each
//! entity's replacement text, and checks what `quick-xml` leaves out.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, BufRead, Cursor, Read};
use std::rc::Rc;

use quick_xml::Reader;
use quick_xml::events::Event as Raw;

use crate::chars::{
    is_name, is_name_start, is_ncname, is_referable, is_restricted, is_space, normalize_line_ends,
};
use crate::dtd::{ContentKind, Dtd, DtdReader, Lookup, char_reference, collapse};
use crate::encoding::{self, Detected};
use crate::error::{ErrorKind, Result, XmlError, limit, ns, wf};
use crate::tokenize::{Token, Tokenizer};
use crate::{
    AttributeRef, AttributeType, Budget, Event, Handler, NameRef, NamespaceRef, ParseOptions,
    StartTag, check_pi, parse_declaration,
};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

/// Copies the bytes the tokenizer consumes, so the parser can see a
/// construct exactly as written (`quick-xml` normalizes `<!DOCTYPE`).
/// Only a document type declaration is read back, so the copying stops
/// (`seen` is `None`) once the root element has started.
struct Tap<R> {
    inner: R,
    seen: Seen,
}

/// The bytes a [`Tap`] has copied since the parser last cleared them.
type Seen = Rc<RefCell<Option<Vec<u8>>>>;

impl<R: BufRead> Read for Tap<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.consume(n);
        Ok(n)
    }
}

impl<R: BufRead> BufRead for Tap<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amt: usize) {
        if let Some(seen) = self.seen.borrow_mut().as_mut()
            && let Ok(buf) = self.inner.fill_buf()
        {
            let n = amt.min(buf.len());
            seen.extend_from_slice(&buf[..n]);
        }
        self.inner.consume(amt);
    }
}

/// Normalizes XML 1.1 line ends in UTF-8 input before the tokenizer sees
/// it, so that NEL (U+0085) and LS (U+2028) count as line ends everywhere,
/// in tags too (XML 1.1, section 2.11): `\r\n`, `\r` NEL, lone `\r`, NEL
/// and LS all become `\n`.
struct LineEnds11<R> {
    inner: R,
    /// Translated bytes not yet read, from `pos`.
    ready: Vec<u8>,
    pos: usize,
    /// The start of a NEL or LS split across two reads.
    carry: Vec<u8>,
}

impl<R: BufRead> LineEnds11<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            ready: Vec::new(),
            pos: 0,
            carry: Vec::new(),
        }
    }

    /// Translates `bytes` into `ready`, keeping an incomplete NEL or LS at
    /// the end in `carry`.
    fn translate(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            let rest = &bytes[i..];
            match rest {
                [0xC2] | [0xE2] | [0xE2, 0x80] | [b'\r'] | [b'\r', 0xC2] => {
                    self.carry.extend_from_slice(rest);
                    return;
                }
                [b'\r', b'\n', ..] | [b'\r', 0xC2, 0x85, ..] => {
                    self.ready.push(b'\n');
                    i += if rest[1] == b'\n' { 2 } else { 3 };
                }
                [b'\r', ..] => {
                    self.ready.push(b'\n');
                    i += 1;
                }
                [0xC2, 0x85, ..] => {
                    self.ready.push(b'\n');
                    i += 2;
                }
                [0xE2, 0x80, 0xA8, ..] => {
                    self.ready.push(b'\n');
                    i += 3;
                }
                [b, ..] => {
                    self.ready.push(*b);
                    i += 1;
                }
                [] => return,
            }
        }
    }
}

impl<R: BufRead> Read for LineEnds11<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.ready.len() {
            self.ready.clear();
            self.pos = 0;
            let chunk = self.inner.fill_buf()?;
            if chunk.is_empty() {
                if self.carry.is_empty() {
                    return Ok(0);
                }
                self.ready.append(&mut self.carry);
                break;
            }
            let mut bytes = std::mem::take(&mut self.carry);
            bytes.extend_from_slice(chunk);
            let n = chunk.len();
            self.inner.consume(n);
            self.translate(&bytes);
        }
        let n = (self.ready.len() - self.pos).min(buf.len());
        buf[..n].copy_from_slice(&self.ready[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Whether `start`, the first bytes of a document, is an XML declaration
/// with `version="1.1"`.
fn declares_xml11(start: &[u8]) -> bool {
    let Some(rest) = start.strip_prefix(b"<?xml") else {
        return false;
    };
    let text = String::from_utf8_lossy(&rest[..rest.len().min(64)]);
    let Some(rest) = text.trim_start_matches(is_space).strip_prefix("version") else {
        return false;
    };
    let Some(rest) = rest.trim_start_matches(is_space).strip_prefix('=') else {
        return false;
    };
    let rest = rest.trim_start_matches(is_space);
    rest.starts_with("\"1.1\"") || rest.starts_with("'1.1'")
}

/// What a frame reads its entity from.
enum Source<'a> {
    /// A stream: each event is copied into the frame's buffer.
    Stream(Reader<Box<dyn BufRead + 'a>>),
    /// UTF-8 text held in memory ([`Parser::from_bytes`]), cut by our own
    /// tokenizer: tokens borrow from it, and `input` is what the
    /// tokenizer was given, to read a construct back as written.
    Bytes {
        reader: Tokenizer<'a>,
        input: &'a [u8],
    },
}

impl Source<'_> {
    fn position(&self) -> u64 {
        match self {
            Self::Stream(reader) => reader.buffer_position(),
            Self::Bytes { reader, .. } => reader.position() as u64,
        }
    }
}

/// The piece `quick-xml` read, as a [`Token`]: the same text.
pub(crate) fn token<'e>(raw: &'e Raw<'_>) -> Token<'e> {
    match raw {
        Raw::Decl(d) => Token::Decl(d),
        Raw::DocType(d) => Token::DocType(d),
        Raw::Start(s) => Token::Start(s),
        Raw::Empty(s) => Token::Empty(s),
        Raw::End(e) => Token::End(e),
        Raw::Text(t) => Token::Text(t),
        Raw::CData(c) => Token::CData(c),
        Raw::Comment(c) => Token::Comment(c),
        Raw::PI(p) => Token::Pi(p),
        Raw::GeneralRef(r) => Token::Ref(r),
        Raw::Eof => Token::Eof,
    }
}

struct Frame<'a> {
    source: Source<'a>,
    /// Holds the event being read from a stream.
    buf: Vec<u8>,
    /// The entity's name; `None` for the document entity.
    entity: Option<String>,
    /// Open elements when the entity started; its content must close
    /// exactly the elements it opens.
    start_depth: usize,
    /// The location the entity was loaded from.
    base: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nothing read yet; an XML declaration may come.
    Start,
    /// Before the root element.
    Prolog,
    /// Inside the root element.
    Root,
    /// After the root element.
    Epilog,
    Done,
}

/// An open element. Its name, as written, is kept in [`Parser::names`]
/// from `at` on, so that an element costs no allocation of its own.
struct Open {
    /// Where the name starts in [`Parser::names`].
    at: usize,
    /// The length of the prefix, when the name has one (with namespace
    /// processing only).
    prefix: Option<usize>,
    /// The element's namespace.
    uri: Uri,
    ns_mark: usize,
    /// What the DTD lets the content be.
    content: ContentKind,
}

/// Where the namespace URI of a name is: none, the `xml` namespace, or
/// the URI of one of [`Parser::bindings`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Uri {
    None,
    Xml,
    Bound(usize),
}

/// In-scope namespace bindings, innermost last; `None` prefix is the
/// default namespace, `None` URI undeclares.
type Bindings = Vec<(Option<String>, Option<String>)>;

impl Uri {
    fn get(self, bindings: &Bindings) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Xml => Some(XML_NS),
            Self::Bound(i) => bindings.get(i).and_then(|(_, u)| u.as_deref()),
        }
    }
}

impl Open {
    /// The element's name as its start tag wrote it.
    fn lexical<'n>(&self, names: &'n str) -> &'n str {
        names.get(self.at..).unwrap_or_default()
    }

    /// The element's expanded name.
    fn name<'n>(&self, names: &'n str, bindings: &'n Bindings) -> NameRef<'n> {
        let lexical = self.lexical(names);
        let (prefix, local) = match self.prefix {
            Some(n) => (lexical.get(..n), lexical.get(n + 1..).unwrap_or_default()),
            None => (None, lexical),
        };
        NameRef {
            prefix,
            local,
            uri: self.uri.get(bindings),
        }
    }
}

/// A pull parser over one document. Call [`Parser::next_event`] until it
/// returns `None`.
pub struct Parser<'a> {
    options: ParseOptions<'a>,
    frames: Vec<Frame<'a>>,
    tap: Seen,
    detected: Detected,
    encoding: &'static str,
    dtd: Dtd,
    budget: Budget,
    state: State,
    doctype_seen: bool,
    standalone: bool,
    elements: Vec<Open>,
    /// The names of the open elements as written, one after the other
    /// (see [`Open`]).
    names: String,
    /// Room for the vectors of the next start tag.
    pools: Pools,
    /// In-scope namespace bindings, innermost last; `None` prefix is the
    /// default namespace, `None` URI undeclares.
    bindings: Bindings,
    queue: VecDeque<Event>,
    /// The document declares XML 1.1 and [`ParseOptions::xml11`] is set.
    xml11: bool,
    /// Set for a parser that reads one part of a document
    /// ([`Parser::part`]).
    part: Option<Box<Part>>,
    /// Where the piece being read starts and ends in the text of the
    /// document entity, when that text is held in memory.
    piece: (usize, usize),
}

/// What a parser of one part of a document ([`Parser::part`]) keeps
/// beside what every parser keeps.
#[derive(Debug, Default)]
struct Part {
    /// The state the parser was in when the text it was given ended, if
    /// it has.
    paused: Option<State>,
    /// Where the text being read starts in the document; `None` while
    /// the parser is given the start tags of the open elements again.
    at: Option<usize>,
    /// How many of the elements that were open where the part begins are
    /// still open.
    outer: usize,
    /// The start tags the part has read and not closed, outermost first:
    /// where each begins and ends in the document.
    opened: Vec<(usize, usize)>,
}

impl std::fmt::Debug for Parser<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parser")
            .field("state", &self.state)
            .field("depth", &self.elements.len())
            .finish_non_exhaustive()
    }
}

/// Where the parser puts what it reads: its own queue of events, which
/// [`Parser::next_event`] hands out, or a [`Handler`] ([`Parser::read`]).
trait Sink {
    /// Character data, which may be one piece of a longer text.
    fn text(&mut self, text: Cow<'_, str>) -> Result<()>;
    /// A start tag.
    fn start(&mut self, start: &StartTag<'_>) -> Result<()>;
    /// An end tag, or the end of an empty-element tag.
    fn end(&mut self, name: NameRef<'_>) -> Result<()>;
    /// Any other event. With [`Event::StartEntity`], `location` is where
    /// the entity was loaded from, when it is an external one.
    fn other(&mut self, event: Event, location: Option<&str>) -> Result<()>;
}

/// The parser's queue of events.
struct Queued<'q>(&'q mut VecDeque<Event>);

impl Sink for Queued<'_> {
    fn text(&mut self, text: Cow<'_, str>) -> Result<()> {
        self.0.push_back(Event::Text(text.into_owned()));
        Ok(())
    }

    fn start(&mut self, start: &StartTag<'_>) -> Result<()> {
        self.0
            .push_back(Event::StartElement(start.to_start_element()));
        Ok(())
    }

    fn end(&mut self, name: NameRef<'_>) -> Result<()> {
        self.0.push_back(Event::EndElement(name.to_qname()));
        Ok(())
    }

    fn other(&mut self, event: Event, _location: Option<&str>) -> Result<()> {
        self.0.push_back(event);
        Ok(())
    }
}

/// A [`Handler`], which looks at text and names where they are.
struct Direct<'h, H>(&'h mut H);

impl<H: Handler> Sink for Direct<'_, H> {
    fn text(&mut self, text: Cow<'_, str>) -> Result<()> {
        self.0.text(&text)
    }

    fn start(&mut self, start: &StartTag<'_>) -> Result<()> {
        self.0.start_element(start)
    }

    fn end(&mut self, name: NameRef<'_>) -> Result<()> {
        self.0.end_element(&name)
    }

    fn other(&mut self, event: Event, location: Option<&str>) -> Result<()> {
        self.0.event(event, location)
    }
}

fn quick<R>(reader: R) -> Reader<R> {
    let mut r = Reader::from_reader(reader);
    let c = r.config_mut();
    c.check_end_names = false;
    c.allow_unmatched_ends = true;
    c.check_comments = false;
    c.expand_empty_elements = false;
    c.trim_text(false);
    r
}

/// Whether `s` is text of an XML 1.0 document that needs no look at its
/// characters: it has no C0 control but tab and line feed (so no carriage
/// return to normalize), no byte 0xEF, which starts U+FFFE and U+FFFF,
/// and no `]`, which could start `]]>`.
///
/// The test is written without a branch for each byte, so that it is done
/// many bytes at a time.
fn is_plain_text(s: &str) -> bool {
    let attention = |b: u8| ((b < 0x20) & (b != b'\t') & (b != b'\n')) | (b == 0xEF) | (b == b']');
    !s.bytes().fold(false, |any, b| any | attention(b))
}

/// Checks the characters of text. In an XML 1.1 document text may hold C0
/// controls from character references, but its restricted characters
/// cannot be written literally (`literal`: the text is in the document
/// entity).
fn check_chars(s: &str, xml11: bool, literal: bool) -> Result<()> {
    // In XML 1.0 the characters that are not allowed are the C0 controls
    // other than tab and the line ends, which are single bytes, and U+FFFE
    // and U+FFFF, whose first byte is 0xEF: text without such a byte needs
    // no decoding.
    // The test is written without a branch for each byte, so that it is
    // done many bytes at a time.
    let suspect = |b: u8| ((b < 0x20) & (b != b'\t') & (b != b'\n') & (b != b'\r')) | (b == 0xEF);
    if !xml11 && !s.bytes().fold(false, |any, b| any | suspect(b)) {
        return Ok(());
    }
    // Printable ASCII, tab and line ends are allowed in both versions;
    // only from the first other byte on are the characters decoded and
    // tested. That byte starts a character, as every byte before it is
    // ASCII.
    let Some(from) = s
        .bytes()
        .position(|b| !matches!(b, 0x20..=0x7E | b'\t' | b'\n' | b'\r'))
    else {
        return Ok(());
    };
    match s[from..]
        .chars()
        .find(|c| !is_referable(*c, xml11) || (xml11 && literal && is_restricted(*c)))
    {
        Some(c) => Err(wf(format!(
            "character U+{:04X} is not allowed",
            u32::from(c)
        ))),
        None => Ok(()),
    }
}

fn convert(e: &quick_xml::Error) -> XmlError {
    match e {
        quick_xml::Error::Io(io) if io.kind() == io::ErrorKind::InvalidData => {
            crate::error::encoding(io.to_string())
        }
        quick_xml::Error::Io(io) => XmlError::new(ErrorKind::Io, io.to_string()),
        quick_xml::Error::Encoding(_) => crate::error::encoding("the input is not valid UTF-8"),
        other => wf(other.to_string()),
    }
}

impl<'a> Parser<'a> {
    /// Starts parsing `input`. Detects the encoding from a byte order mark
    /// or the XML declaration.
    ///
    /// # Errors
    /// [`ErrorKind::Encoding`] for an unsupported or unknown encoding,
    /// [`ErrorKind::Io`] if reading fails.
    pub fn new(
        input: impl Read + 'a,
        options: ParseOptions<'a>,
    ) -> std::result::Result<Self, XmlError> {
        let mut opened = encoding::open(Box::new(input))?;
        // `quick-xml` drops a byte order mark at the start of its input; a
        // second one after the real one is text before the root element.
        let start = opened
            .reader
            .fill_buf()
            .map_err(|e| XmlError::new(ErrorKind::Io, e.to_string()))?;
        if start.starts_with("\u{feff}".as_bytes()) {
            return Err(wf("text is not allowed outside the root element"));
        }
        let input: Box<dyn BufRead + 'a> = if options.xml11 && declares_xml11(start) {
            Box::new(io::BufReader::new(LineEnds11::new(opened.reader)))
        } else {
            opened.reader
        };
        let tap = Rc::new(RefCell::new(Some(Vec::new())));
        let reader: Box<dyn BufRead + 'a> = Box::new(Tap {
            inner: input,
            seen: Rc::clone(&tap),
        });
        Ok(Self::over(
            Source::Stream(quick(reader)),
            tap,
            opened.detected,
            opened.encoding,
            options,
        ))
    }

    /// Starts parsing a document held in memory. It reads what
    /// [`Parser::new`] reads from the same bytes, and gives the same
    /// events and errors; UTF-8 text (which most documents are) is read
    /// where it lies, without a copy of every tag and text on the way.
    ///
    /// # Errors
    /// As [`Parser::new`].
    pub fn from_bytes(
        input: &'a [u8],
        options: ParseOptions<'a>,
    ) -> std::result::Result<Self, XmlError> {
        let Some((detected, skip)) = encoding::utf8_in_place(input)? else {
            return Self::new(input, options);
        };
        let text = input.get(skip..).unwrap_or_default();
        if text.starts_with("\u{feff}".as_bytes()) {
            return Err(wf("text is not allowed outside the root element"));
        }
        // XML 1.1 line ends are translated before the tokenizer sees them,
        // which a stream does.
        if options.xml11 && declares_xml11(text) {
            return Self::new(input, options);
        }
        Ok(Self::over(
            Source::Bytes {
                reader: Tokenizer::new(text),
                input: text,
            },
            Rc::new(RefCell::new(None)),
            detected,
            "UTF-8",
            options,
        ))
    }

    fn over(
        source: Source<'a>,
        tap: Seen,
        detected: Detected,
        encoding: &'static str,
        options: ParseOptions<'a>,
    ) -> Self {
        Self {
            options,
            frames: vec![Frame {
                source,
                buf: Vec::new(),
                entity: None,
                start_depth: 0,
                base: options.base_uri.map(str::to_owned),
            }],
            tap,
            detected,
            encoding,
            dtd: Dtd::default(),
            budget: Budget::new(options.limits),
            state: State::Start,
            doctype_seen: false,
            standalone: false,
            elements: Vec::new(),
            names: String::new(),
            pools: Pools::default(),
            bindings: Vec::new(),
            queue: VecDeque::new(),
            xml11: false,
            part: None,
            piece: (0, 0),
        }
    }

    /// For a document held in memory that can be read where it lies as
    /// XML 1.0 in UTF-8: how its encoding was recognized, and its text
    /// after any byte order mark. `None` for a document that
    /// [`Parser::from_bytes`] decodes or translates first, and for one it
    /// refuses.
    pub(crate) fn in_place(
        input: &'a [u8],
        options: &ParseOptions<'_>,
    ) -> Option<(Detected, &'a [u8])> {
        let (detected, skip) = encoding::utf8_in_place(input).ok()??;
        let text = input.get(skip..)?;
        if text.starts_with("\u{feff}".as_bytes()) || (options.xml11 && declares_xml11(text)) {
            return None;
        }
        Some((detected, text))
    }

    /// Starts parsing one part of a document that is read in parts
    /// ([`crate::divide`]). With `first`, `text` is the start of the
    /// document. Without, it is the start tags of the elements that are
    /// open where the part begins, one after the other, which put the
    /// parser where a parser of the whole document is at that place. The
    /// end of `text` is not the end of the document: [`Parser::read`]
    /// answers `false` there whatever is open, and
    /// [`Parser::continue_with`] gives the parser the text that follows.
    pub(crate) fn part(
        text: &'a [u8],
        first: bool,
        detected: Detected,
        options: ParseOptions<'a>,
    ) -> Self {
        let mut parser = Self::over(
            Source::Bytes {
                reader: Tokenizer::new(text),
                input: text,
            },
            Rc::new(RefCell::new(None)),
            detected,
            "UTF-8",
            options,
        );
        parser.part = Some(Box::new(Part {
            at: first.then_some(0),
            ..Part::default()
        }));
        parser
    }

    /// Gives a parser of a part ([`Parser::part`]) that has read its text
    /// to the end the text that follows, which starts at `at` in the
    /// document. Any other parser is left as it is.
    pub(crate) fn continue_with(&mut self, text: &'a [u8], at: usize) {
        let depth = self.elements.len();
        if let (Some(part), [frame]) = (&mut self.part, self.frames.as_mut_slice())
            && let Some(state) = part.paused.take()
        {
            frame.source = Source::Bytes {
                reader: Tokenizer::new(text),
                input: text,
            };
            self.state = state;
            part.at = Some(at);
            part.outer = depth;
            part.opened.clear();
        }
    }

    /// For a parser of a part ([`Parser::part`]): how many of the
    /// elements that were open where its part begins are still open, and
    /// the start tags the part itself has read and not closed, outermost
    /// first, each by where it begins and ends in the document.
    pub(crate) fn left_open(&self) -> Option<(usize, &[(usize, usize)])> {
        let part = self.part.as_ref()?;
        Some((part.outer, &part.opened))
    }

    /// The next event, or `None` at the end of the document.
    ///
    /// # Errors
    /// The first well-formedness, namespace, encoding or limit error. After
    /// an error the parser should not be used further.
    pub fn next_event(&mut self) -> std::result::Result<Option<Event>, XmlError> {
        loop {
            // Adjacent text (split by character references or by the
            // reader) is delivered as one event.
            let complete = match (self.queue.front(), self.queue.back()) {
                (Some(Event::Text(_)), Some(Event::Text(_))) => self.state == State::Done,
                (Some(_), _) => true,
                (None, _) => false,
            };
            if complete {
                let first = self.queue.pop_front();
                if let Some(Event::Text(mut text)) = first {
                    while let Some(Event::Text(next)) = self.queue.front() {
                        text.push_str(next);
                        self.queue.pop_front();
                    }
                    return Ok(Some(Event::Text(text)));
                }
                return Ok(first);
            }
            if self.state == State::Done {
                return Ok(None);
            }
            let offset = self.offset();
            self.budget.input = offset;
            // The queue is taken out while the step fills it.
            let mut queue = std::mem::take(&mut self.queue);
            let done = self.step(&mut Queued(&mut queue));
            self.queue = queue;
            done.map_err(|e| e.at(offset))?;
        }
    }

    /// Reads the next piece of the document and hands what it holds to
    /// `handler`: usually one event, sometimes none or two. Returns
    /// `false` at the end of the document, when nothing was read.
    ///
    /// This reads what [`Parser::next_event`] reads, without making an
    /// owned [`Event`] of every text and tag; see [`Handler`] for the
    /// differences. A document is read with one of the two, not with
    /// both in turn.
    ///
    /// # Errors
    /// As [`Parser::next_event`], and any error `handler` returns.
    pub fn read<H: Handler>(&mut self, handler: &mut H) -> std::result::Result<bool, XmlError> {
        if self.state == State::Done {
            return Ok(false);
        }
        let offset = self.offset();
        self.budget.input = offset;
        self.step(&mut Direct(handler)).map_err(|e| e.at(offset))?;
        Ok(true)
    }

    /// The declarations of the document's DTD, once its document type
    /// declaration has been read; `None` for a document without one.
    #[must_use]
    pub fn document_type(&self) -> Option<&crate::doctype::DocumentType> {
        self.doctype_seen.then_some(&self.dtd.model)
    }

    /// The unparsed entities the document's DTD declares, by name, each
    /// by its first declaration; empty for a document without a DTD. A
    /// relative system identifier is resolved against the base URI of the
    /// entity that declares it.
    #[must_use]
    pub fn unparsed_entities(&self) -> Vec<crate::doctype::UnparsedEntity> {
        if self.doctype_seen {
            self.dtd.unparsed_entities()
        } else {
            Vec::new()
        }
    }

    /// Where the entity the parser is reading was loaded from: the
    /// location of the innermost external entity being expanded, `None`
    /// in the document entity and in an internal entity. Right after
    /// [`Parser::next_event`] returns [`Event::StartEntity`] this is the
    /// location of that entity, which is the base URI of the elements
    /// written in it (XML Base, section 4.2).
    #[must_use]
    pub fn entity_location(&self) -> Option<&str> {
        self.frames
            .last()
            .filter(|f| f.entity.is_some())
            .and_then(|f| f.base.as_deref())
    }

    /// How far the parser has read the document entity, in bytes. For UTF-8
    /// input this is an offset into the input after any byte order mark;
    /// for other encodings it counts the decoded text. Right
    /// after [`Parser::next_event`] returns a start tag that was not inside
    /// an entity's replacement text, this is the offset just past that tag,
    /// so a host can point at elements of the document, as the XSLT
    /// compiler does for stylesheet errors.
    #[must_use]
    pub fn position(&self) -> u64 {
        self.offset()
    }

    fn offset(&self) -> u64 {
        self.frames.first().map_or(0, |f| f.source.position())
    }

    fn step<S: Sink>(&mut self, sink: &mut S) -> Result<()> {
        let document = self.frames.len() == 1;
        if document && let Some(seen) = self.tap.borrow_mut().as_mut() {
            seen.clear();
        }
        let first = self.state == State::Start;
        let reading = self.frames.len().saturating_sub(1);
        let Some(frame) = self.frames.last_mut() else {
            self.state = State::Done;
            return Ok(());
        };
        // An event from a stream lies in the frame's buffer, which is
        // taken out for as long as the event is looked at; one from text
        // in memory lies in that text. `written` is the bytes of the
        // event as the text has them.
        let mut buf = std::mem::take(&mut frame.buf);
        buf.clear();
        let streamed;
        let (raw, written): (Token<'_>, Option<&'a [u8]>) = match &mut frame.source {
            Source::Stream(reader) => {
                streamed = reader.read_event_into(&mut buf).map_err(|e| convert(&e))?;
                (token(&streamed), None)
            }
            Source::Bytes { reader, input } => {
                let from = reader.position();
                let raw = reader
                    .next()
                    .map_err(|e| convert(&quick_xml::Error::from(e)))?;
                self.piece = (from, reader.position());
                (raw, input.get(from..reader.position()))
            }
        };
        if document && first && !matches!(raw, Token::Decl(_) | Token::Eof) {
            self.state = State::Prolog;
        }
        let done = match raw {
            Token::Eof => self.end_of_entity(sink),
            Token::Decl(d) => {
                if document && first {
                    self.state = State::Prolog;
                    self.declaration(d, sink)
                } else {
                    Err(wf(
                        "an XML declaration is only allowed at the start of the document",
                    ))
                }
            }
            Token::DocType(_) => {
                let seen = match written {
                    Some(written) => written.to_vec(),
                    None => self
                        .tap
                        .borrow_mut()
                        .as_mut()
                        .map(std::mem::take)
                        .unwrap_or_default(),
                };
                match String::from_utf8(seen) {
                    Ok(text) => self.doctype(&text, document, sink),
                    Err(_) => Err(crate::error::encoding("the input is not valid UTF-8")),
                }
            }
            Token::Start(s) => self.start(s, false, sink),
            Token::Empty(s) => self.start(s, true, sink),
            Token::End(e) => self.end(e, sink),
            Token::Text(t) => self.text(t, sink),
            Token::CData(c) => self.cdata(c, sink),
            Token::Comment(c) => self.comment(c, sink),
            Token::Pi(p) => self.instruction(p, sink),
            Token::Ref(r) => self.reference(r, sink),
        };
        // The frame that was read is still where it was, unless its
        // entity has ended.
        if let Some(frame) = self.frames.get_mut(reading) {
            frame.buf = buf;
        }
        done
    }

    fn cdata<S: Sink>(&mut self, text: &str, sink: &mut S) -> Result<()> {
        if self.elements.is_empty() {
            return Err(wf(
                "a CDATA section is only allowed inside the root element",
            ));
        }
        check_chars(text, self.xml11, self.frames.len() == 1)?;
        let text = self.newlines(text).into_owned();
        self.note_content("a CDATA section", |k| k != ContentKind::Other);
        sink.other(Event::CData(text), None)
    }

    fn comment<S: Sink>(&mut self, text: &str, sink: &mut S) -> Result<()> {
        check_chars(text, self.xml11, self.frames.len() == 1)?;
        if text.contains("--") || text.ends_with('-') {
            return Err(wf("'--' is not allowed in a comment"));
        }
        let text = self.newlines(text).into_owned();
        sink.other(Event::Comment(text), None)
    }

    fn instruction<S: Sink>(&mut self, text: &str, sink: &mut S) -> Result<()> {
        let (target, data) = check_pi(text)?;
        if self.options.namespaces && target.contains(':') {
            return Err(ns(format!(
                "the processing-instruction target '{target}' contains ':'"
            )));
        }
        sink.other(Event::ProcessingInstruction { target, data }, None)
    }

    fn declaration<S: Sink>(&mut self, body: &str, sink: &mut S) -> Result<()> {
        let decl = parse_declaration(body, false)?;
        if let Some(enc) = &decl.encoding {
            encoding::check_declared(enc, self.detected, self.encoding)?;
        } else if self.detected == Detected::AsciiCompatible && self.encoding != "UTF-8" {
            return Err(crate::error::encoding(
                "the encoding declaration is missing",
            ));
        }
        self.standalone = decl.standalone == Some(true);
        self.xml11 = self.options.xml11 && decl.version.as_deref() == Some("1.1");
        self.dtd.xml11 = self.xml11;
        sink.other(
            Event::XmlDeclaration {
                version: decl.version.unwrap_or_default(),
                encoding: decl.encoding,
                standalone: decl.standalone,
            },
            None,
        )
    }

    fn doctype<S: Sink>(&mut self, text: &str, document: bool, sink: &mut S) -> Result<()> {
        if !document || self.doctype_seen || !matches!(self.state, State::Prolog) {
            return Err(wf(
                "a document type declaration is only allowed once, before the root element",
            ));
        }
        self.doctype_seen = true;
        let text = normalize_line_ends(text, self.xml11);
        let base = self.frames.first().and_then(|f| f.base.clone());
        let mut reader = DtdReader::new(
            &mut self.dtd,
            self.options.resolver,
            &self.options.limits,
            &mut self.budget,
            self.standalone,
            self.options.namespaces,
        );
        let doctype = reader.doctype(&text, base.as_deref())?;
        if let Some(system_id) = &doctype.system_id {
            reader.dtd.has_external_or_pe = true;
            if let Some(resolver) = self.options.resolver {
                let (subset, location) = crate::load_external(
                    resolver,
                    doctype.public_id.as_deref(),
                    system_id,
                    base.as_deref(),
                    self.xml11,
                )?;
                reader.external_subset(&subset, Some(location))?;
            }
        }
        let model = &mut self.dtd.model;
        model.name.clone_from(&doctype.name);
        model.public_id.clone_from(&doctype.public_id);
        model.system_id.clone_from(&doctype.system_id);
        model.standalone = self.standalone;
        model.namespaces = self.options.namespaces;
        model.complete =
            !self.dtd.skipping && (doctype.system_id.is_none() || self.options.resolver.is_some());
        sink.other(
            Event::Doctype {
                name: doctype.name,
                public_id: doctype.public_id,
                system_id: doctype.system_id,
                internal_subset: doctype.internal_subset,
            },
            None,
        )
    }

    /// Line ends are normalized in the document entity only; entity
    /// replacement text was normalized when it was read, and may hold a
    /// `\r` from a character reference.
    fn newlines<'s>(&self, s: &'s str) -> std::borrow::Cow<'s, str> {
        if self.frames.len() == 1 {
            normalize_line_ends(s, self.xml11)
        } else {
            s.into()
        }
    }

    fn text<S: Sink>(&mut self, raw: &str, sink: &mut S) -> Result<()> {
        // Most text of an XML 1.0 document has no byte that any of the
        // checks below looks for, which one pass over it shows.
        if !self.xml11 && is_plain_text(raw) {
            if self.elements.is_empty() {
                if raw.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n')) {
                    return Ok(());
                }
                return Err(wf("text is not allowed outside the root element"));
            }
            return sink.text(Cow::Borrowed(raw));
        }
        check_chars(raw, self.xml11, self.frames.len() == 1)?;
        if self.elements.is_empty() {
            if raw.chars().all(is_space) {
                return Ok(());
            }
            return Err(wf("text is not allowed outside the root element"));
        }
        // Looking for a byte first spares most text the search.
        if raw.as_bytes().contains(&b']') && raw.contains("]]>") {
            return Err(wf("']]>' is not allowed in text"));
        }
        sink.text(self.newlines(raw))
    }

    /// Notes `what` as a validity problem when the DTD does not allow it
    /// in the content of the open element (`bad` says for which kinds of
    /// content). A tree cannot show these: CDATA sections, references and
    /// entity boundaries are gone from it.
    fn note_content(&mut self, what: &str, bad: impl Fn(ContentKind) -> bool) {
        let Some(open) = self.elements.last() else {
            return;
        };
        if bad(open.content) {
            let why = if open.content == ContentKind::Empty {
                "declared EMPTY"
            } else {
                "declared with element content"
            };
            let message = format!("'{}' is {why} but holds {what}", open.lexical(&self.names));
            self.dtd.model.problems.push(message);
        }
    }

    fn reference<S: Sink>(&mut self, name: &str, sink: &mut S) -> Result<()> {
        if self.elements.is_empty() {
            return Err(wf("a reference is not allowed outside the root element"));
        }
        if let Some(num) = name.strip_prefix('#') {
            let c = char_reference(num, self.xml11)?;
            let space = matches!(c, ' ' | '\t' | '\n' | '\r');
            self.note_content("a character reference", |k| {
                k == ContentKind::Empty || (k == ContentKind::Elements && space)
            });
            return sink.text(Cow::Borrowed(c.encode_utf8(&mut [0; 4])));
        }
        if !is_name(name) {
            return Err(wf(format!("'&{name};' is not a valid reference")));
        }
        self.note_content("an entity reference", |k| k == ContentKind::Empty);
        let text = match self.dtd.lookup(name, self.standalone)? {
            Lookup::Predefined(c) => {
                return sink.text(Cow::Borrowed(c.encode_utf8(&mut [0; 4])));
            }
            Lookup::Internal(text) => (text.to_owned(), None),
            Lookup::External {
                public_id,
                system_id,
                base,
            } => match self.options.resolver {
                Some(resolver) => {
                    let (text, location) =
                        crate::load_external(resolver, public_id, system_id, base, self.xml11)?;
                    (text, Some(location))
                }
                None => {
                    return sink.other(Event::SkippedEntity(name.to_owned()), None);
                }
            },
            Lookup::Unparsed => {
                return Err(wf(format!(
                    "the unparsed entity '{name}' cannot be referenced in content"
                )));
            }
            Lookup::Skipped => {
                if !self.dtd.skipping {
                    self.dtd
                        .model
                        .problems
                        .push(format!("the entity '{name}' is not declared"));
                }
                return sink.other(Event::SkippedEntity(name.to_owned()), None);
            }
        };
        if self
            .frames
            .iter()
            .any(|f| f.entity.as_deref() == Some(name))
        {
            return Err(wf(format!("the entity '{name}' refers to itself")));
        }
        self.budget
            .expand(text.0.len(), self.frames.len(), self.frames.len() > 1)?;
        sink.other(Event::StartEntity(name.to_owned()), text.1.as_deref())?;
        // `quick-xml` would drop a leading U+FEFF, which here is content.
        let mut body = text.0;
        if body.starts_with('\u{feff}') {
            body.drain(..'\u{feff}'.len_utf8());
            sink.text(Cow::Borrowed("\u{feff}"))?;
        }
        let reader: Box<dyn BufRead + 'a> = Box::new(Cursor::new(body.into_bytes()));
        self.frames.push(Frame {
            source: Source::Stream(quick(reader)),
            buf: Vec::new(),
            entity: Some(name.to_owned()),
            start_depth: self.elements.len(),
            base: text.1,
        });
        Ok(())
    }

    fn end_of_entity<S: Sink>(&mut self, sink: &mut S) -> Result<()> {
        if self.frames.len() > 1 {
            let Some(frame) = self.frames.pop() else {
                return Ok(());
            };
            if self.elements.len() != frame.start_depth {
                return Err(wf(format!(
                    "the entity '{}' does not close the elements it opens",
                    frame.entity.unwrap_or_default()
                )));
            }
            return sink.other(Event::EndEntity(frame.entity.unwrap_or_default()), None);
        }
        // The text of a part ends where the document goes on.
        if let Some(part) = &mut self.part {
            part.paused = Some(self.state);
            self.state = State::Done;
            return Ok(());
        }
        if !self.elements.is_empty() {
            return Err(wf(format!(
                "the element '{}' is not closed",
                self.elements[self.elements.len() - 1].lexical(&self.names)
            )));
        }
        if self.state != State::Epilog {
            return Err(wf("the document has no root element"));
        }
        self.state = State::Done;
        Ok(())
    }

    fn start<S: Sink>(&mut self, raw: &str, empty: bool, sink: &mut S) -> Result<()> {
        if self.elements.is_empty() && self.state == State::Epilog {
            return Err(wf("only one root element is allowed"));
        }
        if self.elements.len() >= self.options.limits.max_depth {
            return Err(limit("elements are nested too deeply"));
        }
        if self.state != State::Root {
            // No document type declaration can follow.
            *self.tap.borrow_mut() = None;
        }
        self.state = State::Root;
        // Most tags are a name alone, and need no vectors. The vectors of
        // the others keep their room from one tag to the next.
        let alone = raw.len() <= self.options.limits.max_name_length && is_name(raw);
        let mut raw_attrs = Vec::new();
        let name = if alone {
            raw
        } else {
            raw_attrs = recycle(std::mem::take(&mut self.pools.pairs));
            self.split_tag(raw, &mut raw_attrs)?
        };
        let some = !raw_attrs.is_empty() || self.dtd.attlists.contains_key(name);
        // The attributes as written, then the DTD's defaults. A value is
        // borrowed from the tag unless normalizing it changes it.
        let mut attributes: Vec<Written<'_>> = if some {
            recycle(std::mem::take(&mut self.pools.written))
        } else {
            Vec::new()
        };
        for &(attr, value) in &raw_attrs {
            if attributes.iter().any(|a| a.name == attr) {
                return Err(wf(format!("the attribute '{attr}' appears twice")));
            }
            check_chars(value, self.xml11, self.frames.len() == 1)?;
            // Line ends, tabs and references are what normalizing
            // changes; XML 1.1 adds line ends outside ASCII.
            let plain = !value
                .bytes()
                .any(|b| matches!(b, b'<' | b'&' | b'\t' | b'\n' | b'\r'))
                && (!self.xml11 || value.is_ascii());
            let (normalized, written) = if plain {
                (Cow::Borrowed(value), None)
            } else {
                let literal = self.newlines(value);
                let mut normalized = String::with_capacity(literal.len());
                let mut open = Vec::new();
                self.dtd.att_value(
                    &literal,
                    self.standalone,
                    &mut self.budget,
                    &mut open,
                    &mut normalized,
                )?;
                let written = literal.contains('&').then_some(literal);
                (Cow::Owned(normalized), written)
            };
            // An xml:id value is normalized as an ID is (xml:id 1.0,
            // section 4): whitespace collapsed.
            let (declared, value) = if attr == "xml:id" {
                (AttributeType::Id, collapse_cow(normalized))
            } else {
                (AttributeType::Cdata, normalized)
            };
            attributes.push(Written {
                name: attr,
                value,
                raw: written,
                specified: true,
                declared,
            });
        }
        let mut problems = Vec::new();
        if let Some(defs) = self.dtd.attlists.get(name) {
            for def in defs {
                match attributes.iter_mut().find(|a| a.name == def.name) {
                    Some(a) => {
                        if def.tokenized && needs_collapse(&a.value) {
                            if self.standalone && def.external {
                                problems.push(format!(
                                    "the standalone document relies on the external declaration of attribute '{}' of '{name}' to normalize its value",
                                    def.name
                                ));
                            }
                            a.value = Cow::Owned(collapse(&a.value));
                        }
                        if a.declared == AttributeType::Cdata {
                            a.declared = def.ty;
                        }
                    }
                    None => {
                        if let Some(default) = &def.default {
                            if self.standalone && def.external {
                                problems.push(format!(
                                    "the standalone document takes the default of attribute '{}' of '{name}' from an external declaration",
                                    def.name
                                ));
                            }
                            attributes.push(Written {
                                name: &def.name,
                                value: Cow::Borrowed(default),
                                raw: None,
                                specified: false,
                                declared: def.ty,
                            });
                        }
                    }
                }
            }
        }
        if attributes.len() > self.options.limits.max_attributes {
            return Err(limit("too many attributes"));
        }
        let ns_mark = self.bindings.len();
        let (mut namespaces, mut resolved): (Vec<NamespaceRef<'_>>, Vec<AttributeRef<'_>>) =
            if attributes.is_empty() {
                (Vec::new(), Vec::new())
            } else {
                (
                    recycle(std::mem::take(&mut self.pools.namespaces)),
                    recycle(std::mem::take(&mut self.pools.attrs)),
                )
            };
        let (element, uri) = if self.options.namespaces {
            // Declarations first: they hold for the tag's own names.
            for a in &attributes {
                let Some(prefix) = declared_prefix(a.name) else {
                    continue;
                };
                self.declare(prefix, &a.value)?;
                self.bindings.push((
                    prefix.map(str::to_owned),
                    (!a.value.is_empty()).then(|| a.value.clone().into_owned()),
                ));
            }
            let bindings = &self.bindings;
            namespaces.extend(bindings.get(ns_mark..).unwrap_or_default().iter().map(
                |(prefix, uri)| NamespaceRef {
                    prefix: prefix.as_deref(),
                    uri: uri.as_deref().unwrap_or_default(),
                },
            ));
            let element = resolve(bindings, name, true, true)?;
            for a in attributes.drain(..) {
                if declared_prefix(a.name).is_some() {
                    continue;
                }
                let (name, _) = resolve(bindings, a.name, false, a.specified)?;
                if resolved
                    .iter()
                    .any(|r| r.name.local == name.local && r.name.uri == name.uri)
                {
                    return Err(ns(format!(
                        "the attribute '{}' appears twice after namespace processing",
                        a.name
                    )));
                }
                resolved.push(AttributeRef {
                    name,
                    value: a.value,
                    raw: a.raw,
                    specified: a.specified,
                    declared: a.declared,
                });
            }
            element
        } else {
            resolved.extend(attributes.drain(..).map(|a| AttributeRef {
                name: plain_name(a.name),
                value: a.value,
                raw: a.raw,
                specified: a.specified,
                declared: a.declared,
            }));
            (plain_name(name), Uri::None)
        };
        let prefix = element.prefix.map(str::len);
        sink.start(&StartTag {
            name: element,
            attributes: &resolved,
            namespaces: &namespaces,
            empty,
        })?;
        if empty {
            sink.end(element)?;
        }
        if !alone {
            self.pools.pairs = recycle(raw_attrs);
        }
        if some {
            self.pools.written = recycle(attributes);
        }
        if resolved.capacity() > 0 || namespaces.capacity() > 0 {
            self.pools.attrs = recycle(resolved);
            self.pools.namespaces = recycle(namespaces);
        }
        if !problems.is_empty() {
            self.dtd.model.problems.extend(problems);
        }
        if empty {
            self.bindings.truncate(ns_mark);
            if self.elements.is_empty() {
                self.state = State::Epilog;
            }
        } else {
            let content = self
                .dtd
                .content
                .get(name)
                .copied()
                .unwrap_or(ContentKind::Other);
            if let Some(part) = &mut self.part
                && let Some(text) = part.at
            {
                part.opened.push((text + self.piece.0, text + self.piece.1));
            }
            let at = self.names.len();
            self.names.push_str(name);
            self.elements.push(Open {
                at,
                prefix,
                uri,
                ns_mark,
                content,
            });
        }
        Ok(())
    }

    /// Splits a start tag (without `<`, `/` and `>`) into its name and its
    /// attributes with their raw values, which go to `attrs`.
    fn split_tag<'t>(&self, raw: &'t str, attrs: &mut Vec<(&'t str, &'t str)>) -> Result<&'t str> {
        // Whitespace, `=` and the quotes are ASCII, so every place found
        // by bytes is between characters.
        let bytes = raw.as_bytes();
        let space = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r');
        let end = bytes.iter().position(space).unwrap_or(bytes.len());
        let name = raw.get(..end).unwrap_or_default();
        self.check_name(name)?;
        let mut at = end;
        loop {
            let from = at;
            while bytes.get(at).is_some_and(space) {
                at += 1;
            }
            if at == bytes.len() {
                break;
            }
            if at == from {
                return Err(wf(format!(
                    "whitespace is required between attributes in '<{name}'"
                )));
            }
            let start = at;
            while bytes.get(at).is_some_and(|b| !space(b) && *b != b'=') {
                at += 1;
            }
            let attr = raw.get(start..at).unwrap_or_default();
            self.check_name(attr)?;
            while bytes.get(at).is_some_and(space) {
                at += 1;
            }
            if bytes.get(at) != Some(&b'=') {
                return Err(wf(format!("'=' is expected after the attribute '{attr}'")));
            }
            at += 1;
            while bytes.get(at).is_some_and(space) {
                at += 1;
            }
            let quote = match bytes.get(at) {
                Some(&q @ (b'"' | b'\'')) => q,
                _ => return Err(wf(format!("the value of '{attr}' must be quoted"))),
            };
            let value_start = at + 1;
            let close = bytes
                .get(value_start..)
                .and_then(|rest| memchr::memchr(quote, rest))
                .ok_or_else(|| wf(format!("the value of '{attr}' is not closed")))?;
            attrs.push((
                attr,
                raw.get(value_start..value_start + close)
                    .unwrap_or_default(),
            ));
            at = value_start + close + 1;
        }
        Ok(name)
    }

    fn check_name(&self, name: &str) -> Result<()> {
        if name.len() > self.options.limits.max_name_length {
            return Err(limit("a name is too long"));
        }
        if !is_name(name) {
            return Err(wf(format!("'{name}' is not a valid name")));
        }
        Ok(())
    }

    /// Checks a namespace declaration (Namespaces in XML 1.0, section 3).
    fn declare(&self, prefix: Option<&str>, uri: &str) -> Result<()> {
        match prefix {
            Some("xmlns") => return Err(ns("the prefix 'xmlns' cannot be declared")),
            Some("xml") if uri != XML_NS => {
                return Err(ns(
                    "the prefix 'xml' can only be bound to its own namespace",
                ));
            }
            Some("xml") => return Ok(()),
            Some(p) if !is_ncname(p) => return Err(ns(format!("'{p}' is not a valid prefix"))),
            Some(p) if uri.is_empty() && !self.xml11 => {
                return Err(ns(format!(
                    "the prefix '{p}' cannot be undeclared in XML 1.0"
                )));
            }
            _ => {}
        }
        if uri == XML_NS || uri == XMLNS_NS {
            return Err(ns(format!(
                "the namespace '{uri}' cannot be bound to another prefix"
            )));
        }
        Ok(())
    }

    fn end<S: Sink>(&mut self, raw: &str, sink: &mut S) -> Result<()> {
        let start_depth = self.frames.last().map_or(0, |f| f.start_depth);
        let Some(open) = self.elements.last() else {
            return Err(wf(format!("the end tag '</{raw}>' has no start tag")));
        };
        if self.elements.len() <= start_depth {
            return Err(wf(format!(
                "the end tag '</{raw}>' closes an element opened outside its entity"
            )));
        }
        if open.lexical(&self.names) != raw {
            return Err(wf(format!(
                "the end tag '</{raw}>' does not match '<{}>'",
                open.lexical(&self.names)
            )));
        }
        let Some(open) = self.elements.pop() else {
            return Ok(());
        };
        if let Some(part) = &mut self.part
            && part.at.is_some()
            && part.opened.pop().is_none()
        {
            part.outer = part.outer.saturating_sub(1);
        }
        sink.end(open.name(&self.names, &self.bindings))?;
        self.bindings.truncate(open.ns_mark);
        self.names.truncate(open.at);
        if self.elements.is_empty() {
            self.state = State::Epilog;
        }
        Ok(())
    }
}

/// An attribute of a start tag before namespace processing: its name as
/// written (or as the DTD declares it, for a default).
struct Written<'t> {
    name: &'t str,
    value: Cow<'t, str>,
    raw: Option<Cow<'t, str>>,
    specified: bool,
    declared: AttributeType,
}

/// The vectors a start tag needs, empty, kept with their room for the
/// next tag. Their items borrow the tag, so they are kept as `'static`
/// and taken out for a tag with [`recycle`].
#[derive(Default)]
struct Pools {
    pairs: Vec<(&'static str, &'static str)>,
    written: Vec<Written<'static>>,
    attrs: Vec<AttributeRef<'static>>,
    namespaces: Vec<NamespaceRef<'static>>,
}

/// An empty vector with the room of `v`, for items of the same type with
/// another lifetime. Collecting a vector's own iterator into items of the
/// same size reuses its allocation, and there are no items to convert.
fn recycle<T, U>(mut v: Vec<T>) -> Vec<U> {
    v.clear();
    v.into_iter().filter_map(|_| None).collect()
}

/// The prefix an `xmlns` or `xmlns:p` attribute declares (`None` for the
/// default namespace), or `None` for another attribute.
fn declared_prefix(attr: &str) -> Option<Option<&str>> {
    if attr == "xmlns" {
        Some(None)
    } else {
        attr.strip_prefix("xmlns:").map(Some)
    }
}

/// Whether [`collapse`] changes `value`: it has a space at either end,
/// or two in a row.
fn needs_collapse(value: &str) -> bool {
    value.starts_with(' ') || value.ends_with(' ') || value.contains("  ")
}

/// [`collapse`], without a copy when there is nothing to collapse.
fn collapse_cow(value: Cow<'_, str>) -> Cow<'_, str> {
    if needs_collapse(&value) {
        Cow::Owned(collapse(&value))
    } else {
        value
    }
}

/// Resolves a QName against the bindings in scope. `checked` says that
/// `name` is known to be a `Name`, as the names written in a tag are
/// ([`Parser::split_tag`]); one without a colon is then an NCName.
fn resolve<'n>(
    bindings: &'n Bindings,
    name: &'n str,
    element: bool,
    checked: bool,
) -> Result<(NameRef<'n>, Uri)> {
    let (prefix, local) = match name.bytes().position(|b| b == b':') {
        Some(i) => (name.get(..i), name.get(i + 1..).unwrap_or_default()),
        None => (None, name),
    };
    let valid = match prefix {
        // A Name split at its first colon: the prefix is an NCName when
        // it is not empty, the local part when it has no colon and starts
        // as a name does.
        Some(p) if checked => {
            !p.is_empty()
                && !local.as_bytes().contains(&b':')
                && local.chars().next().is_some_and(is_name_start)
        }
        Some(p) => is_ncname(p) && is_ncname(local),
        None => checked || is_ncname(local),
    };
    if !valid {
        return Err(ns(format!("'{name}' is not a valid qualified name")));
    }
    let uri = match prefix {
        Some("xml") => Uri::Xml,
        Some("xmlns") => return Err(ns(format!("'{name}' uses the reserved prefix 'xmlns'"))),
        Some(p) => match binding(bindings, Some(p)) {
            Some(i) if bindings.get(i).is_some_and(|(_, u)| u.is_some()) => Uri::Bound(i),
            _ => return Err(ns(format!("the prefix '{p}' is not declared"))),
        },
        None if element => match binding(bindings, None) {
            Some(i) => Uri::Bound(i),
            None => Uri::None,
        },
        None => Uri::None,
    };
    Ok((
        NameRef {
            prefix,
            local,
            uri: uri.get(bindings),
        },
        uri,
    ))
}

/// A name without namespace processing: all of it is the local name.
fn plain_name(name: &str) -> NameRef<'_> {
    NameRef {
        prefix: None,
        local: name,
        uri: None,
    }
}

/// The innermost binding of `prefix`.
fn binding(bindings: &Bindings, prefix: Option<&str>) -> Option<usize> {
    bindings.iter().rposition(|(p, _)| p.as_deref() == prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycled_vectors_keep_their_room() {
        let text = String::from("a b");
        let mut v: Vec<(&str, &str)> = Vec::with_capacity(8);
        v.push((&text[..1], &text[2..]));
        let kept: Vec<(&'static str, &'static str)> = recycle(v);
        assert!(kept.is_empty());
        assert!(kept.capacity() >= 8);
        let again: Vec<Written<'_>> = recycle(Vec::<Written<'static>>::with_capacity(4));
        assert!(again.capacity() >= 4);
    }
    use crate::chars::{is_referable, is_restricted};

    #[test]
    fn plain_text_needs_none_of_the_checks() {
        // What the one pass lets through is text that the character
        // check accepts, that has no `]]>`, and that line-end
        // normalization leaves as it is: every character alone, and
        // between others.
        let all = (0u32..=0xFFFF).chain((0x1_0000..=0x10_FFFF).step_by(257));
        for c in all.filter_map(char::from_u32) {
            for s in [c.to_string(), format!("a\n{c}\té")] {
                if is_plain_text(&s) {
                    assert!(check_chars(&s, false, true).is_ok(), "{s:?}");
                    assert!(!s.contains(']'), "{s:?}");
                    assert!(
                        matches!(normalize_line_ends(&s, false), Cow::Borrowed(_)),
                        "{s:?}"
                    );
                }
            }
        }
        for s in ["", "a b\tc\n", "é ž ő 語", "\u{10FFFF}"] {
            assert!(is_plain_text(s), "{s:?}");
        }
        // U+FFFD is allowed, but shares its first byte with U+FFFE: it
        // goes the long way.
        for s in [
            "a]b", "]]>", "a\rb", "\r\n", "\u{1}", "\u{FFFE}", "\u{FFFF}", "\u{FFFD}",
        ] {
            assert!(!is_plain_text(s), "{s:?}");
        }
    }

    #[test]
    fn plain_text_is_read_as_other_text_is() -> Result<()> {
        // The same content written plainly and with what the one pass
        // stops at (a `]`, a carriage return, a CDATA section) gives the
        // same text, through events and through a handler.
        let text = |xml: &str| -> Result<String> {
            let mut parser = Parser::from_bytes(xml.as_bytes(), ParseOptions::default())?;
            let mut out = String::new();
            while let Some(e) = parser.next_event()? {
                if let Event::Text(t) | Event::CData(t) = e {
                    out.push_str(&t);
                }
            }
            Ok(out)
        };
        assert_eq!(text("<a>one\ntwo é</a>")?, "one\ntwo é");
        assert_eq!(text("<a>one\r\ntwo é</a>")?, "one\ntwo é");
        assert_eq!(text("<a>one\n<![CDATA[two]]> é</a>")?, "one\ntwo é");
        assert_eq!(text("<a>a]b</a>")?, "a]b");
        // Text outside the root element is whitespace or an error.
        assert_eq!(text("<a>x</a>\n \t\n")?, "x");
        let outside = |xml: &str| {
            let mut parser = match Parser::from_bytes(xml.as_bytes(), ParseOptions::default()) {
                Ok(parser) => parser,
                Err(e) => return Some(e.to_string()),
            };
            loop {
                match parser.next_event() {
                    Ok(Some(_)) => {}
                    Ok(None) => return None,
                    Err(e) => return Some(e.to_string()),
                }
            }
        };
        assert!(outside("<a/>x").is_some());
        assert_eq!(outside("<a/>x"), outside("<a/>x]"));
        assert!(outside("<a>a]]>b</a>").is_some());
        Ok(())
    }

    #[test]
    fn character_checks_skip_only_what_every_version_allows() {
        let by_class = |s: &str, xml11: bool, literal: bool| {
            s.chars()
                .all(|c| is_referable(c, xml11) && !(xml11 && literal && is_restricted(c)))
        };
        let tails = ["", "\u{7F}", "\u{85}", "é", "\u{FFFE}", "a\u{1}b"];
        for xml11 in [false, true] {
            for literal in [false, true] {
                for c in (0u32..0x100).filter_map(char::from_u32) {
                    for tail in tails {
                        let s = format!("ab{c}cd{tail}");
                        assert_eq!(
                            check_chars(&s, xml11, literal).is_ok(),
                            by_class(&s, xml11, literal),
                            "{s:?} xml11={xml11} literal={literal}"
                        );
                    }
                }
            }
        }
    }
}
