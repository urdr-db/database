//! The pull parser: drives `quick-xml` over the document and over each
//! entity's replacement text, and checks what `quick-xml` leaves out.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, BufRead, Cursor, Read};
use std::rc::Rc;

use quick_xml::Reader;
use quick_xml::events::Event as Raw;

use crate::chars::{
    is_name, is_ncname, is_referable, is_restricted, is_space, normalize_line_ends,
};
use crate::dtd::{ContentKind, Dtd, DtdReader, Lookup, char_reference, collapse};
use crate::encoding::{self, Detected};
use crate::error::{ErrorKind, Result, XmlError, limit, ns, wf};
use crate::{
    Attribute, AttributeType, Budget, Event, NamespaceDecl, ParseOptions, QName, StartElement,
    check_pi, parse_declaration,
};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

/// Copies the bytes the tokenizer consumes, so the parser can see a
/// construct exactly as written (`quick-xml` normalizes `<!DOCTYPE`).
struct Tap<R> {
    inner: R,
    seen: Rc<RefCell<Vec<u8>>>,
}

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
        if let Ok(buf) = self.inner.fill_buf() {
            let n = amt.min(buf.len());
            self.seen.borrow_mut().extend_from_slice(&buf[..n]);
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

struct Frame<'a> {
    reader: Reader<Box<dyn BufRead + 'a>>,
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

struct Open {
    raw: String,
    name: QName,
    ns_mark: usize,
    /// What the DTD lets the content be.
    content: ContentKind,
}

/// A pull parser over one document. Call [`Parser::next_event`] until it
/// returns `None`.
pub struct Parser<'a> {
    options: ParseOptions<'a>,
    frames: Vec<Frame<'a>>,
    tap: Rc<RefCell<Vec<u8>>>,
    detected: Detected,
    encoding: &'static str,
    dtd: Dtd,
    budget: Budget,
    state: State,
    doctype_seen: bool,
    standalone: bool,
    elements: Vec<Open>,
    /// In-scope namespace bindings, innermost last; `None` prefix is the
    /// default namespace, `None` URI undeclares.
    bindings: Vec<(Option<String>, Option<String>)>,
    queue: VecDeque<Event>,
    /// The document declares XML 1.1 and [`ParseOptions::xml11`] is set.
    xml11: bool,
}

impl std::fmt::Debug for Parser<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parser")
            .field("state", &self.state)
            .field("depth", &self.elements.len())
            .finish_non_exhaustive()
    }
}

