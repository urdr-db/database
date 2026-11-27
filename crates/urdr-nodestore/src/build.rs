//! Turns parser events into records with ORDPATH labels.

use std::collections::HashMap;

use urdr_xml_parse::{
    ErrorKind, Event, Handler, NameRef, ParseOptions, Parser, StartTag, XmlError,
};

use crate::error::{NodeStoreError, Result};
use crate::names::Name;
use crate::ordpath::OrdPath;
use crate::record::{Body, Doctype, Record, Segment, XmlDeclaration};

fn bad(what: &str) -> NodeStoreError {
    NodeStoreError::BadEvents(what.to_owned())
}

/// `s` without spare capacity: the parser grows its strings as it reads,
/// and a document keeps millions of them until it is stored.
fn tight(mut s: String) -> String {
    s.shrink_to_fit();
    s
}

/// The most room the builder keeps for joining text between text nodes.
const KEEP_TEXT_ROOM: usize = 64 * 1024;

/// A name's prefix and namespace URI, and its ID.
type NameId = (Option<String>, Option<String>, u32);

struct Open {
    label: OrdPath,
    next: i64,
}

/// A document turned into records, before its names are interned: each
/// element and attribute record holds the index of its name in `names`,
/// which lists every name once, in order of first use.
#[derive(Debug)]
pub(crate) struct Built {
    pub(crate) records: Vec<Record>,
    pub(crate) names: Vec<Name>,
}

impl Built {
    /// Replaces each name index with `ids[index]`, the name's dictionary
    /// ID.
    pub(crate) fn resolve(&mut self, ids: &[u32]) -> Result<()> {
        for r in &mut self.records {
            if let Body::Element { name, .. } | Body::Attribute { name, .. } = &mut r.body {
                *name = *ids
                    .get(*name as usize)
                    .ok_or_else(|| bad("name not interned"))?;
            }
        }
        Ok(())
    }
}

/// Builds a document's records from its events, or from the parser's
/// borrowed tags and text as a [`Handler`] ([`feed`]), one piece at a
/// time, so the events need not all be in memory at once.
pub(crate) struct Builder {
    out: Vec<Record>,
    stack: Vec<Open>,
    pending: Vec<Segment>,
    /// Text read since the last segment in `pending`, joined; it becomes
    /// a segment of its own size when the next segment comes or the text
    /// node ends, so a text node costs one allocation for its characters.
    text: String,
    /// Whether `text` holds a piece of text, which may be empty.
    in_text: bool,
    names: Vec<Name>,
    /// The ID of each name met so far, by local name, then prefix and
    /// namespace: found from a borrowed name without a copy.
    ids: HashMap<String, Vec<NameId>>,
    /// How many of `names` [`take`](Self::take) has handed out.
    handed: usize,
}

impl Builder {
    pub(crate) fn new() -> Self {
        Self {
            out: vec![Record {
                label: Some(OrdPath::root()),
                body: Body::Document,
            }],
            stack: vec![Open {
                label: OrdPath::root(),
                next: 1,
            }],
            pending: Vec::new(),
            text: String::new(),
            in_text: false,
            names: Vec::new(),
            ids: HashMap::new(),
            handed: 0,
        }
    }

    /// How many records are finished and not taken yet.
    pub(crate) fn finished(&self) -> usize {
        self.out.len()
    }

    /// The records finished so far, and the names first used since the
    /// last take: a name's index is its position among every name handed
    /// out, in order. Records of an open element's text wait for its end.
    pub(crate) fn take(&mut self) -> Built {
        let names = self.names[self.handed..].to_vec();
        self.handed = self.names.len();
        Built {
            records: std::mem::take(&mut self.out),
            names,
        }
    }

