//! The records a stored document is made of, and their byte encoding.
//!
//! A document is a sequence of records in document order. Each XDM node
//! (document, element, attribute, text, comment, processing instruction)
//! is one *labeled* record carrying its ORDPATH label. Markup that XDM does
//! not model but the document must keep (invariant 21: the XML
//! declaration, the document type declaration, entity references,
//! whitespace outside the root element) sits in *marker* records between
//! them; markers have no label and carry their element depth, so
//! regenerating the document puts them back exactly where they were.
//!
//! Within a text node, the same markup is kept as segments: a text node
//! written as `Ha&eacute;ller` is one node whose string value is
//! `Haéller` and whose segments remember the entity reference.

use crate::error::{Result, corrupt};
use crate::ordpath::{self, OrdPath};

/// One piece of character data or markup inside a text node or marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// Character data as parsed (line ends normalized, references replaced).
    Text(String),
    /// The content of a CDATA section.
    CData(String),
    /// The start of an entity reference's expansion.
    StartEntity(String),
    /// The end of an entity reference's expansion.
    EndEntity(String),
    /// A reference to an entity that was not read.
    SkippedEntity(String),
    /// The XML declaration. Boxed, like the document type declaration,
    /// so the common segments stay small.
    XmlDeclaration(Box<XmlDeclaration>),
    /// The document type declaration, kept as written.
    Doctype(Box<Doctype>),
}

/// What an XML declaration says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlDeclaration {
    /// `version`.
    pub version: String,
    /// `encoding`, as written.
    pub encoding: Option<String>,
    /// `standalone`.
    pub standalone: Option<bool>,
}

/// A document type declaration, kept as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doctype {
    /// The root element name it names.
    pub name: String,
    /// Public identifier.
    pub public_id: Option<String>,
    /// System identifier.
    pub system_id: Option<String>,
    /// The internal subset as written.
    pub internal_subset: Option<String>,
}

impl Segment {
    /// Characters this segment adds to a text node's string value.
    pub fn chars(&self) -> &str {
        match self {
            Self::Text(t) | Self::CData(t) => t,
            _ => "",
        }
    }
}

/// A namespace declaration: prefix (`None` for the default namespace) and
/// URI (empty to undeclare the default namespace).
pub type NsDecl = (Option<String>, String);

/// What a record holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// The document node.
    Document,
    /// An element.
    Element {
        /// Name, as an ID in the name dictionary.
        name: u32,
        /// Namespace declarations written on the element, in order.
        namespaces: Vec<NsDecl>,
        /// Written as an empty-element tag `<a/>`.
        empty: bool,
    },
    /// An attribute.
    Attribute {
        /// Name, as an ID in the name dictionary.
        name: u32,
        /// The normalized value.
        value: String,
        /// The value as written, when it held references.
        raw: Option<String>,
        /// `false` for a default from the DTD.
        specified: bool,
    },
    /// A text node.
    Text(Vec<Segment>),
    /// A comment.
    Comment(String),
    /// A processing instruction.
    Pi {
        /// Target.
        target: String,
        /// Data.
        data: String,
    },
    /// Markup with no XDM node, at an element depth (0 = outside the root).
    Marker {
        /// How many elements are open around it.
        depth: u32,
        /// The markup.
        segments: Vec<Segment>,
    },
}

/// One record: a body, and a label unless it is a marker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The ORDPATH label; `None` for markers.
    pub label: Option<OrdPath>,
    /// The content.
    pub body: Body,
}

pub(crate) const K_DOCUMENT: u8 = 1;
pub(crate) const K_ELEMENT: u8 = 2;
pub(crate) const K_ATTRIBUTE: u8 = 3;
pub(crate) const K_TEXT: u8 = 4;
pub(crate) const K_COMMENT: u8 = 5;
pub(crate) const K_PI: u8 = 6;
pub(crate) const K_MARKER: u8 = 7;

const S_TEXT: u8 = 0;
const S_CDATA: u8 = 1;
const S_START: u8 = 2;
const S_END: u8 = 3;
const S_SKIPPED: u8 = 4;
const S_XMLDECL: u8 = 5;
const S_DOCTYPE: u8 = 6;

pub(crate) fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

fn put_opt_str(out: &mut Vec<u8>, s: Option<&str>) {
    match s {
        None => put_varint(out, 0),
        Some(s) => {
            put_varint(out, s.len() as u64 + 1);
            out.extend_from_slice(s.as_bytes());
        }
    }
}

fn put_segments(out: &mut Vec<u8>, segs: &[Segment]) {
    put_varint(out, segs.len() as u64);
    for s in segs {
        match s {
            Segment::Text(t) => {
                out.push(S_TEXT);
                put_str(out, t);
            }
            Segment::CData(t) => {
                out.push(S_CDATA);
                put_str(out, t);
            }
            Segment::StartEntity(n) => {
                out.push(S_START);
                put_str(out, n);
            }
            Segment::EndEntity(n) => {
                out.push(S_END);
                put_str(out, n);
            }
            Segment::SkippedEntity(n) => {
                out.push(S_SKIPPED);
                put_str(out, n);
            }
            Segment::XmlDeclaration(d) => {
                let XmlDeclaration {
                    version,
                    encoding,
                    standalone,
                } = &**d;
                out.push(S_XMLDECL);
                put_str(out, version);
                put_opt_str(out, encoding.as_deref());
                out.push(match standalone {
                    None => 0,
                    Some(false) => 1,
                    Some(true) => 2,
                });
            }
            Segment::Doctype(d) => {
                let Doctype {
                    name,
                    public_id,
                    system_id,
                    internal_subset,
                } = &**d;
                out.push(S_DOCTYPE);
                put_str(out, name);
                put_opt_str(out, public_id.as_deref());
                put_opt_str(out, system_id.as_deref());
                put_opt_str(out, internal_subset.as_deref());
            }
        }
    }
}