fn quick(reader: Box<dyn BufRead + '_>) -> Reader<Box<dyn BufRead + '_>> {
    let mut r = Reader::from_reader(reader);
    let c = r.config_mut();
    c.check_end_names = false;
    c.allow_unmatched_ends = true;
    c.check_comments = false;
    c.expand_empty_elements = false;
    c.trim_text(false);
    r
}

/// Checks the characters of text. In an XML 1.1 document text may hold C0
/// controls from character references, but its restricted characters
/// cannot be written literally (`literal`: the text is in the document
/// entity).
fn check_chars(s: &str, xml11: bool, literal: bool) -> Result<()> {
    // Printable ASCII, tab and line ends are allowed in both versions and
    // are most text; only from the first other byte on are the characters
    // decoded and tested. That byte starts a character, as every byte
    // before it is ASCII.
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
        let tap = Rc::new(RefCell::new(Vec::new()));
        let reader: Box<dyn BufRead + 'a> = Box::new(Tap {
            inner: input,
            seen: Rc::clone(&tap),
        });
        Ok(Self {
            options,
            frames: vec![Frame {
                reader: quick(reader),
                buf: Vec::new(),
                entity: None,
                start_depth: 0,
                base: options.base_uri.map(str::to_owned),
            }],
            tap,
            detected: opened.detected,
            encoding: opened.encoding,
            dtd: Dtd::default(),
            budget: Budget::new(options.limits),
            state: State::Start,
            doctype_seen: false,
            standalone: false,
            elements: Vec::new(),
            bindings: Vec::new(),
            queue: VecDeque::new(),
            xml11: false,
        })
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
            self.step().map_err(|e| e.at(offset))?;
        }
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
        self.frames
            .first()
            .map_or(0, |f| f.reader.buffer_position())
    }

    fn step(&mut self) -> Result<()> {
        let document = self.frames.len() == 1;
        if document {
            self.tap.borrow_mut().clear();
        }
        let first = self.state == State::Start;
        let Some(frame) = self.frames.last_mut() else {
            self.state = State::Done;
            return Ok(());
        };
        frame.buf.clear();
        let raw = frame
            .reader
            .read_event_into(&mut frame.buf)
            .map_err(|e| convert(&e))?
            .into_owned();
        if document && first && !matches!(raw, Raw::Decl(_) | Raw::Eof) {
            self.state = State::Prolog;
        }
        match raw {
            Raw::Eof => self.end_of_entity(),
            Raw::Decl(d) => {
                if !(document && first) {
                    return Err(wf(
                        "an XML declaration is only allowed at the start of the document",
                    ));
                }
                self.state = State::Prolog;
                self.declaration(&d)
            }
            Raw::DocType(_) => {
                let text = String::from_utf8(std::mem::take(&mut *self.tap.borrow_mut()))
                    .map_err(|_| crate::error::encoding("the input is not valid UTF-8"))?;
                self.doctype(&text, document)
            }
            Raw::Start(s) => self.start(&s, false),
            Raw::Empty(s) => self.start(&s, true),
            Raw::End(e) => self.end(&e),
            Raw::Text(t) => self.text(&t),
            Raw::CData(c) => {
                if self.elements.is_empty() {
                    return Err(wf(
                        "a CDATA section is only allowed inside the root element",
                    ));
                }
                let text = &c;
                check_chars(text, self.xml11, self.frames.len() == 1)?;
                let text = self.newlines(text).into_owned();
                self.note_content("a CDATA section", |k| k != ContentKind::Other);
                self.queue.push_back(Event::CData(text));
                Ok(())
            }
            Raw::Comment(c) => {
                let text = &c;
                check_chars(text, self.xml11, self.frames.len() == 1)?;
                if text.contains("--") || text.ends_with('-') {
                    return Err(wf("'--' is not allowed in a comment"));
                }
                let text = self.newlines(text).into_owned();
                self.queue.push_back(Event::Comment(text));
                Ok(())
            }
            Raw::PI(p) => {
                let (target, data) = check_pi(&p)?;
                if self.options.namespaces && target.contains(':') {
                    return Err(ns(format!(
                        "the processing-instruction target '{target}' contains ':'"
                    )));
                }
                self.queue
                    .push_back(Event::ProcessingInstruction { target, data });
                Ok(())
            }
            Raw::GeneralRef(r) => self.reference(&r),
        }
    }

    fn declaration(&mut self, body: &str) -> Result<()> {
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
        self.queue.push_back(Event::XmlDeclaration {
            version: decl.version.unwrap_or_default(),
            encoding: decl.encoding,
            standalone: decl.standalone,
        });
        Ok(())
    }

    fn doctype(&mut self, text: &str, document: bool) -> Result<()> {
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
        self.queue.push_back(Event::Doctype {
            name: doctype.name,
            public_id: doctype.public_id,
            system_id: doctype.system_id,
            internal_subset: doctype.internal_subset,
        });
        Ok(())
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

    fn text(&mut self, raw: &str) -> Result<()> {
        check_chars(raw, self.xml11, self.frames.len() == 1)?;
        if self.elements.is_empty() {
            if raw.chars().all(is_space) {
                return Ok(());
            }
            return Err(wf("text is not allowed outside the root element"));
        }
        if raw.contains("]]>") {
            return Err(wf("']]>' is not allowed in text"));
        }
        let text = self.newlines(raw).into_owned();
        self.queue.push_back(Event::Text(text));
        Ok(())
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
            let message = format!("'{}' is {why} but holds {what}", open.raw);
            self.dtd.model.problems.push(message);
        }
    }

    fn reference(&mut self, name: &str) -> Result<()> {
        if self.elements.is_empty() {
            return Err(wf("a reference is not allowed outside the root element"));
        }
        if let Some(num) = name.strip_prefix('#') {
            let c = char_reference(num, self.xml11)?;
            let space = matches!(c, ' ' | '\t' | '\n' | '\r');
            self.note_content("a character reference", |k| {
                k == ContentKind::Empty || (k == ContentKind::Elements && space)
            });
            self.queue.push_back(Event::Text(c.to_string()));
            return Ok(());
        }
        if !is_name(name) {
            return Err(wf(format!("'&{name};' is not a valid reference")));
        }
        self.note_content("an entity reference", |k| k == ContentKind::Empty);
        let text = match self.dtd.lookup(name, self.standalone)? {
            Lookup::Predefined(c) => {
                self.queue.push_back(Event::Text(c.to_string()));
                return Ok(());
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
                    self.queue.push_back(Event::SkippedEntity(name.to_owned()));
                    return Ok(());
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
                self.queue.push_back(Event::SkippedEntity(name.to_owned()));
                return Ok(());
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
        self.queue.push_back(Event::StartEntity(name.to_owned()));
        // `quick-xml` would drop a leading U+FEFF, which here is content.
        let mut body = text.0;
        if body.starts_with('\u{feff}') {
            body.drain(..'\u{feff}'.len_utf8());
            self.queue.push_back(Event::Text("\u{feff}".to_owned()));
        }
        let reader: Box<dyn BufRead + 'a> = Box::new(Cursor::new(body.into_bytes()));
        self.frames.push(Frame {
            reader: quick(reader),
            buf: Vec::new(),
            entity: Some(name.to_owned()),
            start_depth: self.elements.len(),
            base: text.1,
        });
        Ok(())
    }

    fn end_of_entity(&mut self) -> Result<()> {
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
            self.queue
                .push_back(Event::EndEntity(frame.entity.unwrap_or_default()));
            return Ok(());
        }
        if !self.elements.is_empty() {
            return Err(wf(format!(
                "the element '{}' is not closed",
                self.elements[self.elements.len() - 1].raw
            )));
        }
        if self.state != State::Epilog {
            return Err(wf("the document has no root element"));
        }
        self.state = State::Done;
        Ok(())
    }

    fn start(&mut self, raw: &str, empty: bool) -> Result<()> {
        if self.elements.is_empty() && self.state == State::Epilog {
            return Err(wf("only one root element is allowed"));
        }
        if self.elements.len() >= self.options.limits.max_depth {
            return Err(limit("elements are nested too deeply"));
        }
        self.state = State::Root;
        let (name, raw_attrs) = self.split_tag(raw)?;
        let mut attributes: Vec<(String, String, Option<String>, bool, AttributeType)> = Vec::new();
        for (attr, value) in raw_attrs {
            if attributes.iter().any(|a| a.0 == attr) {
                return Err(wf(format!("the attribute '{attr}' appears twice")));
            }
            check_chars(value, self.xml11, self.frames.len() == 1)?;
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
            let written = literal.contains('&').then(|| literal.into_owned());
            // An xml:id value is normalized as an ID is (xml:id 1.0,
            // section 4): whitespace collapsed.
            let (ty, normalized) = if attr == "xml:id" {
                (AttributeType::Id, collapse(&normalized))
            } else {
                (AttributeType::Cdata, normalized)
            };
            attributes.push((attr.to_owned(), normalized, written, true, ty));
        }
        let mut problems = Vec::new();
        if let Some(defs) = self.dtd.attlists.get(name) {
            for def in defs {
                match attributes.iter_mut().find(|a| a.0 == def.name) {
                    Some(a) => {
                        if def.tokenized {
                            let collapsed = collapse(&a.1);
                            if self.standalone && def.external && collapsed != a.1 {
                                problems.push(format!(
                                    "the standalone document relies on the external declaration of attribute '{}' of '{name}' to normalize its value",
                                    def.name
                                ));
                            }
                            a.1 = collapsed;
                        }
                        if a.4 == AttributeType::Cdata {
                            a.4 = def.ty;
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
                            attributes.push((
                                def.name.clone(),
                                default.clone(),
                                None,
                                false,
                                def.ty,
                            ));
                        }
                    }
                }
            }
        }
        self.dtd.model.problems.extend(problems);
        if attributes.len() > self.options.limits.max_attributes {
            return Err(limit("too many attributes"));
        }
        let ns_mark = self.bindings.len();
        let mut namespaces = Vec::new();
        let (element, attributes) = if self.options.namespaces {
            let mut plain = Vec::new();
            for (attr, value, written, specified, ty) in attributes {
                let prefix = if attr == "xmlns" {
                    None
                } else if let Some(p) = attr.strip_prefix("xmlns:") {
                    Some(p.to_owned())
                } else {
                    plain.push((attr, value, written, specified, ty));
                    continue;
                };
                self.declare(prefix.as_deref(), &value)?;
                self.bindings
                    .push((prefix.clone(), (!value.is_empty()).then(|| value.clone())));
                namespaces.push(NamespaceDecl { prefix, uri: value });
            }
            let element = self.resolve(name, true)?;
            let mut resolved: Vec<Attribute> = Vec::with_capacity(plain.len());
            for (attr, value, written, specified, declared) in plain {
                let name = self.resolve(&attr, false)?;
                if resolved
                    .iter()
                    .any(|a| a.name.local == name.local && a.name.uri == name.uri)
                {
                    return Err(ns(format!(
                        "the attribute '{attr}' appears twice after namespace processing"
                    )));
                }
                resolved.push(Attribute {
                    name,
                    value,
                    raw: written,
                    specified,
                    declared,
                });
            }
            (element, resolved)
        } else {
            let plain = |n: &str| QName {
                prefix: None,
                local: n.to_owned(),
                uri: None,
            };
            let attributes = attributes
                .into_iter()
                .map(|(attr, value, written, specified, declared)| Attribute {
                    name: plain(&attr),
                    value,
                    raw: written,
                    specified,
                    declared,
                })
                .collect();
            (plain(name), attributes)
        };
        self.queue.push_back(Event::StartElement(StartElement {
            name: element.clone(),
            attributes,
            namespaces,
            empty,
        }));
        if empty {
            self.bindings.truncate(ns_mark);
            self.queue.push_back(Event::EndElement(element));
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
            self.elements.push(Open {
                raw: name.to_owned(),
                name: element,
                ns_mark,
                content,
            });
        }
        Ok(())
    }

    /// Splits a start tag (without `<`, `/` and `>`) into its name and its
    /// attributes with their raw values.
    fn split_tag<'t>(&self, raw: &'t str) -> Result<(&'t str, Vec<(&'t str, &'t str)>)> {
        let end = raw.find(is_space).unwrap_or(raw.len());
        let name = &raw[..end];
        self.check_name(name)?;
        let mut rest = &raw[end..];
        let mut attrs = Vec::new();
        loop {
            let trimmed = rest.trim_start_matches(is_space);
            let had_space = trimmed.len() < rest.len();
            rest = trimmed;
            if rest.is_empty() {
                break;
            }
            if !had_space {
                return Err(wf(format!(
                    "whitespace is required between attributes in '<{name}'"
                )));
            }
            let end = rest
                .find(|c: char| is_space(c) || c == '=')
                .unwrap_or(rest.len());
            let attr = &rest[..end];
            self.check_name(attr)?;
            rest = rest[end..].trim_start_matches(is_space);
            rest = rest
                .strip_prefix('=')
                .ok_or_else(|| wf(format!("'=' is expected after the attribute '{attr}'")))?
                .trim_start_matches(is_space);
            let quote = rest
                .chars()
                .next()
                .filter(|q| *q == '"' || *q == '\'')
                .ok_or_else(|| wf(format!("the value of '{attr}' must be quoted")))?;
            let close = rest[1..]
                .find(quote)
                .ok_or_else(|| wf(format!("the value of '{attr}' is not closed")))?;
            attrs.push((attr, &rest[1..=close]));
            rest = &rest[close + 2..];
        }
        Ok((name, attrs))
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

    /// Resolves a QName against the bindings in scope.
    fn resolve(&self, name: &str, element: bool) -> Result<QName> {
        let (prefix, local) = match name.split_once(':') {
            Some((p, l)) => (Some(p), l),
            None => (None, name),
        };
        if prefix.is_some_and(|p| !is_ncname(p)) || !is_ncname(local) {
            return Err(ns(format!("'{name}' is not a valid qualified name")));
        }
        let uri = match prefix {
            Some("xml") => Some(XML_NS.to_owned()),
            Some("xmlns") => return Err(ns(format!("'{name}' uses the reserved prefix 'xmlns'"))),
            Some(p) => match self.binding(Some(p)) {
                Some(Some(uri)) => Some(uri.clone()),
                _ => return Err(ns(format!("the prefix '{p}' is not declared"))),
            },
            None if element => self.binding(None).cloned().flatten(),
            None => None,
        };
        Ok(QName {
            prefix: prefix.map(str::to_owned),
            local: local.to_owned(),
            uri,
        })
    }

    fn binding(&self, prefix: Option<&str>) -> Option<&Option<String>> {
        self.bindings
            .iter()
            .rev()
            .find(|(p, _)| p.as_deref() == prefix)
            .map(|(_, u)| u)
    }

    fn end(&mut self, raw: &str) -> Result<()> {
        let start_depth = self.frames.last().map_or(0, |f| f.start_depth);
        let Some(open) = self.elements.last() else {
            return Err(wf(format!("the end tag '</{raw}>' has no start tag")));
        };
        if self.elements.len() <= start_depth {
            return Err(wf(format!(
                "the end tag '</{raw}>' closes an element opened outside its entity"
            )));
        }
        if open.raw != raw {
            return Err(wf(format!(
                "the end tag '</{raw}>' does not match '<{}>'",
                open.raw
            )));
        }
        let Some(open) = self.elements.pop() else {
            return Ok(());
        };
        self.bindings.truncate(open.ns_mark);
        self.queue.push_back(Event::EndElement(open.name));
        if self.elements.is_empty() {
            self.state = State::Epilog;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chars::{is_referable, is_restricted};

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