    /// The index of `q` in the names seen so far, adding it if new.
    fn id(&mut self, q: NameRef<'_>) -> Result<u32> {
        let known = self.ids.get(q.local).and_then(|v| {
            v.iter()
                .find(|(p, u, _)| p.as_deref() == q.prefix && u.as_deref() == q.uri)
        });
        if let Some(&(_, _, id)) = known {
            return Ok(id);
        }
        let id = u32::try_from(self.names.len()).map_err(|_| bad("too many names"))?;
        let prefix = q.prefix.map(str::to_owned);
        let uri = q.uri.map(str::to_owned);
        self.names.push(Name {
            prefix: prefix.clone(),
            local: q.local.to_owned(),
            uri: uri.clone(),
        });
        self.ids
            .entry(q.local.to_owned())
            .or_default()
            .push((prefix, uri, id));
        Ok(id)
    }

    /// Adds a start tag.
    fn start(&mut self, se: &StartTag<'_>) -> Result<()> {
        self.flush()?;
        let label = self.next_label()?;
        let name = self.id(se.name)?;
        self.out.push(Record {
            label: Some(label.clone()),
            body: Body::Element {
                name,
                namespaces: se
                    .namespaces
                    .iter()
                    .map(|n| (n.prefix.map(str::to_owned), n.uri.to_owned()))
                    .collect(),
                empty: se.empty,
            },
        });
        let mut ord = 1i64;
        for a in se.attributes {
            let name = self.id(a.name)?;
            self.out.push(Record {
                label: Some(label.child(ord)),
                body: Body::Attribute {
                    name,
                    value: (*a.value).to_owned(),
                    raw: a.raw.as_deref().map(str::to_owned),
                    specified: a.specified,
                },
            });
            ord += 2;
        }
        self.stack.push(Open { label, next: ord });
        Ok(())
    }

    /// Adds an end tag.
    fn end(&mut self) -> Result<()> {
        self.flush()?;
        if self.stack.len() < 2 {
            return Err(bad("end tag without a start tag"));
        }
        self.stack.pop();
        Ok(())
    }

    /// Adds a piece of text, joined to the text just before it.
    fn text(&mut self, t: &str) {
        self.text.push_str(t);
        self.in_text = true;
    }

    /// Moves the text read so far into `pending`, as a segment without
    /// spare room.
    fn end_text(&mut self) {
        if self.in_text {
            self.pending
                .push(Segment::Text(String::from(self.text.as_str())));
            self.text.clear();
            self.in_text = false;
            // A very long text does not keep its room after it ends.
            if self.text.capacity() > KEEP_TEXT_ROOM {
                self.text = String::new();
            }
        }
    }

    /// Adds a segment that is not text.
    fn segment(&mut self, s: Segment) {
        self.end_text();
        self.pending.push(s);
    }

    fn next_label(&mut self) -> Result<OrdPath> {
        let top = self.stack.last_mut().ok_or_else(|| bad("no open node"))?;
        let l = top.label.child(top.next);
        top.next = top
            .next
            .checked_add(2)
            .ok_or_else(|| bad("too many children"))?;
        Ok(l)
    }

    fn flush(&mut self) -> Result<()> {
        self.end_text();
        if self.pending.is_empty() {
            return Ok(());
        }
        // Copied out without spare room, keeping `pending`'s for the next
        // node: most text nodes have one segment, and a large document
        // has millions of them.
        let mut segments = Vec::with_capacity(self.pending.len());
        segments.append(&mut self.pending);
        let depth = self.stack.len() - 1;
        let has_chars = segments.iter().any(|s| !s.chars().is_empty());
        if has_chars && depth > 0 {
            let label = self.next_label()?;
            self.out.push(Record {
                label: Some(label),
                body: Body::Text(segments),
            });
        } else {
            self.out.push(Record {
                label: None,
                body: Body::Marker {
                    depth: u32::try_from(depth).map_err(|_| bad("too deep"))?,
                    segments,
                },
            });
        }
        Ok(())
    }