/// Appends `rec` to `out`. Labels are written relative to `prev`, the label
/// of the last labeled record before it in the same chunk.
pub(crate) fn encode(rec: &Record, prev: Option<&OrdPath>, out: &mut Vec<u8>) {
    out.push(kind_of(&rec.body));
    if let Some(label) = &rec.label {
        let l = label.as_bytes();
        let shared = prev.map_or(0, |p| {
            p.as_bytes()
                .iter()
                .zip(l)
                .take_while(|(a, b)| a == b)
                .count()
        });
        put_varint(out, shared as u64);
        put_varint(out, (l.len() - shared) as u64);
        out.extend_from_slice(&l[shared..]);
    }
    encode_body(&rec.body, out);
}

/// The byte a record of this body starts with.
pub(crate) fn kind_of(body: &Body) -> u8 {
    match body {
        Body::Document => K_DOCUMENT,
        Body::Element { .. } => K_ELEMENT,
        Body::Attribute { .. } => K_ATTRIBUTE,
        Body::Text(_) => K_TEXT,
        Body::Comment(_) => K_COMMENT,
        Body::Pi { .. } => K_PI,
        Body::Marker { .. } => K_MARKER,
    }
}

/// Appends what a record holds after its kind and label to `out`: the
/// bytes [`BodyRef::read`] reads.
pub(crate) fn encode_body(body: &Body, out: &mut Vec<u8>) {
    match body {
        Body::Document => {}
        Body::Element {
            name,
            namespaces,
            empty,
        } => {
            put_varint(out, u64::from(*name));
            put_varint(out, namespaces.len() as u64);
            for (p, u) in namespaces {
                put_opt_str(out, p.as_deref());
                put_str(out, u);
            }
            out.push(u8::from(*empty));
        }
        Body::Attribute {
            name,
            value,
            raw,
            specified,
        } => {
            put_varint(out, u64::from(*name));
            put_str(out, value);
            put_opt_str(out, raw.as_deref());
            out.push(u8::from(*specified));
        }
        Body::Text(segs) => put_segments(out, segs),
        Body::Comment(c) => put_str(out, c),
        Body::Pi { target, data } => {
            put_str(out, target);
            put_str(out, data);
        }
        Body::Marker { depth, segments } => {
            put_varint(out, u64::from(*depth));
            put_segments(out, segments);
        }
    }
}

/// A record as [`Reader::next_filtered`] gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Decoded {
    /// A record that was wanted, or a marker.
    Kept(Record),
    /// A labeled record that was not wanted: only whether it is an
    /// attribute. Its label is [`Reader::last_label`] until the next
    /// labeled record is read.
    Skipped { attribute: bool },
}

/// Reads records from bytes.
pub(crate) struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    /// The previous label's bytes, which the next label is written
    /// relative to; `None` before the first label. Kept as a buffer that
    /// each label is built in, so reading a label allocates only the
    /// label itself.
    prev: Option<Vec<u8>>,
    /// Where each ordinal code of `prev` starts. A label shares a prefix
    /// with the one before it, so only the codes from the last one that
    /// prefix reaches into need checking again.
    codes: Vec<usize>,
    /// How many of its first bytes the last label read took from the one
    /// before it.
    shared: usize,
    /// Whether the last label read is known to come after the one before
    /// it: it goes on where that one ends, or its first byte of its own
    /// is greater than that one's there.
    follows: bool,
}

/// A checked label as a [`Reader`] read it, with what reading it told
/// about the label read before it in the same bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LabelRef<'a> {
    /// The label's bytes.
    pub(crate) bytes: &'a [u8],
    /// How many of them are the parent's label
    /// ([`ordpath::parent_len`]): `None` for the document node's.
    pub(crate) parent: Option<usize>,
    /// This many of the first bytes are those of the label before.
    pub(crate) shared: usize,
    /// Whether the label is known to come after the label before, in
    /// document order. `false` says nothing.
    pub(crate) follows: bool,
}

impl<'a> LabelRef<'a> {
    /// `label`, with nothing known about the label before it.
    pub(crate) fn of(label: &'a OrdPath) -> Self {
        Self {
            bytes: label.as_bytes(),
            parent: label.parent_len(),
            shared: 0,
            follows: false,
        }
    }

    /// The label with nothing known about the label before it: for a
    /// label that does not follow the last one its user saw.
    pub(crate) fn alone(self) -> Self {
        Self {
            shared: 0,
            follows: false,
            ..self
        }
    }
}

impl<'a> Reader<'a> {
    pub(crate) fn new(b: &'a [u8]) -> Self {
        Self {
            b,
            at: 0,
            prev: None,
            codes: Vec::new(),
            shared: 0,
            follows: false,
        }
    }

    #[inline]
    fn byte(&mut self) -> Result<u8> {
        let v = *self
            .b
            .get(self.at)
            .ok_or_else(|| corrupt("record ends early"))?;
        self.at += 1;
        Ok(v)
    }

    #[inline]
    fn varint(&mut self) -> Result<u64> {
        // Most numbers are lengths and counts below 128: one byte.
        if let Some(&b) = self.b.get(self.at)
            && b < 0x80
        {
            self.at += 1;
            return Ok(u64::from(b));
        }
        self.long_varint()
    }

