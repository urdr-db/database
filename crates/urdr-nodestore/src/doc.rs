//! A stored document read into memory for one snapshot: navigation for the
//! query engine ([`TreeSource`]) and the exact event stream it was stored
//! from.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{NodeKey, NodeKind, QName as XQName, TreeId, TreeSource};
use urdr_xml_parse::{Attribute, AttributeType, Event, NamespaceDecl, QName, StartElement};
use urdr_xml_serialize::EventWriter;

use crate::error::{Result, corrupt};
use crate::names::Name;
use crate::ordpath::OrdPath;
use crate::record::{Body, Record, Segment};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// A node's place in `records` and its neighbours. Kept to 24 bytes, as a
/// large document has millions of nodes.
#[derive(Debug, Clone, Default)]
struct Links {
    rec: u32,
    parent: Link,
    first_child: Link,
    next_sibling: Link,
    first_attr: Link,
    next_attr: Link,
}

/// A node index, or no node: half the size of an `Option<u32>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Link(u32);

impl Link {
    const NONE: Self = Self(u32::MAX);

    fn get(self) -> Option<NodeKey> {
        (self != Self::NONE).then_some(NodeKey(u64::from(self.0)))
    }
}

impl Default for Link {
    fn default() -> Self {
        Self::NONE
    }
}

/// An element (or the document node) whose children are being linked:
/// its label's bytes, node index, last child and last attribute.
type Open<'a> = (&'a [u8], u32, Option<u32>, Option<u32>);

/// A stored document, decoded. Node keys are positions in document order.
#[derive(Debug)]
pub struct StoredDocument {
    tree_id: TreeId,
    doc: u64,
    records: Vec<Record>,
    names: HashMap<u32, Arc<Name>>,
    /// Each name of `names` as the query engine sees it, built once:
    /// [`TreeSource::name`] is asked for every node a path step tests,
    /// and building the name each time made up to four allocations.
    qnames: HashMap<u32, XQName>,
    nodes: Vec<Links>,
    document_uri: Option<Arc<str>>,
    partial: bool,
}

impl StoredDocument {
    pub(crate) fn new(
        doc: u64,
        records: Vec<Record>,
        names: HashMap<u32, Arc<Name>>,
    ) -> Result<Self> {
        let mut nodes: Vec<Links> = Vec::with_capacity(records.len());
        // Open ancestors: (label, node index, last child, last attribute).
        let mut stack: Vec<Open<'_>> = Vec::new();
        let mut prev: Option<&OrdPath> = None;
        for (i, r) in records.iter().enumerate() {
            let Some(label) = &r.label else { continue };
            let idx = u32::try_from(nodes.len())
                .ok()
                .filter(|&i| Link(i) != Link::NONE)
                .ok_or_else(|| corrupt("too many nodes"))?;
            if prev.is_some_and(|p| p >= label) {
                return Err(corrupt("labels out of document order"));
            }
            prev = Some(label);
            let parent_label = label.parent_len().map(|n| &label.as_bytes()[..n]);
            while stack.last().is_some_and(|(l, ..)| Some(*l) != parent_label) {
                stack.pop();
            }
            let mut links = Links {
                rec: u32::try_from(i).map_err(|_| corrupt("too many records"))?,
                ..Links::default()
            };
            match stack.last_mut() {
                None if nodes.is_empty() && matches!(r.body, Body::Document) => {}
                None => return Err(corrupt(format!("node {label} has no parent"))),
                Some((_, p, last_child, last_attr)) => {
                    links.parent = Link(*p);
                    if matches!(r.body, Body::Attribute { .. }) {
                        match *last_attr {
                            Some(a) => nodes[a as usize].next_attr = Link(idx),
                            None => nodes[*p as usize].first_attr = Link(idx),
                        }
                        *last_attr = Some(idx);
                    } else {
                        match *last_child {
                            Some(c) => nodes[c as usize].next_sibling = Link(idx),
                            None => nodes[*p as usize].first_child = Link(idx),
                        }
                        *last_child = Some(idx);
                    }
                }
            }
            nodes.push(links);
            if matches!(r.body, Body::Document | Body::Element { .. }) {
                stack.push((label.as_bytes(), idx, None, None));
            }
        }
        if nodes.is_empty() {
            return Err(corrupt("document has no document node"));
        }
        let qnames = names
            .iter()
            .map(|(&id, n)| {
                let q = XQName::new(n.uri.as_deref(), n.prefix.as_deref(), &n.local);
                (id, q)
            })
            .collect();
        Ok(Self {
            tree_id: TreeId::fresh(),
            doc,
            records,
            names,
            qnames,
            nodes,
            document_uri: None,
            partial: false,
        })
    }