    /// Adds the next event.
    pub(crate) fn push(&mut self, e: Event) -> Result<()> {
        match e {
            Event::XmlDeclaration {
                version,
                encoding,
                standalone,
            } => self.segment(Segment::XmlDeclaration(Box::new(XmlDeclaration {
                version,
                encoding,
                standalone,
            }))),
            Event::Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            } => self.segment(Segment::Doctype(Box::new(Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            }))),
            Event::Text(t) => self.text(&t),
            Event::CData(t) => self.segment(Segment::CData(tight(t))),
            Event::StartEntity(n) => self.segment(Segment::StartEntity(n)),
            Event::EndEntity(n) => self.segment(Segment::EndEntity(n)),
            Event::SkippedEntity(n) => self.segment(Segment::SkippedEntity(n)),
            Event::StartElement(se) => {
                let attributes: Vec<_> = se
                    .attributes
                    .iter()
                    .map(urdr_xml_parse::Attribute::as_attribute_ref)
                    .collect();
                let namespaces: Vec<_> = se
                    .namespaces
                    .iter()
                    .map(|n| urdr_xml_parse::NamespaceRef {
                        prefix: n.prefix.as_deref(),
                        uri: &n.uri,
                    })
                    .collect();
                self.start(&StartTag {
                    name: se.name.as_name_ref(),
                    attributes: &attributes,
                    namespaces: &namespaces,
                    empty: se.empty,
                })?;
            }
            Event::EndElement(_) => self.end()?,
            Event::Comment(c) => {
                self.flush()?;
                let label = self.next_label()?;
                self.out.push(Record {
                    label: Some(label),
                    body: Body::Comment(c),
                });
            }
            Event::ProcessingInstruction { target, data } => {
                self.flush()?;
                let label = self.next_label()?;
                self.out.push(Record {
                    label: Some(label),
                    body: Body::Pi { target, data },
                });
            }
        }
        Ok(())
    }

    /// The records not taken yet, once every event is in.
    pub(crate) fn finish(mut self) -> Result<Built> {
        self.flush()?;
        if self.stack.len() != 1 {
            return Err(bad("unclosed element"));
        }
        Ok(self.take())
    }
}

/// Builds the records of a document from a copy of its events.
pub(crate) fn build(events: &[Event]) -> Result<Built> {
    let mut b = Builder::new();
    for e in events {
        b.push(e.clone())?;
    }
    b.finish()
}

/// Parses `xml` (namespaces on, no external entities) into records,
/// with the parser's borrowed tags and text ([`Parser::read`]).
pub(crate) fn build_xml(xml: &[u8]) -> Result<Built> {
    let mut parser = Parser::from_bytes(xml, ParseOptions::default())?;
    let mut b = Builder::new();
    while feed(&mut parser, &mut b)? {}
    b.finish()
}

/// Reads the next piece of the document into `builder`, as
/// [`Parser::read`] does; `false` at the end of the document.
///
/// # Errors
/// The parser's error, or the builder's.
pub(crate) fn feed(parser: &mut Parser<'_>, builder: &mut Builder) -> Result<bool> {
    let mut fed = Fed {
        builder,
        error: None,
    };
    match parser.read(&mut fed) {
        Ok(more) => Ok(more),
        Err(e) => Err(fed.error.take().unwrap_or(NodeStoreError::Xml(e))),
    }
}

/// A [`Builder`] as a [`Handler`]: a builder's own error is kept here,
/// and the parser stopped with a placeholder error.
struct Fed<'b> {
    builder: &'b mut Builder,
    error: Option<NodeStoreError>,
}

impl Fed<'_> {
    fn keep(&mut self, r: Result<()>) -> std::result::Result<(), XmlError> {
        r.map_err(|e| {
            let message = e.to_string();
            self.error = Some(e);
            XmlError::new(ErrorKind::Limit, message)
        })
    }
}

impl Handler for Fed<'_> {
    fn start_element(&mut self, start: &StartTag<'_>) -> std::result::Result<(), XmlError> {
        let r = self.builder.start(start);
        self.keep(r)
    }

    fn end_element(&mut self, _name: &NameRef<'_>) -> std::result::Result<(), XmlError> {
        let r = self.builder.end();
        self.keep(r)
    }

    fn text(&mut self, text: &str) -> std::result::Result<(), XmlError> {
        self.builder.text(text);
        Ok(())
    }

    fn event(
        &mut self,
        event: Event,
        _location: Option<&str>,
    ) -> std::result::Result<(), XmlError> {
        let r = self.builder.push(event);
        self.keep(r)
    }
}