    /// A number of more than one byte, or one that is cut off.
    #[cold]
    fn long_varint(&mut self) -> Result<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(corrupt("varint too long"))
    }

    fn len(&mut self) -> Result<usize> {
        usize::try_from(self.varint()?).map_err(|_| corrupt("length too large"))
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .at
            .checked_add(n)
            .ok_or_else(|| corrupt("length too large"))?;
        let s = self
            .b
            .get(self.at..end)
            .ok_or_else(|| corrupt("record ends early"))?;
        self.at = end;
        Ok(s)
    }

    fn string(&mut self) -> Result<String> {
        let n = self.len()?;
        let b = self.bytes(n)?;
        String::from_utf8(b.to_vec()).map_err(|_| corrupt("string is not UTF-8"))
    }

    fn opt_string(&mut self) -> Result<Option<String>> {
        let n = self.len()?;
        if n == 0 {
            return Ok(None);
        }
        let b = self.bytes(n - 1)?;
        String::from_utf8(b.to_vec())
            .map(Some)
            .map_err(|_| corrupt("string is not UTF-8"))
    }

    pub(crate) fn opt_string_pub(&mut self) -> Result<Option<String>> {
        self.opt_string()
    }

    fn u32(&mut self) -> Result<u32> {
        u32::try_from(self.varint()?).map_err(|_| corrupt("ID too large"))
    }

    fn segments(&mut self) -> Result<Vec<Segment>> {
        let n = self.len()?;
        let mut out = Vec::with_capacity(n.min(64));
        for _ in 0..n {
            out.push(match self.byte()? {
                S_TEXT => Segment::Text(self.string()?),
                S_CDATA => Segment::CData(self.string()?),
                S_START => Segment::StartEntity(self.string()?),
                S_END => Segment::EndEntity(self.string()?),
                S_SKIPPED => Segment::SkippedEntity(self.string()?),
                S_XMLDECL => Segment::XmlDeclaration(Box::new(XmlDeclaration {
                    version: self.string()?,
                    encoding: self.opt_string()?,
                    standalone: match self.byte()? {
                        0 => None,
                        1 => Some(false),
                        2 => Some(true),
                        _ => return Err(corrupt("bad standalone flag")),
                    },
                })),
                S_DOCTYPE => Segment::Doctype(Box::new(Doctype {
                    name: self.string()?,
                    public_id: self.opt_string()?,
                    system_id: self.opt_string()?,
                    internal_subset: self.opt_string()?,
                })),
                t => return Err(corrupt(format!("unknown segment kind {t}"))),
            });
        }
        Ok(out)
    }

    /// Reads a labeled record's label into `prev` and checks it.
    fn read_label(&mut self) -> Result<()> {
        let shared = self.len()?;
        let n = self.len()?;
        let rest = self.bytes(n)?;
        // Whether the label before ends where the shared part does.
        let mut whole = false;
        let l = match &mut self.prev {
            Some(p) if shared <= p.len() => {
                whole = shared == p.len();
                self.follows = match (p.get(shared), rest.first()) {
                    (None, Some(_)) => true,
                    (Some(a), Some(b)) => b > a,
                    _ => false,
                };
                p.truncate(shared);
                p
            }
            Some(_) => return Err(corrupt("label shares more than its predecessor")),
            None if shared == 0 => {
                self.follows = false;
                self.prev.insert(Vec::new())
            }
            None => return Err(corrupt("first label of a chunk shares a prefix")),
        };
        self.shared = shared;
        l.extend_from_slice(rest);
        // The codes before `shared` were checked with the previous
        // label, and the new bytes start a code when a code of that label
        // started or the label ended there. Otherwise `shared` cuts into
        // a code, which is checked again with its new end. A label mostly
        // shares all but its last code or two, so the codes are dropped
        // from the end.
        while let Some(&c) = self.codes.last()
            && c >= shared
        {
            self.codes.pop();
            whole |= c == shared;
        }
        let mut at = if whole {
            shared
        } else {
            self.codes.pop().unwrap_or(0)
        };
        while at < l.len() {
            self.codes.push(at);
            at += ordpath::ordinal_len(&l[at..]).map_err(|e| corrupt(format!("bad label: {e}")))?;
        }
        Ok(())
    }

    /// The label of the last labeled record read, checked; `None` before
    /// the first.
    pub(crate) fn last_label(&self) -> Option<&[u8]> {
        self.prev.as_deref()
    }

    /// The last label read, with what reading it told about the label
    /// before it; an empty label before the first.
    pub(crate) fn last_label_ref(&self) -> LabelRef<'_> {
        LabelRef {
            bytes: self.prev.as_deref().unwrap_or_default(),
            parent: self.last_parent_len(),
            shared: self.shared,
            follows: self.follows,
        }
    }

    /// The length of the parent's part of the last label read, as
    /// [`ordpath::parent_len`] gives it for
    /// [`last_label`](Self::last_label), from the codes found while
    /// checking it: `None` for the document node's label.
    pub(crate) fn last_parent_len(&self) -> Option<usize> {
        let label = self.prev.as_deref().unwrap_or_default();
        let odd = |end: usize| {
            end.checked_sub(1)
                .and_then(|i| label.get(i))
                .is_some_and(|b| b & 1 == 1)
        };
        // The codes before the last step: all but the last code when it
        // ends the label's last step (it is odd), as in every node label.
        let before = match self.codes.len() {
            0 => return None,
            n if odd(label.len()) => n - 1,
            n => n,
        };
        // The last step starts where the last odd code before it ends:
        // a code ends where the next one starts.
        Some(
            (1..=before)
                .rev()
                .map(|k| self.codes.get(k).copied().unwrap_or(label.len()))
                .find(|&end| odd(end))
                .unwrap_or(0),
        )
    }

    /// Reads and checks the label of a record of `kind`; `None` for a
    /// marker.
    fn label(&mut self, kind: u8) -> Result<Option<OrdPath>> {
        if kind == K_MARKER {
            return Ok(None);
        }
        self.read_label()?;
        Ok(self.last_label().map(OrdPath::from_checked))
    }

    /// Reads the body of a record of `kind`.
    fn body(&mut self, kind: u8) -> Result<Body> {
        Ok(match kind {
            K_DOCUMENT => Body::Document,
            K_ELEMENT => {
                let name = self.u32()?;
                let n = self.len()?;
                let mut namespaces = Vec::with_capacity(n.min(64));
                for _ in 0..n {
                    namespaces.push((self.opt_string()?, self.string()?));
                }
                Body::Element {
                    name,
                    namespaces,
                    empty: self.byte()? != 0,
                }
            }
            K_ATTRIBUTE => Body::Attribute {
                name: self.u32()?,
                value: self.string()?,
                raw: self.opt_string()?,
                specified: self.byte()? != 0,
            },
            K_TEXT => Body::Text(self.segments()?),
            K_COMMENT => Body::Comment(self.string()?),
            K_PI => Body::Pi {
                target: self.string()?,
                data: self.string()?,
            },
            K_MARKER => Body::Marker {
                depth: self.u32()?,
                segments: self.segments()?,
            },
            k => return Err(corrupt(format!("unknown record kind {k}"))),
        })
    }

    /// Steps over a string (its length, then its bytes) without reading it.
    fn skip_string(&mut self) -> Result<()> {
        let n = self.len()?;
        self.bytes(n).map(drop)
    }

    /// Steps over an optional string without reading it.
    fn skip_opt_string(&mut self) -> Result<()> {
        let n = self.len()?;
        if n > 0 {
            self.bytes(n - 1)?;
        }
        Ok(())
    }

    /// Steps over the body of a labeled record of `kind` without building
    /// it: no allocation, and its strings are not checked to be UTF-8,
    /// since nothing of them is used.
    pub(crate) fn skip_body(&mut self, kind: u8) -> Result<()> {
        match kind {
            K_DOCUMENT => {}
            K_ELEMENT => {
                self.u32()?;
                for _ in 0..self.len()? {
                    self.skip_opt_string()?;
                    self.skip_string()?;
                }
                self.byte()?;
            }
            K_ATTRIBUTE => {
                self.u32()?;
                self.skip_string()?;
                self.skip_opt_string()?;
                self.byte()?;
            }
            K_TEXT => {
                for _ in 0..self.len()? {
                    match self.byte()? {
                        S_TEXT | S_CDATA | S_START | S_END | S_SKIPPED => self.skip_string()?,
                        S_XMLDECL => {
                            self.skip_string()?;
                            self.skip_opt_string()?;
                            self.byte()?;
                        }
                        S_DOCTYPE => {
                            self.skip_string()?;
                            for _ in 0..3 {
                                self.skip_opt_string()?;
                            }
                        }
                        t => return Err(corrupt(format!("unknown segment kind {t}"))),
                    }
                }
            }
            K_COMMENT => self.skip_string()?,
            K_PI => {
                self.skip_string()?;
                self.skip_string()?;
            }
            k => return Err(corrupt(format!("unknown record kind {k}"))),
        }
        Ok(())
    }

    /// Reads the kind and the label of the next record and stops at its
    /// body, which [`check_body`](Self::check_body) or
    /// [`skip_body`](Self::skip_body) then steps over; `None` at the end.
    /// The label of a record that is not a marker is
    /// [`last_label`](Self::last_label).
    pub(crate) fn next_head(&mut self) -> Result<Option<u8>> {
        if self.at >= self.b.len() {
            return Ok(None);
        }
        let kind = self.byte()?;
        if kind != K_MARKER {
            self.read_label()?;
        }
        Ok(Some(kind))
    }

    /// How many bytes have been read.
    pub(crate) fn position(&self) -> usize {
        self.at
    }

    /// Steps over a string and checks that it is UTF-8.
    fn check_string(&mut self) -> Result<()> {
        let n = self.len()?;
        let b = self.bytes(n)?;
        check_utf8(b)
    }

    /// Steps over an optional string and checks that it is UTF-8.
    fn check_opt_string(&mut self) -> Result<()> {
        let n = self.len()?;
        if n == 0 {
            return Ok(());
        }
        let b = self.bytes(n - 1)?;
        check_utf8(b)
    }

    fn check_segments(&mut self) -> Result<()> {
        for _ in 0..self.len()? {
            match self.byte()? {
                S_TEXT | S_CDATA | S_START | S_END | S_SKIPPED => self.check_string()?,
                S_XMLDECL => {
                    self.check_string()?;
                    self.check_opt_string()?;
                    if self.byte()? > 2 {
                        return Err(corrupt("bad standalone flag"));
                    }
                }
                S_DOCTYPE => {
                    self.check_string()?;
                    for _ in 0..3 {
                        self.check_opt_string()?;
                    }
                }
                t => return Err(corrupt(format!("unknown segment kind {t}"))),
            }
        }
        Ok(())
    }

    /// Steps over the body of a record of `kind` and checks all of it,
    /// as [`body`](Self::body) does, without building it: a body that
    /// passes is one `body` reads, and one [`BodyRef::read`] reads later
    /// without a check. Gives the name ID of an element or attribute.
    pub(crate) fn check_body(&mut self, kind: u8) -> Result<Option<u32>> {
        match kind {
            K_DOCUMENT => Ok(None),
            K_ELEMENT => {
                let name = self.u32()?;
                for _ in 0..self.len()? {
                    self.check_opt_string()?;
                    self.check_string()?;
                }
                self.byte()?;
                Ok(Some(name))
            }
            K_ATTRIBUTE => {
                let name = self.u32()?;
                self.check_string()?;
                self.check_opt_string()?;
                self.byte()?;
                Ok(Some(name))
            }
            K_TEXT => self.check_segments().map(|()| None),
            K_COMMENT => self.check_string().map(|()| None),
            K_PI => {
                self.check_string()?;
                self.check_string().map(|()| None)
            }
            K_MARKER => {
                self.u32()?;
                self.check_segments().map(|()| None)
            }
            k => Err(corrupt(format!("unknown record kind {k}"))),
        }
    }

    /// The next record, or `None` at the end.
    pub(crate) fn next_record(&mut self) -> Result<Option<Record>> {
        if self.at >= self.b.len() {
            return Ok(None);
        }
        let kind = self.byte()?;
        let label = self.label(kind)?;
        let body = self.body(kind)?;
        Ok(Some(Record { label, body }))
    }

    /// The next record, built only if `keep` wants it: `keep` gets each
    /// labeled record's label bytes, checked, and whether it is an
    /// attribute. Markers are always built. A record left out is stepped
    /// over without allocating, and no label is made for it.
    pub(crate) fn next_filtered(
        &mut self,
        keep: &mut impl FnMut(&[u8], bool) -> bool,
    ) -> Result<Option<Decoded>> {
        if self.at >= self.b.len() {
            return Ok(None);
        }
        let kind = self.byte()?;
        if kind == K_MARKER {
            let body = self.body(kind)?;
            return Ok(Some(Decoded::Kept(Record { label: None, body })));
        }
        self.read_label()?;
        let label = self.last_label().unwrap_or_default();
        let attribute = kind == K_ATTRIBUTE;
        if keep(label, attribute) {
            let label = Some(OrdPath::from_checked(label));
            let body = self.body(kind)?;
            Ok(Some(Decoded::Kept(Record { label, body })))
        } else {
            self.skip_body(kind)?;
            Ok(Some(Decoded::Skipped { attribute }))
        }
    }
}