    pub(crate) fn into_partial(mut self) -> Self {
        self.partial = true;
        self
    }

    /// Whether this holds only part of the document, as read by
    /// [`NodeStore::read_partial`](crate::NodeStore::read_partial): the
    /// target nodes' subtrees and ancestors, without the other nodes.
    pub fn is_partial(&self) -> bool {
        self.partial
    }

    /// Sets the document URI reported for the document node.
    #[must_use]
    pub fn with_document_uri(mut self, uri: impl Into<Arc<str>>) -> Self {
        self.document_uri = Some(uri.into());
        self
    }

    /// The document ID in the node store.
    pub fn doc_id(&self) -> u64 {
        self.doc
    }

    /// Number of XDM nodes (attributes included).
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The records the document is made of, in document order.
    pub fn records(&self) -> &[Record] {
        &self.records
    }

    /// The ORDPATH label of a node.
    pub fn label(&self, node: NodeKey) -> Option<&OrdPath> {
        let l = self.nodes.get(usize::try_from(node.0).ok()?)?;
        self.records[l.rec as usize].label.as_ref()
    }

    /// The node with label `label`.
    pub fn find(&self, label: &OrdPath) -> Option<NodeKey> {
        self.nodes
            .binary_search_by(|n| {
                self.records[n.rec as usize]
                    .label
                    .as_ref()
                    .map_or(Ordering::Less, |l| l.cmp(label))
            })
            .ok()
            .map(|i| NodeKey(i as u64))
    }

    /// The record of the node labeled `label`.
    pub(crate) fn record(&self, label: &OrdPath) -> Option<&Record> {
        let NodeKey(n) = self.find(label)?;
        let links = self.nodes.get(usize::try_from(n).ok()?)?;
        self.records.get(links.rec as usize)
    }

    fn links(&self, node: NodeKey) -> Option<&Links> {
        self.nodes.get(usize::try_from(node.0).ok()?)
    }

    fn body(&self, node: NodeKey) -> Option<&Body> {
        self.links(node).map(|l| &self.records[l.rec as usize].body)
    }

    /// The name with dictionary ID `id`, if the document uses it.
    pub fn name_by_id(&self, id: u32) -> Option<&Name> {
        self.name_parts(id)
    }

    fn name_parts(&self, id: u32) -> Option<&Name> {
        self.names.get(&id).map(|n| &**n)
    }

    fn parse_qname(&self, id: u32) -> QName {
        match self.name_parts(id) {
            Some(n) => QName {
                prefix: n.prefix.clone(),
                local: n.local.clone(),
                uri: n.uri.clone(),
            },
            None => QName {
                prefix: None,
                local: String::new(),
                uri: None,
            },
        }
    }

    /// The parser events the document was stored from, exactly: what
    /// serializing it needs to give back the same markup (invariant 21).
    pub fn events(&self) -> Vec<Event> {
        let mut out = Vec::new();
        let mut events = RecordEvents::default();
        let name = |id| self.parse_qname(id);
        for r in &self.records {
            events.push(r, &name, &mut out);
        }
        events.finish(&name, &mut out);
        out
    }