/// Gives the records of a new version of a document their labels (U-03).
/// `records` come from [`build`], whose fresh labels only give the tree's
/// shape here. `kept` has one entry per node after the document node, in
/// document order: the label the node keeps from the old version, or
/// `None` for a new node.
///
/// A kept node must be a child of its parent's label, after its kept
/// siblings; a new node's children are new as well. New nodes take
/// [`OrdPath::between`] labels stamped with `stamp` among kept siblings,
/// and fresh odd ordinals under a new parent, as at load time.
pub(crate) fn relabel(records: &mut [Record], kept: &[Option<OrdPath>], stamp: u64) -> Result<()> {
    // Record index of each node, its parent node and its children, read
    // from the fresh labels.
    let mut recs: Vec<usize> = Vec::new();
    let mut children: Vec<Vec<usize>> = Vec::new();
    let mut stack: Vec<(usize, &OrdPath)> = Vec::new();
    for (i, r) in records.iter().enumerate() {
        let Some(l) = &r.label else { continue };
        let n = recs.len();
        recs.push(i);
        children.push(Vec::new());
        while stack.last().is_some_and(|(_, p)| !p.is_parent_of(l)) {
            stack.pop();
        }
        if let Some(&(p, _)) = stack.last() {
            children[p].push(n);
        } else if n > 0 {
            return Err(bad("a node outside the document"));
        }
        stack.push((n, l));
    }
    if recs.len() != kept.len() + 1 {
        return Err(bad(&format!(
            "{} kept labels for {} nodes",
            kept.len(),
            recs.len().saturating_sub(1)
        )));
    }
    let keeps = |n: usize| {
        if n == 0 {
            Some(OrdPath::root())
        } else {
            kept[n - 1].clone()
        }
    };
    let mut labels: Vec<Option<OrdPath>> = vec![None; recs.len()];
    labels[0] = Some(OrdPath::root());
    let no_room = || bad("no room for a new label");
    for n in 0..recs.len() {
        let Some(parent) = labels[n].clone() else {
            return Err(bad("a node without a label"));
        };
        if keeps(n).is_none() {
            let mut ord = 1i64;
            for &c in &children[n] {
                if kept[c - 1].is_some() {
                    return Err(bad("a kept node inside a new one"));
                }
                labels[c] = Some(parent.child(ord));
                ord = ord.checked_add(2).ok_or_else(no_room)?;
            }
            continue;
        }
        let mut left: Option<OrdPath> = None;
        let mut run: Vec<usize> = Vec::new();
        let place = |run: &mut Vec<usize>,
                     left: Option<&OrdPath>,
                     right: Option<&OrdPath>,
                     labels: &mut [Option<OrdPath>]|
         -> Result<()> {
            if run.is_empty() {
                return Ok(());
            }
            let new = parent
                .between(left, right, stamp, run.len())
                .ok_or_else(no_room)?;
            for (&c, l) in run.iter().zip(new) {
                labels[c] = Some(l);
            }
            run.clear();
            Ok(())
        };
        for &c in &children[n] {
            match &kept[c - 1] {
                None => run.push(c),
                Some(k) => {
                    if !parent.is_parent_of(k) {
                        return Err(bad(&format!("kept label {k} is not a child of {parent}")));
                    }
                    if left.as_ref().is_some_and(|l| l >= k) {
                        return Err(bad(&format!("kept label {k} is out of order")));
                    }
                    place(&mut run, left.as_ref(), Some(k), &mut labels)?;
                    labels[c] = Some(k.clone());
                    left = Some(k.clone());
                }
            }
        }
        place(&mut run, left.as_ref(), None, &mut labels)?;
    }
    for (n, l) in labels.into_iter().enumerate() {
        records[recs[n]].label = l;
    }
    Ok(())
}