/// Checks that `b` is UTF-8. Most strings of a document are short and
/// ASCII, which is seen without the general check.
fn check_utf8(b: &[u8]) -> Result<()> {
    if b.is_ascii() {
        return Ok(());
    }
    std::str::from_utf8(b)
        .map(drop)
        .map_err(|_| corrupt("string is not UTF-8"))
}

/// Reads bytes that [`Reader::check_body`] has passed, without checking
/// them again: nothing here fails. Bytes that were not checked give
/// empty strings and zeros where they run out or are not UTF-8, never a
/// panic.
#[derive(Debug, Clone, Copy)]
pub(crate) struct View<'a> {
    b: &'a [u8],
}

impl<'a> View<'a> {
    fn byte(&mut self) -> u8 {
        match self.b.split_first() {
            Some((v, rest)) => {
                self.b = rest;
                *v
            }
            None => 0,
        }
    }

    fn varint(&mut self) -> u64 {
        // Most numbers are lengths and counts below 128: one byte.
        if let Some((&b, rest)) = self.b.split_first()
            && b < 0x80
        {
            self.b = rest;
            return u64::from(b);
        }
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte();
            v |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                break;
            }
        }
        v
    }

    fn u32(&mut self) -> u32 {
        u32::try_from(self.varint()).unwrap_or(u32::MAX)
    }

    fn take(&mut self, n: u64) -> &'a str {
        let n = usize::try_from(n).map_or(self.b.len(), |n| n.min(self.b.len()));
        let (s, rest) = self.b.split_at(n);
        self.b = rest;
        std::str::from_utf8(s).unwrap_or_default()
    }

    fn string(&mut self) -> &'a str {
        let n = self.varint();
        self.take(n)
    }

    fn opt_string(&mut self) -> Option<&'a str> {
        match self.varint() {
            0 => None,
            n => Some(self.take(n - 1)),
        }
    }
}