    /// The document as XML text, as stored in the sense of invariant 21:
    /// what `urdr_xml_serialize::write_events` makes of
    /// [`events`](Self::events), written from the records as they are,
    /// without a copy of every name and string in between.
    pub fn to_xml(&self) -> String {
        // Markup takes more room than its records: a guess that saves
        // most of the regrowing, not a bound.
        let mut w = EventWriter::with_capacity(self.records.len().saturating_mul(24));
        // The open elements, by label and name, and the element whose
        // start tag is still open for its attributes: label, name, and
        // whether the tag is an empty-element tag.
        let mut open: Vec<(&[u8], u32)> = Vec::new();
        let mut pending: Option<(&[u8], u32, bool)> = None;
        for r in &self.records {
            if let Body::Attribute {
                name,
                value,
                raw,
                specified,
            } = &r.body
            {
                // The attributes of an element follow it.
                if pending.is_some() {
                    let (prefix, local) = self.written_name(*name);
                    w.attribute(prefix, local, value, raw.as_deref(), *specified);
                }
                continue;
            }
            if let Some((label, name, empty)) = pending.take() {
                w.start_end(empty);
                open.push((label, name));
            }
            let (close_to, label) = match (&r.label, &r.body) {
                (_, Body::Marker { depth, .. }) => (*depth as usize, &[][..]),
                (_, Body::Document) | (None, _) => continue,
                (Some(label), _) => {
                    let parent = label.parent_len().map(|n| &label.as_bytes()[..n]);
                    let inside = open.iter().rposition(|(l, _)| Some(*l) == parent);
                    (inside.map_or(0, |i| i + 1), label.as_bytes())
                }
            };
            while open.len() > close_to {
                if let Some((_, name)) = open.pop() {
                    let (prefix, local) = self.written_name(name);
                    w.end_element(prefix, local);
                }
            }
            match &r.body {
                Body::Element {
                    name,
                    namespaces,
                    empty,
                } => {
                    let (prefix, local) = self.written_name(*name);
                    w.start_element(prefix, local);
                    for (prefix, uri) in namespaces {
                        w.namespace(prefix.as_deref(), uri);
                    }
                    pending = Some((label, *name, *empty));
                }
                Body::Text(segments) | Body::Marker { segments, .. } => {
                    write_segments(segments, &mut w);
                }
                Body::Comment(c) => w.comment(c),
                Body::Pi { target, data } => w.processing_instruction(target, data),
                Body::Document | Body::Attribute { .. } => {}
            }
        }
        if let Some((label, name, empty)) = pending.take() {
            w.start_end(empty);
            open.push((label, name));
        }
        while let Some((_, name)) = open.pop() {
            let (prefix, local) = self.written_name(name);
            w.end_element(prefix, local);
        }
        w.finish()
    }

    /// The prefix and local part of the name with dictionary ID `id`, as
    /// a tag is written with them.
    fn written_name(&self, id: u32) -> (Option<&str>, &str) {
        self.name_parts(id)
            .map_or((None, ""), |n| (n.prefix.as_deref(), &n.local))
    }
}

fn write_segments(segments: &[Segment], w: &mut EventWriter) {
    for s in segments {
        match s {
            Segment::Text(t) => w.text(t),
            Segment::CData(t) => w.cdata(t),
            Segment::StartEntity(n) => w.start_entity(n),
            Segment::EndEntity(_) => w.end_entity(),
            Segment::SkippedEntity(n) => w.skipped_entity(n),
            Segment::XmlDeclaration(d) => {
                w.xml_declaration(&d.version, d.encoding.as_deref(), d.standalone);
            }
            Segment::Doctype(d) => w.doctype(
                &d.name,
                d.public_id.as_deref(),
                d.system_id.as_deref(),
                d.internal_subset.as_deref(),
            ),
        }
    }
}

