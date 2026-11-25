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

const K_DOCUMENT: u8 = 1;
const K_ELEMENT: u8 = 2;
const K_ATTRIBUTE: u8 = 3;
const K_TEXT: u8 = 4;
const K_COMMENT: u8 = 5;
const K_PI: u8 = 6;
const K_MARKER: u8 = 7;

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
    let kind = match &rec.body {
        Body::Document => K_DOCUMENT,
        Body::Element { .. } => K_ELEMENT,
        Body::Attribute { .. } => K_ATTRIBUTE,
        Body::Text(_) => K_TEXT,
        Body::Comment(_) => K_COMMENT,
        Body::Pi { .. } => K_PI,
        Body::Marker { .. } => K_MARKER,
    };
    out.push(kind);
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
    match &rec.body {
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
}

impl<'a> Reader<'a> {
    pub(crate) fn new(b: &'a [u8]) -> Self {
        Self {
            b,
            at: 0,
            prev: None,
            codes: Vec::new(),
        }
    }

    fn byte(&mut self) -> Result<u8> {
        let v = *self
            .b
            .get(self.at)
            .ok_or_else(|| corrupt("record ends early"))?;
        self.at += 1;
        Ok(v)
    }

    fn varint(&mut self) -> Result<u64> {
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
        let l = match &mut self.prev {
            Some(p) if shared <= p.len() => {
                p.truncate(shared);
                p
            }
            Some(_) => return Err(corrupt("label shares more than its predecessor")),
            None if shared == 0 => self.prev.insert(Vec::new()),
            None => return Err(corrupt("first label of a chunk shares a prefix")),
        };
        l.extend_from_slice(rest);
        // The codes wholly before `shared` were checked with the previous
        // label; the one `shared` may cut into, and those after, are new.
        let kept = self
            .codes
            .partition_point(|&c| c < shared)
            .saturating_sub(1);
        let mut at = self.codes.get(kept).copied().unwrap_or(0);
        self.codes.truncate(kept);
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
    fn skip_body(&mut self, kind: u8) -> Result<()> {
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
            while let Ok(Some(_)) = reader.next_filtered(&mut |_, _| false) {}
        }
    }
}