/// A [`Segment`] read in place: its strings are those of the bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegmentRef<'a> {
    Text(&'a str),
    CData(&'a str),
    StartEntity(&'a str),
    EndEntity(&'a str),
    SkippedEntity(&'a str),
    XmlDeclaration {
        version: &'a str,
        encoding: Option<&'a str>,
        standalone: Option<bool>,
    },
    Doctype {
        name: &'a str,
        public_id: Option<&'a str>,
        system_id: Option<&'a str>,
        internal_subset: Option<&'a str>,
    },
}

impl<'a> SegmentRef<'a> {
    /// `segment`, with its strings borrowed.
    fn of(segment: &'a Segment) -> Self {
        match segment {
            Segment::Text(t) => Self::Text(t),
            Segment::CData(t) => Self::CData(t),
            Segment::StartEntity(n) => Self::StartEntity(n),
            Segment::EndEntity(n) => Self::EndEntity(n),
            Segment::SkippedEntity(n) => Self::SkippedEntity(n),
            Segment::XmlDeclaration(d) => Self::XmlDeclaration {
                version: &d.version,
                encoding: d.encoding.as_deref(),
                standalone: d.standalone,
            },
            Segment::Doctype(d) => Self::Doctype {
                name: &d.name,
                public_id: d.public_id.as_deref(),
                system_id: d.system_id.as_deref(),
                internal_subset: d.internal_subset.as_deref(),
            },
        }
    }

    /// Characters this segment adds to a text node's string value, as
    /// [`Segment::chars`].
    pub(crate) fn chars(&self) -> &'a str {
        match self {
            Self::Text(t) | Self::CData(t) => t,
            _ => "",
        }
    }

    /// The segment with strings of its own.
    fn to_segment(self) -> Segment {
        match self {
            Self::Text(t) => Segment::Text(t.to_owned()),
            Self::CData(t) => Segment::CData(t.to_owned()),
            Self::StartEntity(n) => Segment::StartEntity(n.to_owned()),
            Self::EndEntity(n) => Segment::EndEntity(n.to_owned()),
            Self::SkippedEntity(n) => Segment::SkippedEntity(n.to_owned()),
            Self::XmlDeclaration {
                version,
                encoding,
                standalone,
            } => Segment::XmlDeclaration(Box::new(XmlDeclaration {
                version: version.to_owned(),
                encoding: encoding.map(str::to_owned),
                standalone,
            })),
            Self::Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            } => Segment::Doctype(Box::new(Doctype {
                name: name.to_owned(),
                public_id: public_id.map(str::to_owned),
                system_id: system_id.map(str::to_owned),
                internal_subset: internal_subset.map(str::to_owned),
            })),
        }
    }
}

/// The segments of a text node or marker, one at a time: read in place
/// from stored bytes, or those of a record.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Segments<'a> {
    /// This many segments, at the start of the bytes.
    Stored { left: u64, view: View<'a> },
    /// The segments of a [`Body`].
    Built(&'a [Segment]),
}

impl<'a> Iterator for Segments<'a> {
    type Item = SegmentRef<'a>;

    fn next(&mut self) -> Option<SegmentRef<'a>> {
        let (left, v) = match self {
            Self::Built(segments) => {
                let (first, rest) = segments.split_first()?;
                *segments = rest;
                return Some(SegmentRef::of(first));
            }
            Self::Stored { left, view } => (left, view),
        };
        if *left == 0 || v.b.is_empty() {
            return None;
        }
        *left -= 1;
        Some(match v.byte() {
            S_TEXT => SegmentRef::Text(v.string()),
            S_CDATA => SegmentRef::CData(v.string()),
            S_START => SegmentRef::StartEntity(v.string()),
            S_END => SegmentRef::EndEntity(v.string()),
            S_SKIPPED => SegmentRef::SkippedEntity(v.string()),
            S_XMLDECL => SegmentRef::XmlDeclaration {
                version: v.string(),
                encoding: v.opt_string(),
                standalone: match v.byte() {
                    1 => Some(false),
                    2 => Some(true),
                    _ => None,
                },
            },
            S_DOCTYPE => SegmentRef::Doctype {
                name: v.string(),
                public_id: v.opt_string(),
                system_id: v.opt_string(),
                internal_subset: v.opt_string(),
            },
            // Not in bytes that were checked: nothing more can be read.
            _ => {
                *left = 0;
                return None;
            }
        })
    }
}

/// The namespace declarations of an element, one at a time: prefix
/// (`None` for the default namespace) and URI, read in place from stored
/// bytes, or those of a record.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Namespaces<'a> {
    /// This many declarations, at the start of the bytes.
    Stored { left: u64, view: View<'a> },
    /// The declarations of a [`Body`].
    Built(&'a [NsDecl]),
}

impl<'a> Iterator for Namespaces<'a> {
    type Item = (Option<&'a str>, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Built(declarations) => {
                let ((prefix, uri), rest) = declarations.split_first()?;
                *declarations = rest;
                Some((prefix.as_deref(), uri))
            }
            Self::Stored { left, view } => {
                if *left == 0 || view.b.is_empty() {
                    return None;
                }
                *left -= 1;
                Some((view.opt_string(), view.string()))
            }
        }
    }
}

/// A [`Body`] read in place from the bytes it is stored as, or borrowed
/// from a record: its strings are those of the bytes or the record, and
/// nothing is allocated.
#[derive(Debug, Clone, Copy)]
pub(crate) enum BodyRef<'a> {
    Document,
    Element {
        name: u32,
        namespaces: Namespaces<'a>,
        empty: bool,
    },
    Attribute {
        name: u32,
        value: &'a str,
        raw: Option<&'a str>,
        specified: bool,
    },
    Text(Segments<'a>),
    Comment(&'a str),
    Pi {
        target: &'a str,
        data: &'a str,
    },
    Marker {
        depth: u32,
        segments: Segments<'a>,
    },
}

impl<'a> BodyRef<'a> {
    /// `body`, with its strings borrowed.
    pub(crate) fn of(body: &'a Body) -> Self {
        match body {
            Body::Document => Self::Document,
            Body::Element {
                name,
                namespaces,
                empty,
            } => Self::Element {
                name: *name,
                namespaces: Namespaces::Built(namespaces),
                empty: *empty,
            },
            Body::Attribute {
                name,
                value,
                raw,
                specified,
            } => Self::Attribute {
                name: *name,
                value,
                raw: raw.as_deref(),
                specified: *specified,
            },
            Body::Text(segments) => Self::Text(Segments::Built(segments)),
            Body::Comment(c) => Self::Comment(c),
            Body::Pi { target, data } => Self::Pi { target, data },
            Body::Marker { depth, segments } => Self::Marker {
                depth: *depth,
                segments: Segments::Built(segments),
            },
        }
    }

    /// Reads the body of a record of `kind` from the start of `bytes`,
    /// which [`Reader::check_body`] has passed for that kind: what
    /// [`Reader::body`] builds from them, without building it.
    pub(crate) fn read(kind: u8, bytes: &'a [u8]) -> Self {
        let mut v = View { b: bytes };
        match kind {
            K_ELEMENT => {
                let name = v.u32();
                let left = v.varint();
                let namespaces = Namespaces::Stored { left, view: v };
                // The flag comes after the declarations.
                for _ in 0..left {
                    if v.b.is_empty() {
                        break;
                    }
                    v.opt_string();
                    v.string();
                }
                Self::Element {
                    name,
                    namespaces,
                    empty: v.byte() != 0,
                }
            }
            K_ATTRIBUTE => Self::Attribute {
                name: v.u32(),
                value: v.string(),
                raw: v.opt_string(),
                specified: v.byte() != 0,
            },
            K_TEXT => Self::Text(Segments::Stored {
                left: v.varint(),
                view: v,
            }),
            K_COMMENT => Self::Comment(v.string()),
            K_PI => Self::Pi {
                target: v.string(),
                data: v.string(),
            },
            K_MARKER => Self::Marker {
                depth: v.u32(),
                segments: Segments::Stored {
                    left: v.varint(),
                    view: v,
                },
            },
            _ => Self::Document,
        }
    }

    /// The body with strings of its own.
    pub(crate) fn to_body(self) -> Body {
        match self {
            Self::Document => Body::Document,
            Self::Element {
                name,
                namespaces,
                empty,
            } => Body::Element {
                name,
                namespaces: namespaces
                    .map(|(p, u)| (p.map(str::to_owned), u.to_owned()))
                    .collect(),
                empty,
            },
            Self::Attribute {
                name,
                value,
                raw,
                specified,
            } => Body::Attribute {
                name,
                value: value.to_owned(),
                raw: raw.map(str::to_owned),
                specified,
            },
            Self::Text(segments) => Body::Text(segments.map(SegmentRef::to_segment).collect()),
            Self::Comment(c) => Body::Comment(c.to_owned()),
            Self::Pi { target, data } => Body::Pi {
                target: target.to_owned(),
                data: data.to_owned(),
            },
            Self::Marker { depth, segments } => Body::Marker {
                depth,
                segments: segments.map(SegmentRef::to_segment).collect(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn records_round_trip() {
        let recs = vec![
            Record {
                label: None,
                body: Body::Marker {
                    depth: 0,
                    segments: vec![
                        Segment::XmlDeclaration(Box::new(XmlDeclaration {
                            version: "1.0".into(),
                            encoding: Some("UTF-8".into()),
                            standalone: Some(true),
                        })),
                        Segment::Doctype(Box::new(Doctype {
                            name: "TEI".into(),
                            public_id: None,
                            system_id: Some("tei.dtd".into()),
                            internal_subset: Some("<!ENTITY a 'b'>".into()),
                        })),
                    ],
                },
            },
            Record {
                label: Some(OrdPath::root()),
                body: Body::Document,
            },
            Record {
                label: Some(OrdPath::from_ordinals(&[1])),
                body: Body::Element {
                    name: 7,
                    namespaces: vec![(None, "urn:x".into()), (Some("p".into()), String::new())],
                    empty: false,
                },
            },
            Record {
                label: Some(OrdPath::from_ordinals(&[1, 1])),
                body: Body::Attribute {
                    name: 300,
                    value: "é".into(),
                    raw: Some("&eacute;".into()),
                    specified: true,
                },
            },
            Record {
                label: Some(OrdPath::from_ordinals(&[1, 3])),
                body: Body::Text(vec![
                    Segment::Text("Ha".into()),
                    Segment::StartEntity("eacute".into()),
                    Segment::Text("é".into()),
                    Segment::EndEntity("eacute".into()),
                    Segment::CData("<x>".into()),
                    Segment::SkippedEntity("ext".into()),
                ]),
            },
            Record {
                label: Some(OrdPath::from_ordinals(&[3])),
                body: Body::Pi {
                    target: "t".into(),
                    data: "d".into(),
                },
            },
            Record {
                label: Some(OrdPath::from_ordinals(&[5])),
                body: Body::Comment(" c ".into()),
            },
        ];
        let mut out = Vec::new();
        let mut prev: Option<OrdPath> = None;
        for r in &recs {
            encode(r, prev.as_ref(), &mut out);
            if r.label.is_some() {
                prev.clone_from(&r.label);
            }
        }
        let mut reader = Reader::new(&out);
        let mut back = Vec::new();
        while let Some(r) = reader.next_record().unwrap() {
            back.push(r);
        }
        assert_eq!(back, recs);
        // Filtered: each labeled record either built as in full, or
        // stepped over to its label, and the rest still read right.
        for pick in 0..4u32 {
            let mut asked = Vec::new();
            let mut keep = |l: &[u8], attribute: bool| {
                asked.push((OrdPath::from_bytes(l).unwrap(), attribute));
                (asked.len() as u32 + pick) % 3 == 0
            };
            let mut reader = Reader::new(&out);
            let mut got = Vec::new();
            while let Some(d) = reader.next_filtered(&mut keep).unwrap() {
                // A skipped record's label is the last one read.
                let skipped = reader.last_label().map(|l| OrdPath::from_bytes(l).unwrap());
                got.push((d, skipped));
            }
            assert_eq!(got.len(), recs.len());
            for ((d, skipped), r) in got.iter().zip(&recs) {
                match d {
                    Decoded::Kept(k) => assert_eq!(k, r),
                    Decoded::Skipped { attribute } => {
                        assert_eq!(skipped.as_ref(), r.label.as_ref());
                        assert_eq!(*attribute, matches!(r.body, Body::Attribute { .. }));
                    }
                }
            }
            // `keep` was asked about each labeled record, with its label.
            let labeled: Vec<_> = recs
                .iter()
                .filter_map(|r| {
                    let attribute = matches!(r.body, Body::Attribute { .. });
                    r.label.clone().map(|l| (l, attribute))
                })
                .collect();
            assert_eq!(asked, labeled);
        }
        // Truncated input is an error, never a panic.
        for cut in 0..out.len() {
            let mut reader = Reader::new(&out[..cut]);
            while let Ok(Some(_)) = reader.next_record() {}
            let mut reader = Reader::new(&out[..cut]);
            while let Ok(Some(kind)) = reader.next_head() {
                if reader.check_body(kind).is_err() {
                    break;
                }
            }
            let mut reader = Reader::new(&out[..cut]);
            while let Ok(Some(_)) = reader.next_filtered(&mut |_, _| false) {}
        }
    }
    use proptest::collection::vec;
    use proptest::prelude::*;

    /// ASCII, characters of two to four bytes, and characters markup
    /// escapes.
    fn text() -> impl Strategy<Value = String> {
        proptest::string::string_regex("[a-c <&\"é€😀]{0,9}").unwrap()
    }

    fn opt_text() -> impl Strategy<Value = Option<String>> {
        proptest::option::of(text())
    }

    fn segment() -> impl Strategy<Value = Segment> {
        prop_oneof![
            text().prop_map(Segment::Text),
            text().prop_map(Segment::CData),
            text().prop_map(Segment::StartEntity),
            text().prop_map(Segment::EndEntity),
            text().prop_map(Segment::SkippedEntity),
            (text(), opt_text(), proptest::option::of(any::<bool>())).prop_map(
                |(version, encoding, standalone)| {
                    Segment::XmlDeclaration(Box::new(XmlDeclaration {
                        version,
                        encoding,
                        standalone,
                    }))
                }
            ),
            (text(), opt_text(), opt_text(), opt_text()).prop_map(
                |(name, public_id, system_id, internal_subset)| {
                    Segment::Doctype(Box::new(Doctype {
                        name,
                        public_id,
                        system_id,
                        internal_subset,
                    }))
                }
            ),
        ]
    }

    /// A body of any kind, with name IDs and depths of one byte and more.
    fn body() -> impl Strategy<Value = Body> {
        let id = prop_oneof![0u32..200, any::<u32>()];
        prop_oneof![
            Just(Body::Document),
            (id.clone(), vec((opt_text(), text()), 0..4), any::<bool>()).prop_map(
                |(name, namespaces, empty)| Body::Element {
                    name,
                    namespaces,
                    empty,
                }
            ),
            (id.clone(), text(), opt_text(), any::<bool>()).prop_map(
                |(name, value, raw, specified)| Body::Attribute {
                    name,
                    value,
                    raw,
                    specified,
                }
            ),
            vec(segment(), 0..5).prop_map(Body::Text),
            text().prop_map(Body::Comment),
            (text(), text()).prop_map(|(target, data)| Body::Pi { target, data }),
            (id, vec(segment(), 0..5))
                .prop_map(|(depth, segments)| Body::Marker { depth, segments }),
        ]
    }

    fn name_of(body: &Body) -> Option<u32> {
        match body {
            Body::Element { name, .. } | Body::Attribute { name, .. } => Some(*name),
            _ => None,
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]

        /// A body is checked, built and read in place from the same
        /// bytes, to the same end, whatever follows it.
        #[test]
        fn a_body_is_read_in_place_as_it_is_built(
            body in body(),
            after in vec(any::<u8>(), 0..4),
        ) {
            let kind = kind_of(&body);
            let mut bytes = Vec::new();
            encode_body(&body, &mut bytes);
            let end = bytes.len();
            bytes.extend(&after);
            let mut checked = Reader::new(&bytes);
            prop_assert_eq!(checked.check_body(kind).unwrap(), name_of(&body));
            prop_assert_eq!(checked.position(), end);
            let mut built = Reader::new(&bytes);
            prop_assert_eq!(&built.body(kind).unwrap(), &body);
            prop_assert_eq!(built.position(), end);
            if kind != K_MARKER {
                let mut skipped = Reader::new(&bytes);
                skipped.skip_body(kind).unwrap();
                prop_assert_eq!(skipped.position(), end);
            }
            prop_assert_eq!(BodyRef::read(kind, &bytes).to_body(), body.clone());
            prop_assert_eq!(BodyRef::of(&body).to_body(), body);
        }

        /// Damaged bytes pass the check exactly when a body can be built
        /// from them, and then read in place as that body. Bytes that do
        /// not pass are read in place without a panic.
        #[test]
        fn checking_a_damaged_body_agrees_with_building_it(
            body in body(),
            other in proptest::option::weighted(0.2, 0u8..10),
            changes in vec((any::<prop::sample::Index>(), any::<u8>()), 0..3),
            cut in proptest::option::weighted(0.4, any::<prop::sample::Index>()),
        ) {
            let kind = other.unwrap_or(kind_of(&body));
            let mut bytes = Vec::new();
            encode_body(&body, &mut bytes);
            for (at, to) in changes {
                if !bytes.is_empty() {
                    let at = at.index(bytes.len());
                    bytes[at] = to;
                }
            }
            if let Some(cut) = cut {
                bytes.truncate(cut.index(bytes.len() + 1));
            }
            let mut checked = Reader::new(&bytes);
            let mut built = Reader::new(&bytes);
            match (checked.check_body(kind), built.body(kind)) {
                (Ok(name), Ok(body)) => {
                    prop_assert_eq!(name, name_of(&body));
                    prop_assert_eq!(checked.position(), built.position());
                    prop_assert_eq!(BodyRef::read(kind, &bytes).to_body(), body);
                }
                (Err(_), Err(_)) => {
                    let _ = BodyRef::read(kind, &bytes).to_body();
                }
                (c, b) => prop_assert!(false, "checked {c:?}, built {b:?}"),
            }
        }

        /// What reading a label tells about it (its parent's length, what
        /// it shares with the label before, whether it comes after it) is
        /// true, also when the label before shares less than it could
        /// have, down to the middle of an ordinal's code.
        #[test]
        fn a_label_read_tells_its_parent_and_its_order(
            steps in vec(
                (
                    any::<prop::sample::Index>(),
                    vec(prop_oneof![-3i64..12, -300i64..70_000], 0..3),
                    proptest::option::weighted(0.3, any::<prop::sample::Index>()),
                ),
                1..16,
            ),
        ) {
            // Each label keeps some of the ordinals of the one before.
            let mut labels: Vec<OrdPath> = Vec::new();
            let mut ordinals: Vec<i64> = Vec::new();
            let mut bytes = Vec::new();
            let mut most_shared = Vec::new();
            for (keep, more, less) in &steps {
                ordinals.truncate(keep.index(ordinals.len() + 1));
                ordinals.extend(more);
                let label = OrdPath::from_ordinals(&ordinals);
                let l = label.as_bytes();
                let most = labels.last().map_or(0, |p| {
                    p.as_bytes().iter().zip(l).take_while(|(a, b)| a == b).count()
                });
                let shared = less.map_or(most, |less| less.index(most + 1));
                most_shared.push(shared == most);
                bytes.push(K_COMMENT);
                put_varint(&mut bytes, shared as u64);
                put_varint(&mut bytes, (l.len() - shared) as u64);
                bytes.extend_from_slice(&l[shared..]);
                put_str(&mut bytes, "c");
                labels.push(label);
            }
            let mut reader = Reader::new(&bytes);
            for (i, label) in labels.iter().enumerate() {
                prop_assert_eq!(reader.next_head().unwrap(), Some(K_COMMENT));
                let got = reader.last_label_ref();
                prop_assert_eq!(got.bytes, label.as_bytes());
                prop_assert_eq!(got.parent, ordpath::parent_len(label.as_bytes()));
                prop_assert_eq!(reader.last_parent_len(), got.parent);
                match i.checked_sub(1).map(|p| &labels[p]) {
                    None => prop_assert!(got.shared == 0 && !got.follows),
                    Some(before) => {
                        prop_assert!(before.as_bytes().starts_with(&got.bytes[..got.shared]));
                        if got.follows {
                            prop_assert!(label > before);
                        }
                        // With all shared that can be, as records are
                        // written, the order is always told.
                        if most_shared[i] {
                            prop_assert_eq!(got.follows, label > before);
                        }
                    }
                }
                let alone = got.alone();
                prop_assert!(alone.shared == 0 && !alone.follows);
                prop_assert_eq!((alone.bytes, alone.parent), (got.bytes, got.parent));
                reader.check_body(K_COMMENT).unwrap();
            }
            prop_assert_eq!(reader.next_head().unwrap(), None);
        }
    }
}