/// Turns the records of a document, given in document order, into the
/// parser events it was stored from, a few records at a time: what
/// [`StoredDocument::events`] gives, for a document read a few chunks at
/// a time ([`NodeStore::read_next`](crate::NodeStore::read_next)).
#[derive(Debug, Default)]
pub struct RecordEvents {
    /// The open elements: label and name.
    open: Vec<(OrdPath, u32)>,
    /// An element whose attributes may follow, with its label and name.
    pending: Option<(StartElement, Option<(OrdPath, u32)>)>,
}

impl RecordEvents {
    /// Adds the events of record `r` to `out`. `name` gives the name with
    /// a dictionary ID.
    pub fn push(&mut self, r: &Record, name: &dyn Fn(u32) -> QName, out: &mut Vec<Event>) {
        if let Body::Attribute {
            name: n,
            value,
            raw,
            specified,
        } = &r.body
        {
            // The attributes of an element follow it.
            if let Some((start, _)) = &mut self.pending {
                let n = name(*n);
                // Stored records keep no DTD attribute types, so only
                // `xml:id` is known to be an ID.
                let declared = if n.prefix.as_deref() == Some("xml") && n.local == "id" {
                    AttributeType::Id
                } else {
                    AttributeType::default()
                };
                start.attributes.push(Attribute {
                    name: n,
                    value: value.clone(),
                    raw: raw.clone(),
                    specified: *specified,
                    declared,
                });
            }
            return;
        }
        self.flush(out);
        match (&r.label, &r.body) {
            (_, Body::Marker { depth, segments }) => {
                self.close_to(*depth as usize, name, out);
                push_segments(segments, out);
                return;
            }
            (_, Body::Document) | (None, _) => return,
            (Some(label), _) => {
                let parent = label.parent();
                while self
                    .open
                    .last()
                    .is_some_and(|(l, _)| Some(l) != parent.as_ref())
                {
                    if let Some((_, n)) = self.open.pop() {
                        out.push(Event::EndElement(name(n)));
                    }
                }
            }
        }
        match &r.body {
            Body::Element {
                name: n,
                namespaces,
                empty,
            } => {
                let start = StartElement {
                    name: name(*n),
                    attributes: Vec::new(),
                    namespaces: namespaces
                        .iter()
                        .map(|(p, u)| NamespaceDecl {
                            prefix: p.clone(),
                            uri: u.clone(),
                        })
                        .collect(),
                    empty: *empty,
                };
                self.pending = Some((start, r.label.clone().map(|l| (l, *n))));
            }
            Body::Text(segments) => push_segments(segments, out),
            Body::Comment(c) => out.push(Event::Comment(c.clone())),
            Body::Pi { target, data } => out.push(Event::ProcessingInstruction {
                target: target.clone(),
                data: data.clone(),
            }),
            Body::Document | Body::Attribute { .. } | Body::Marker { .. } => {}
        }
    }

    /// Adds the events that end the document to `out`: the end tags of
    /// the elements still open.
    pub fn finish(&mut self, name: &dyn Fn(u32) -> QName, out: &mut Vec<Event>) {
        self.flush(out);
        self.close_to(0, name, out);
    }

    /// Writes the start tag of the pending element.
    fn flush(&mut self, out: &mut Vec<Event>) {
        if let Some((start, open)) = self.pending.take() {
            out.push(Event::StartElement(start));
            if let Some(o) = open {
                self.open.push(o);
            }
        }
    }

    fn close_to(&mut self, depth: usize, name: &dyn Fn(u32) -> QName, out: &mut Vec<Event>) {
        while self.open.len() > depth {
            if let Some((_, n)) = self.open.pop() {
                out.push(Event::EndElement(name(n)));
            }
        }
    }
}

fn push_segments(segments: &[Segment], out: &mut Vec<Event>) {
    for s in segments {
        out.push(match s {
            Segment::Text(t) => Event::Text(t.clone()),
            Segment::CData(t) => Event::CData(t.clone()),
            Segment::StartEntity(n) => Event::StartEntity(n.clone()),
            Segment::EndEntity(n) => Event::EndEntity(n.clone()),
            Segment::SkippedEntity(n) => Event::SkippedEntity(n.clone()),
            Segment::XmlDeclaration(d) => Event::XmlDeclaration {
                version: d.version.clone(),
                encoding: d.encoding.clone(),
                standalone: d.standalone,
            },
            Segment::Doctype(d) => Event::Doctype {
                name: d.name.clone(),
                public_id: d.public_id.clone(),
                system_id: d.system_id.clone(),
                internal_subset: d.internal_subset.clone(),
            },
        });
    }
}

impl TreeSource for StoredDocument {
    fn tree_id(&self) -> TreeId {
        self.tree_id
    }

    fn root(&self) -> NodeKey {
        NodeKey(0)
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        match self.body(node) {
            Some(Body::Element { .. }) => NodeKind::Element,
            Some(Body::Attribute { .. }) => NodeKind::Attribute,
            Some(Body::Text(_)) => NodeKind::Text,
            Some(Body::Comment(_)) => NodeKind::Comment,
            Some(Body::Pi { .. }) => NodeKind::ProcessingInstruction,
            Some(Body::Document | Body::Marker { .. }) | None => NodeKind::Document,
        }
    }

    fn name(&self, node: NodeKey) -> Option<XQName> {
        match self.body(node)? {
            Body::Element { name, .. } | Body::Attribute { name, .. } => {
                self.qnames.get(name).cloned()
            }
            Body::Pi { target, .. } => Some(XQName::local(target)),
            _ => None,
        }
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        self.links(node)?.parent.get()
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        self.links(node)?.first_child.get()
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        self.links(node)?.next_sibling.get()
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.links(node)?.first_attr.get()
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.links(node)?.next_attr.get()
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        if !matches!(self.body(node), Some(Body::Element { .. })) {
            return Vec::new();
        }
        // Nearest declaration wins: walk up, keep the first seen per prefix.
        let mut seen: Vec<(String, String)> = Vec::new();
        let mut at = Some(node);
        while let Some(n) = at {
            if let Some(Body::Element { namespaces, .. }) = self.body(n) {
                for (p, u) in namespaces {
                    let p = p.clone().unwrap_or_default();
                    if !seen.iter().any(|(sp, _)| *sp == p) {
                        seen.push((p, u.clone()));
                    }
                }
            }
            at = self.parent(n);
        }
        let mut out: Vec<(Arc<str>, Arc<str>)> = vec![(Arc::from("xml"), Arc::from(XML_NS))];
        for (p, u) in seen {
            if p == "xml" || u.is_empty() {
                continue;
            }
            out.push((Arc::from(p.as_str()), Arc::from(u.as_str())));
        }
        out
    }

    fn string_value(&self, node: NodeKey) -> String {
        match self.body(node) {
            Some(Body::Attribute { value, .. }) => value.clone(),
            Some(Body::Text(segs)) => segs.iter().map(Segment::chars).collect(),
            Some(Body::Comment(c)) => c.clone(),
            Some(Body::Pi { data, .. }) => data.clone(),
            Some(Body::Document | Body::Element { .. }) => {
                let Some(label) = self.label(node) else {
                    return String::new();
                };
                let mut out = String::new();
                for l in &self.nodes[node.0 as usize + 1..] {
                    let r = &self.records[l.rec as usize];
                    if !r.label.as_ref().is_some_and(|x| label.is_ancestor_of(x)) {
                        break;
                    }
                    if let Body::Text(segs) = &r.body {
                        for s in segs {
                            out.push_str(s.chars());
                        }
                    }
                }
                out
            }
            Some(Body::Marker { .. }) | None => String::new(),
        }
    }

    fn base_uri(&self, _node: NodeKey) -> Option<Arc<str>> {
        self.document_uri.clone()
    }

    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        (node.0 == 0).then(|| self.document_uri.clone()).flatten()
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        a.0.cmp(&b.0)
    }
}
