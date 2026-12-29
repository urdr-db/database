//! A stored document read into memory for one snapshot: navigation for the
//! query engine ([`TreeSource`]) and the exact event stream it was stored
//! from.
//!
//! A document read from the store is held as the bytes its records are
//! stored as, with one small entry per node that says where the node's
//! record starts and how the node is linked to its neighbours. A name, a
//! text or an attribute value is read from those bytes when it is asked
//! for (decision `lazy-records`): reading a document builds no string and
//! no list per node. The records themselves
//! ([`StoredDocument::records`]) are built from the bytes the first time
//! they are asked for.
//!
//! A document that was just stored is held as the records it was stored
//! from, with the same entry per node, and reads its nodes from them.

use std::any::Any;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use urdr_xdm::{NodeKey, NodeKind, Place, QName as XQName, Scan, TreeId, TreeMark, TreeSource};
use urdr_xml_parse::{Attribute, AttributeType, Event, NamespaceDecl, QName, StartElement};
use urdr_xml_serialize::EventWriter;

use crate::error::{Result, corrupt};
use crate::names::Name;
use crate::ordpath::OrdPath;
use crate::record::{
    self, Body, BodyRef, K_ATTRIBUTE, K_COMMENT, K_DOCUMENT, K_ELEMENT, K_MARKER, K_PI, K_TEXT,
    LabelRef, Record, Segment, SegmentRef, Segments,
};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// A node: where its record is, its kind and name, and its neighbours.
/// Kept to 32 bytes, as a large document has millions of nodes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    /// Where the record is, shifted left by eight bits, and the record's
    /// kind in the low eight: the offset of its body in the document's
    /// bytes, or the place of the record among the document's records
    /// when the document holds those ([`StoredDocument::built`]).
    place: u64,
    /// For an element or attribute, which of the document's names
    /// ([`StoredDocument::used`]) is its name.
    name: u32,
    parent: Link,
    first_child: Link,
    next_sibling: Link,
    first_attr: Link,
    next_attr: Link,
}

impl Node {
    fn kind(&self) -> u8 {
        (self.place & 0xFF) as u8
    }

    fn at(&self) -> usize {
        usize::try_from(self.place >> 8).unwrap_or(usize::MAX)
    }
}

/// The offset `at` and the kind `kind` in one number: see [`Node::place`].
fn place(at: usize, kind: u8) -> Result<u64> {
    u64::try_from(at)
        .ok()
        .filter(|at| at >> 56 == 0)
        .map(|at| (at << 8) | u64::from(kind))
        .ok_or_else(|| corrupt("document too large"))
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

/// A marker record: how many nodes come before it, and where it is, as
/// a node says where its record is.
#[derive(Debug, Clone, Copy)]
struct Marker {
    before: u32,
    at: usize,
}

/// An element (or the document node) whose children are being linked:
/// its node index, its label, its last child and last attribute.
#[derive(Debug)]
struct Open {
    node: u32,
    label: OrdPath,
    last_child: Link,
    last_attr: Link,
}

/// Builds a [`StoredDocument`] from the heads of its records, given in
/// document order: for each, its kind, its label, and where it is: where
/// its body starts in the bytes the document will hold, which must have
/// passed [`Reader::check_body`](crate::record::Reader::check_body), or
/// its place among the records the document will hold.
#[derive(Debug)]
pub(crate) struct Builder {
    nodes: Vec<Node>,
    /// The label of each node; only the last node's when the labels are
    /// not kept, because the document will have them in its records.
    labels: Vec<OrdPath>,
    keep_labels: bool,
    markers: Vec<Marker>,
    stack: Vec<Open>,
    /// The dictionary IDs of the names the nodes use, in the order they
    /// first come: a node holds its name's place here.
    name_ids: Vec<u32>,
    /// Where each ID is in `name_ids`, plus one: a hash table with open
    /// addressing, of a power of two slots, at most half of them taken.
    name_slots: Vec<u32>,
}

impl Builder {
    /// A builder for a document of about `nodes` nodes, which keeps the
    /// nodes' labels if `keep_labels`.
    pub(crate) fn new(nodes: usize, keep_labels: bool) -> Self {
        Self {
            nodes: Vec::with_capacity(nodes),
            labels: Vec::with_capacity(if keep_labels { nodes } else { 1 }),
            keep_labels,
            markers: Vec::new(),
            stack: Vec::new(),
            name_ids: Vec::new(),
            name_slots: Vec::new(),
        }
    }

    /// The place in `name_ids` of the dictionary ID `id`, added if it is
    /// new. A document uses few names many times each, so finding one
    /// must be cheap: a multiplication and, mostly, one look.
    fn name(&mut self, id: u32) -> Result<u32> {
        if self.name_slots.len() < (self.name_ids.len() + 1) * 2 {
            let slots = (self.name_slots.len() * 2).max(16);
            self.name_slots = vec![0; slots];
            for (i, &id) in self.name_ids.iter().enumerate() {
                let mut at = slot(id, slots);
                while self.name_slots[at] != 0 {
                    at = (at + 1) & (slots - 1);
                }
                self.name_slots[at] = i as u32 + 1;
            }
        }
        let slots = self.name_slots.len();
        let mut at = slot(id, slots);
        loop {
            match self.name_slots[at] {
                0 => {
                    let place = u32::try_from(self.name_ids.len())
                        .ok()
                        .filter(|&n| n < u32::MAX - 1)
                        .ok_or_else(|| corrupt("too many names"))?;
                    self.name_ids.push(id);
                    self.name_slots[at] = place + 1;
                    return Ok(place);
                }
                n if self.name_ids.get(n as usize - 1) == Some(&id) => return Ok(n - 1),
                _ => at = (at + 1) & (slots - 1),
            }
        }
    }

    /// Whether no record was added.
    pub(crate) fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.markers.is_empty()
    }

    /// Adds a marker, which is at `at`.
    pub(crate) fn marker(&mut self, at: usize) -> Result<()> {
        let before = u32::try_from(self.nodes.len()).map_err(|_| corrupt("too many nodes"))?;
        self.markers.push(Marker { before, at });
        Ok(())
    }

    /// Adds a node of `kind` with the checked label `label`, the
    /// dictionary ID `name` of its name for an element or attribute, and
    /// its record at `at`. What `label` says about the label before it
    /// is said of the last node added.
    pub(crate) fn node(
        &mut self,
        kind: u8,
        label: LabelRef<'_>,
        name: Option<u32>,
        at: usize,
    ) -> Result<()> {
        let idx = u32::try_from(self.nodes.len())
            .ok()
            .filter(|&i| Link(i) != Link::NONE)
            .ok_or_else(|| corrupt("too many nodes"))?;
        let LabelRef {
            bytes,
            parent,
            shared,
            follows,
        } = label;
        if !follows && self.labels.last().is_some_and(|p| p.as_bytes() >= bytes) {
            return Err(corrupt("labels out of document order"));
        }
        let name = match name {
            Some(id) => self.name(id)?,
            None => u32::MAX,
        };
        // The open element that is the parent has the parent's label: of
        // that length, and the same bytes. Every open element's label
        // starts the last node's label, as does this label for `shared`
        // bytes: within them, the same length is the same label.
        while let Some(open) = self.stack.last() {
            if parent.is_some_and(|n| {
                let open = open.label.as_bytes();
                open.len() == n && (n <= shared || bytes.get(..n).is_some_and(|p| open == p))
            }) {
                break;
            }
            self.stack.pop();
        }
        let mut node = Node {
            place: place(at, kind)?,
            name,
            parent: Link::NONE,
            first_child: Link::NONE,
            next_sibling: Link::NONE,
            first_attr: Link::NONE,
            next_attr: Link::NONE,
        };
        match self.stack.last_mut() {
            None if self.nodes.is_empty() && kind == K_DOCUMENT => {}
            None => {
                let label = OrdPath::from_checked(bytes);
                return Err(corrupt(format!("node {label} has no parent")));
            }
            Some(open) => {
                node.parent = Link(open.node);
                let parent = &mut self.nodes[open.node as usize];
                if kind == K_ATTRIBUTE {
                    match open.last_attr.get() {
                        Some(_) => self.nodes[open.last_attr.0 as usize].next_attr = Link(idx),
                        None => parent.first_attr = Link(idx),
                    }
                    open.last_attr = Link(idx);
                } else {
                    match open.last_child.get() {
                        Some(_) => self.nodes[open.last_child.0 as usize].next_sibling = Link(idx),
                        None => parent.first_child = Link(idx),
                    }
                    open.last_child = Link(idx);
                }
            }
        }
        self.nodes.push(node);
        let label = OrdPath::from_checked(bytes);
        if kind == K_DOCUMENT || kind == K_ELEMENT {
            self.stack.push(Open {
                node: idx,
                label: label.clone(),
                last_child: Link::NONE,
                last_attr: Link::NONE,
            });
        }
        if !self.keep_labels {
            self.labels.clear();
        }
        self.labels.push(label);
        Ok(())
    }

    /// The dictionary IDs of the names the nodes use, each once.
    pub(crate) fn used_names(&self) -> &[u32] {
        &self.name_ids
    }

    /// The document `doc` of the records added, with the names
    /// [`used_names`](Self::used_names) lists: its records are `records`
    /// when the builder kept no labels, and their bodies are in `data`
    /// otherwise.
    fn document(
        self,
        doc: u64,
        data: Vec<u8>,
        records: Option<Vec<Record>>,
        names: HashMap<u32, Arc<Name>>,
    ) -> Result<StoredDocument> {
        if self.nodes.is_empty() {
            return Err(corrupt("document has no document node"));
        }
        let built = !self.keep_labels;
        if built != records.is_some() {
            return Err(corrupt("a document is built from bytes or from records"));
        }
        let used = self
            .name_ids
            .iter()
            .map(|id| {
                names.get(id).map(|n| {
                    let q = XQName::new(n.uri.as_deref(), n.prefix.as_deref(), &n.local);
                    (Arc::clone(n), q)
                })
            })
            .collect();
        Ok(StoredDocument {
            tree_id: TreeId::fresh(),
            version: doc,
            read: Arc::new(Read {
                doc,
                data,
                nodes: self.nodes,
                labels: if built { Vec::new() } else { self.labels },
                markers: self.markers,
                built,
                records: records.map(OnceLock::from).unwrap_or_default(),
                names,
                used,
            }),
            place: None,
            document_uri: None,
            partial: false,
            whole_parts: Arc::new([]),
            held: OnceLock::new(),
        })
    }
}

impl Builder {
    /// The document `doc` of the records added, whose bodies are in
    /// `data`, with the names [`used_names`](Self::used_names) lists.
    pub(crate) fn finish(
        self,
        doc: u64,
        data: Vec<u8>,
        names: HashMap<u32, Arc<Name>>,
    ) -> Result<StoredDocument> {
        self.document(doc, data, None, names)
    }
}

/// The slot of a table of `slots` slots, a power of two, where the search
/// for `id` starts.
fn slot(id: u32, slots: usize) -> usize {
    // The golden ratio's bits spread IDs that differ little, as
    // dictionary IDs do, over the slots.
    ((u64::from(id).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize) & (slots - 1)
}

/// One record of a document, read in place: a node with its index, or a
/// marker.
enum RecordRef<'a> {
    Node(usize, BodyRef<'a>),
    Marker(BodyRef<'a>),
}

/// A stored document, decoded. Node keys are positions in document order.
///
/// What was read is shared: [`again`](Self::again) gives the same document
/// as another tree, with an identity of its own, without reading or
/// copying it.
#[derive(Debug)]
pub struct StoredDocument {
    tree_id: TreeId,
    /// Where the tree stands among the trees of a query, for a document
    /// given a place ([`Self::at`]).
    place: Option<Place>,
    read: Arc<Read>,
    /// The version of the document this is ([`Self::version`]).
    version: u64,
    document_uri: Option<Arc<str>>,
    partial: bool,
    /// The nodes a document read for an edit has whole
    /// ([`Self::whole_parts`]).
    whole_parts: Arc<[OrdPath]>,
    /// What is kept until the tree is dropped
    /// ([`TreeSource::keep_until_dropped`]).
    held: OnceLock<Box<dyn Any + Send + Sync>>,
}

/// What a read gave of a document. Nothing in it changes once it is
/// built, apart from the records, which are made once when they are
/// asked for.
#[derive(Debug)]
struct Read {
    doc: u64,
    /// The bodies of the records as they are stored, at the offsets the
    /// nodes and markers give. What lies between them is not read. Empty
    /// for a document built from its records.
    data: Vec<u8>,
    nodes: Vec<Node>,
    /// The label of each node. Empty for a document built from its
    /// records, which have the labels.
    labels: Vec<OrdPath>,
    /// The marker records, in document order.
    markers: Vec<Marker>,
    /// Whether the document was built from its records: the nodes and
    /// markers then say where their records are in `records`, and are
    /// read from there.
    built: bool,
    /// The records: from the start for a document built from them, and
    /// otherwise once [`records`](Self::records) was asked for them.
    records: OnceLock<Vec<Record>>,
    names: HashMap<u32, Arc<Name>>,
    /// The names the nodes use, at the places the nodes hold
    /// ([`Node::name`]), each also as the query engine sees it, built
    /// once: [`TreeSource::name`] is asked for every node a path step
    /// tests, and building the name each time made up to four
    /// allocations. `None` for a name that is not in `names`.
    used: Vec<Option<(Arc<Name>, XQName)>>,
}

impl StoredDocument {
    /// The document `doc` of `records`, which use `names`.
    pub(crate) fn new(
        doc: u64,
        records: Vec<Record>,
        names: HashMap<u32, Arc<Name>>,
    ) -> Result<Self> {
        // The records stay as they are: the nodes say which is theirs.
        let mut builder = Builder::new(records.len(), false);
        for (at, r) in records.iter().enumerate() {
            match &r.label {
                Some(label) => {
                    let name = match &r.body {
                        Body::Element { name, .. } | Body::Attribute { name, .. } => Some(*name),
                        _ => None,
                    };
                    let kind = record::kind_of(&r.body);
                    builder.node(kind, LabelRef::of(label), name, at)?;
                }
                None => builder.marker(at)?,
            }
        }
        builder.document(doc, Vec::new(), Some(records), names)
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

    /// This document as one read in part for an edit, which has the
    /// subtrees of the nodes `tops` whole.
    pub(crate) fn with_whole_parts(mut self, tops: Vec<OrdPath>) -> Self {
        self.partial = true;
        self.whole_parts = tops.into();
        self
    }

    /// The nodes whose subtrees a document read by
    /// [`NodeStore::read_around`](crate::NodeStore::read_around) has
    /// whole, in document order; none is in another. Empty for a document
    /// read whole, and for one read in part only to look at.
    pub fn whole_parts(&self) -> &[OrdPath] {
        &self.whole_parts
    }

    /// The version of the document this is: the document's ID, unless
    /// [`with_version`](Self::with_version) set another.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// This document as version `version`. An edited document keeps its
    /// ID, so who stores documents that are edited keeps the number of
    /// the version beside each ([`NodeStore::store_version`]).
    ///
    /// [`NodeStore::store_version`]: crate::NodeStore::store_version
    #[must_use]
    pub fn with_version(mut self, version: u64) -> Self {
        self.version = version;
        self
    }

    /// Sets the document URI reported for the document node.
    #[must_use]
    pub fn with_document_uri(mut self, uri: impl Into<Arc<str>>) -> Self {
        self.document_uri = Some(uri.into());
        self
    }

    /// This document as the tree `mark` names, in place of the number it
    /// got when it was decoded: with the mark's place, if it has one, the
    /// document stands there among the trees of a query whenever it was
    /// read ([`TreeMark::at`]).
    #[must_use]
    pub fn at(mut self, mark: &TreeMark) -> Self {
        self.tree_id = mark.id();
        self.place = mark.place().cloned();
        self
    }

    /// The same document as a tree of its own: its nodes are other nodes
    /// than this document's (`is` is false between the two), and come
    /// after the nodes of every tree made before. Nothing is read or
    /// copied, the two share what was read.
    ///
    /// For a document kept between queries: each query gets its own
    /// document node, as if it had read the document itself, so the
    /// documents of one query stand in the order they were asked for.
    #[must_use]
    pub fn again(&self) -> Self {
        StoredDocument {
            tree_id: TreeId::fresh(),
            place: None,
            read: Arc::clone(&self.read),
            version: self.version,
            document_uri: self.document_uri.clone(),
            partial: self.partial,
            whole_parts: Arc::clone(&self.whole_parts),
            held: OnceLock::new(),
        }
    }

    /// The names the document uses, and maybe others, by dictionary ID.
    pub(crate) fn names(&self) -> &HashMap<u32, Arc<Name>> {
        &self.read.names
    }

    /// The document ID in the node store.
    pub fn doc_id(&self) -> u64 {
        self.read.doc
    }

    /// Number of XDM nodes (attributes included).
    pub fn node_count(&self) -> usize {
        self.read.nodes.len()
    }

    /// The records the nodes are read from, for a document built from
    /// its records; `None` for one whose nodes are read from its bytes,
    /// also once it has built its records.
    fn source(&self) -> Option<&[Record]> {
        if self.read.built {
            self.read.records.get().map(Vec::as_slice)
        } else {
            None
        }
    }

    /// The body of the record of `kind` at `at`, read in place.
    fn body_at(&self, kind: u8, at: usize) -> BodyRef<'_> {
        match self.source() {
            Some(records) => records
                .get(at)
                .map_or(BodyRef::Document, |r| BodyRef::of(&r.body)),
            None => BodyRef::read(kind, self.read.data.get(at..).unwrap_or_default()),
        }
    }

    /// The label of the node at place `n` in document order.
    fn label_at(&self, n: usize) -> Option<&OrdPath> {
        match self.source() {
            Some(records) => records.get(self.read.nodes.get(n)?.at())?.label.as_ref(),
            None => self.read.labels.get(n),
        }
    }

    /// The place in document order of the node labeled `label`.
    fn place_of(&self, label: &OrdPath) -> Option<usize> {
        let (mut from, mut to) = (0, self.read.nodes.len());
        while from < to {
            let mid = from + (to - from) / 2;
            match self.label_at(mid)?.cmp(label) {
                Ordering::Less => from = mid + 1,
                Ordering::Greater => to = mid,
                Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    /// The records in document order, each read in place.
    fn record_refs(&self) -> impl Iterator<Item = RecordRef<'_>> {
        let mut markers = self.read.markers.iter().peekable();
        let mut node = 0usize;
        std::iter::from_fn(move || {
            if let Some(m) = markers.next_if(|m| m.before as usize <= node) {
                return Some(RecordRef::Marker(self.body_at(K_MARKER, m.at)));
            }
            let n = self.read.nodes.get(node)?;
            node += 1;
            Some(RecordRef::Node(node - 1, self.body_at(n.kind(), n.at())))
        })
    }

    /// The records the document is made of, in document order. A
    /// document read from the store builds them the first time they are
    /// asked for, and keeps them.
    pub fn records(&self) -> &[Record] {
        self.read.records.get_or_init(|| {
            self.record_refs()
                .map(|r| match r {
                    RecordRef::Node(i, body) => Record {
                        label: self.read.labels.get(i).cloned(),
                        body: body.to_body(),
                    },
                    RecordRef::Marker(body) => Record {
                        label: None,
                        body: body.to_body(),
                    },
                })
                .collect()
        })
    }

    /// The ORDPATH label of a node.
    pub fn label(&self, node: NodeKey) -> Option<&OrdPath> {
        self.label_at(usize::try_from(node.0).ok()?)
    }

    /// The node with label `label`.
    pub fn find(&self, label: &OrdPath) -> Option<NodeKey> {
        self.place_of(label).map(|n| NodeKey(n as u64))
    }

    /// The record of the node labeled `label`.
    pub(crate) fn record(&self, label: &OrdPath) -> Option<&Record> {
        let n = self.place_of(label)?;
        if let Some(records) = self.source() {
            return records.get(self.read.nodes.get(n)?.at());
        }
        // The markers before the node come before its record.
        let markers = self
            .read
            .markers
            .partition_point(|m| m.before as usize <= n);
        self.records().get(n + markers)
    }

    fn node(&self, node: NodeKey) -> Option<&Node> {
        self.read.nodes.get(usize::try_from(node.0).ok()?)
    }

    /// The place after the last node of the subtree of the node at
    /// `n`: that of its next sibling, or of the next sibling of the
    /// nearest ancestor that has one, or the end of the document. `None`
    /// for an attribute, which has nothing below it, and for no node.
    fn subtree_end(&self, n: usize) -> Option<usize> {
        let mut at = n;
        let mut node = self.read.nodes.get(at)?;
        if node.kind() == K_ATTRIBUTE {
            return None;
        }
        loop {
            if let Some(next) = node.next_sibling.get() {
                // A sibling comes after the node and what is below it.
                return usize::try_from(next.0).ok().filter(|&next| next > n);
            }
            let Some(parent) = node.parent.get() else {
                return Some(self.read.nodes.len());
            };
            // A parent comes before its children, so this ends.
            let up = usize::try_from(parent.0).ok().filter(|&up| up < at)?;
            at = up;
            node = self.read.nodes.get(at)?;
        }
    }

    /// Whether the name of `n` has the namespace `namespace` (`""` for
    /// none) and the local part `local`, where they are given: an
    /// element's or attribute's name, or a processing instruction's
    /// target. Other nodes have no name.
    fn is_named(&self, n: &Node, namespace: Option<&str>, local: Option<&str>) -> bool {
        match n.kind() {
            K_ELEMENT | K_ATTRIBUTE => match self.read.used.get(n.name as usize) {
                Some(Some((_, q))) => {
                    local.is_none_or(|l| l == q.local_name())
                        && namespace.is_none_or(|ns| ns == q.namespace().unwrap_or(""))
                }
                _ => false,
            },
            K_PI => match self.body_at(K_PI, n.at()) {
                BodyRef::Pi { target, .. } => {
                    local.is_none_or(|l| l == target) && namespace.is_none_or(str::is_empty)
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn body(&self, node: NodeKey) -> Option<BodyRef<'_>> {
        self.node(node).map(|n| self.body_at(n.kind(), n.at()))
    }

    /// The name with dictionary ID `id`, if the document uses it.
    pub fn name_by_id(&self, id: u32) -> Option<&Name> {
        self.name_parts(id)
    }

    fn name_parts(&self, id: u32) -> Option<&Name> {
        self.read.names.get(&id).map(|n| &**n)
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
        for r in self.records() {
            events.push(r, &name, &mut out);
        }
        events.finish(&name, &mut out);
        out
    }

    /// The document as XML text, as stored in the sense of invariant 21:
    /// what `urdr_xml_serialize::write_events` makes of
    /// [`events`](Self::events), written from the stored bytes as they
    /// are, without a copy of every name and string in between.
    pub fn to_xml(&self) -> String {
        // Markup takes more room than its records, which seldom take
        // less than a dozen bytes each.
        let stored = self.read.data.len().max(self.read.nodes.len() * 12);
        let mut w = EventWriter::with_capacity(stored + stored / 2);
        // The open elements, by node and name (the place of the name in
        // `used`), and the element whose start tag is still open for its
        // attributes: node, name, and whether the tag is an
        // empty-element tag.
        let mut open: Vec<(usize, u32)> = Vec::new();
        let mut pending: Option<(usize, u32, bool)> = None;
        for r in self.record_refs() {
            if let RecordRef::Node(
                i,
                BodyRef::Attribute {
                    value,
                    raw,
                    specified,
                    ..
                },
            ) = r
            {
                // The attributes of an element follow it.
                if pending.is_some() {
                    let (prefix, local) = self.written_name(self.name_of(i));
                    w.attribute(prefix, local, value, raw, specified);
                }
                continue;
            }
            if let Some((node, name, empty)) = pending.take() {
                w.start_end(empty);
                open.push((node, name));
            }
            let (close_to, node, body) = match r {
                RecordRef::Marker(body) => {
                    let BodyRef::Marker { depth, .. } = body else {
                        continue;
                    };
                    (depth as usize, 0, body)
                }
                RecordRef::Node(_, BodyRef::Document) => continue,
                RecordRef::Node(i, body) => {
                    // The elements open inside the node's parent end
                    // before it; with no open parent, all of them do.
                    let parent = self.read.nodes.get(i).and_then(|n| n.parent.get());
                    let inside = open
                        .iter()
                        .rposition(|(n, _)| parent.is_some_and(|p| p.0 == *n as u64));
                    (inside.map_or(0, |i| i + 1), i, body)
                }
            };
            while open.len() > close_to {
                if let Some((_, name)) = open.pop() {
                    let (prefix, local) = self.written_name(name);
                    w.end_element(prefix, local);
                }
            }
            match body {
                BodyRef::Element {
                    namespaces, empty, ..
                } => {
                    let name = self.name_of(node);
                    let (prefix, local) = self.written_name(name);
                    w.start_element(prefix, local);
                    for (prefix, uri) in namespaces {
                        w.namespace(prefix, uri);
                    }
                    pending = Some((node, name, empty));
                }
                BodyRef::Text(segments) | BodyRef::Marker { segments, .. } => {
                    write_segments(segments, &mut w);
                }
                BodyRef::Comment(c) => w.comment(c),
                BodyRef::Pi { target, data } => w.processing_instruction(target, data),
                BodyRef::Document | BodyRef::Attribute { .. } => {}
            }
        }
        if let Some((node, name, empty)) = pending.take() {
            w.start_end(empty);
            open.push((node, name));
        }
        while let Some((_, name)) = open.pop() {
            let (prefix, local) = self.written_name(name);
            w.end_element(prefix, local);
        }
        w.finish()
    }

    /// Which of the names in `used` node `i` has.
    fn name_of(&self, i: usize) -> u32 {
        self.read.nodes.get(i).map_or(u32::MAX, |n| n.name)
    }

    /// The prefix and local part of the name at `place` in `used`, as a
    /// tag is written with them.
    fn written_name(&self, place: u32) -> (Option<&str>, &str) {
        match self.read.used.get(place as usize) {
            Some(Some((n, _))) => (n.prefix.as_deref(), &n.local),
            _ => (None, ""),
        }
    }
}

fn write_segments(segments: Segments<'_>, w: &mut EventWriter) {
    for s in segments {
        match s {
            SegmentRef::Text(t) => w.text(t),
            SegmentRef::CData(t) => w.cdata(t),
            SegmentRef::StartEntity(n) => w.start_entity(n),
            SegmentRef::EndEntity(_) => w.end_entity(),
            SegmentRef::SkippedEntity(n) => w.skipped_entity(n),
            SegmentRef::XmlDeclaration {
                version,
                encoding,
                standalone,
            } => w.xml_declaration(version, encoding, standalone),
            SegmentRef::Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            } => w.doctype(name, public_id, system_id, internal_subset),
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

    fn place(&self) -> Option<&Place> {
        self.place.as_ref()
    }

    fn keep_until_dropped(
        &self,
        held: Box<dyn Any + Send + Sync>,
    ) -> std::result::Result<(), Box<dyn Any + Send + Sync>> {
        self.held.set(held)
    }

    fn root(&self) -> NodeKey {
        NodeKey(0)
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        match self.node(node).map(Node::kind) {
            Some(K_ELEMENT) => NodeKind::Element,
            Some(K_ATTRIBUTE) => NodeKind::Attribute,
            Some(K_TEXT) => NodeKind::Text,
            Some(K_COMMENT) => NodeKind::Comment,
            Some(K_PI) => NodeKind::ProcessingInstruction,
            _ => NodeKind::Document,
        }
    }

    fn name(&self, node: NodeKey) -> Option<XQName> {
        let n = self.node(node)?;
        match n.kind() {
            K_ELEMENT | K_ATTRIBUTE => match self.read.used.get(n.name as usize) {
                Some(Some((_, q))) => Some(q.clone()),
                _ => None,
            },
            K_PI => match self.body_at(K_PI, n.at()) {
                BodyRef::Pi { target, .. } => Some(XQName::local(target)),
                _ => None,
            },
            _ => None,
        }
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        self.node(node)?.parent.get()
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        self.node(node)?.first_child.get()
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        self.node(node)?.next_sibling.get()
    }

    fn scans(&self) -> bool {
        true
    }

    /// The nodes are in document order, an element's attributes just
    /// after it, so what lies below `origin` is the list from the node
    /// after it up to where its subtree ends
    /// ([`subtree_end`](StoredDocument::subtree_end)): the scan reads
    /// that, with no step from one node's links to the next. A document
    /// read in part holds fewer nodes, in the same order.
    fn next_below(
        &self,
        origin: NodeKey,
        after: NodeKey,
        kind: Option<NodeKind>,
        namespace: Option<&str>,
        local: Option<&str>,
        limit: usize,
    ) -> Scan {
        let want = match kind {
            None => None,
            Some(NodeKind::Element) => Some(K_ELEMENT),
            Some(NodeKind::Text) => Some(K_TEXT),
            Some(NodeKind::Comment) => Some(K_COMMENT),
            Some(NodeKind::ProcessingInstruction) => Some(K_PI),
            // Attribute and namespace nodes are left out, and no document
            // node is below a node.
            Some(NodeKind::Attribute | NodeKind::Namespace | NodeKind::Document) => {
                return Scan::End;
            }
        };
        let (Ok(first), Ok(after)) = (usize::try_from(origin.0), usize::try_from(after.0)) else {
            return Scan::End;
        };
        let Some(end) = self.subtree_end(first) else {
            return Scan::End;
        };
        let start = after.max(first).saturating_add(1);
        if start >= end {
            return Scan::End;
        }
        let stop = end.min(start.saturating_add(limit.max(1)));
        let Some(nodes) = self.read.nodes.get(start..stop) else {
            return Scan::End;
        };
        let named = namespace.is_some() || local.is_some();
        let found = nodes.iter().position(|n| {
            let k = n.kind();
            want.map_or(k != K_ATTRIBUTE, |w| k == w)
                && (!named || self.is_named(n, namespace, local))
        });
        match found {
            Some(i) => Scan::Found(NodeKey((start + i) as u64)),
            None if stop == end => Scan::End,
            None => Scan::Paused(NodeKey((stop - 1) as u64)),
        }
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.node(node)?.first_attr.get()
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.node(node)?.next_attr.get()
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        if !matches!(self.body(node), Some(BodyRef::Element { .. })) {
            return Vec::new();
        }
        // Nearest declaration wins: walk up, keep the first seen per prefix.
        let mut seen: Vec<(&str, &str)> = Vec::new();
        let mut at = Some(node);
        while let Some(n) = at {
            if let Some(BodyRef::Element { namespaces, .. }) = self.body(n) {
                for (p, u) in namespaces {
                    let p = p.unwrap_or_default();
                    if !seen.iter().any(|(sp, _)| *sp == p) {
                        seen.push((p, u));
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
            out.push((Arc::from(p), Arc::from(u)));
        }
        out
    }

    fn string_value(&self, node: NodeKey) -> String {
        match self.body(node) {
            Some(BodyRef::Attribute { value, .. }) => value.to_owned(),
            Some(BodyRef::Text(segs)) => segs.map(|s| s.chars()).collect(),
            Some(BodyRef::Comment(c)) => c.to_owned(),
            Some(BodyRef::Pi { data, .. }) => data.to_owned(),
            Some(BodyRef::Document | BodyRef::Element { .. }) => {
                let Some(label) = self.label(node) else {
                    return String::new();
                };
                let after = usize::try_from(node.0).map_or(usize::MAX, |n| n.saturating_add(1));
                let mut out = String::new();
                for (at, n) in self.read.nodes.iter().enumerate().skip(after) {
                    if !self.label_at(at).is_some_and(|l| label.is_ancestor_of(l)) {
                        break;
                    }
                    if let BodyRef::Text(segs) = self.body_at(n.kind(), n.at()) {
                        for s in segs {
                            out.push_str(s.chars());
                        }
                    }
                }
                out
            }
            Some(BodyRef::Marker { .. }) | None => String::new(),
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use proptest::prelude::*;

    use super::*;
    use crate::record::{Reader, encode_body, kind_of, put_varint};

    /// Indexes the records in `bytes`, one chunk of a document, as a
    /// read does: with what the reader knows of each label when `hints`,
    /// and with nothing but the label otherwise, when the builder
    /// compares every label in full.
    fn index(bytes: &[u8], hints: bool) -> Result<Builder> {
        let mut builder = Builder::new(0, true);
        let mut reader = Reader::new(bytes);
        while let Some(kind) = reader.next_head()? {
            let at = reader.position();
            let name = reader.check_body(kind)?;
            if kind == K_MARKER {
                builder.marker(at)?;
                continue;
            }
            let label = reader.last_label_ref();
            let label = if hints { label } else { label.alone() };
            builder.node(kind, label, name, at)?;
        }
        Ok(builder)
    }

    /// Writes records as a chunk holds them. Each label shares with the
    /// one before all it can, or only the `less` first bytes of that.
    fn chunk(records: &[(OrdPath, Body, Option<prop::sample::Index>)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut prev: &[u8] = &[];
        for (label, body, less) in records {
            let l = label.as_bytes();
            let most = prev.iter().zip(l).take_while(|(a, b)| a == b).count();
            let shared = less.map_or(most, |less| less.index(most + 1));
            out.push(kind_of(body));
            put_varint(&mut out, shared as u64);
            put_varint(&mut out, (l.len() - shared) as u64);
            out.extend_from_slice(&l[shared..]);
            encode_body(body, &mut out);
            prev = l;
        }
        out
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]

        /// The builder links the nodes of a document the same way with
        /// and without what the reader tells it about each label, and
        /// refuses the same damaged documents: records out of order,
        /// records missing, labels that share less than they could.
        #[test]
        fn hints_change_nothing(
            nodes in proptest::collection::vec(
                (
                    any::<prop::sample::Index>(),
                    0u8..4,
                    any::<bool>(),
                    proptest::option::weighted(0.1, any::<prop::sample::Index>()),
                ),
                0..40,
            ),
            swap in proptest::option::weighted(
                0.2,
                (any::<prop::sample::Index>(), any::<prop::sample::Index>()),
            ),
            drop in proptest::option::weighted(0.2, any::<prop::sample::Index>()),
        ) {
            // A document in document order: each node is a child of an
            // open element, after that element's children so far.
            let mut records = vec![(OrdPath::root(), Body::Document, None)];
            // The open elements: their ordinals, and how many children.
            let mut open: Vec<(Vec<i64>, i64)> = vec![(Vec::new(), 0)];
            for (close, kind, caret, less) in nodes {
                open.truncate(1 + close.index(open.len()));
                let (parent, children) = open.last_mut().unwrap();
                let mut ordinals = parent.clone();
                if caret {
                    // A step put in between two siblings later.
                    ordinals.extend([2 * *children, 7]);
                } else {
                    ordinals.push(2 * *children + 1);
                }
                *children += 1;
                let name = u32::from(kind) * 1000 + ordinals.len() as u32;
                let body = match kind {
                    0 => Body::Element { name, namespaces: Vec::new(), empty: false },
                    1 => Body::Attribute {
                        name,
                        value: "v".into(),
                        raw: None,
                        specified: true,
                    },
                    2 => Body::Comment("c".into()),
                    _ => Body::Text(vec![Segment::Text("t".into())]),
                };
                records.push((OrdPath::from_ordinals(&ordinals), body, less));
                if kind == 0 {
                    open.push((ordinals, 0));
                }
            }
            let whole = swap.is_none() && drop.is_none();
            if let Some((a, b)) = swap {
                let (a, b) = (a.index(records.len()), b.index(records.len()));
                records.swap(a, b);
            }
            if let Some(d) = drop {
                records.remove(d.index(records.len()));
            }
            let bytes = chunk(&records);
            match (index(&bytes, true), index(&bytes, false)) {
                (Ok(hinted), Ok(plain)) => {
                    prop_assert_eq!(&hinted.nodes, &plain.nodes);
                    prop_assert_eq!(&hinted.labels, &plain.labels);
                    prop_assert_eq!(&hinted.name_ids, &plain.name_ids);
                    // Every node's parent has the label of its parent.
                    for (n, label) in plain.nodes.iter().zip(&plain.labels) {
                        let parent = n.parent.get().map(|p| plain.labels[p.0 as usize].clone());
                        prop_assert_eq!(parent, label.parent());
                        if matches!(n.kind(), K_ELEMENT | K_ATTRIBUTE) {
                            prop_assert!((n.name as usize) < plain.name_ids.len());
                        }
                    }
                }
                (Err(_), Err(_)) => prop_assert!(!whole),
                (hinted, plain) => {
                    prop_assert!(false, "with hints {hinted:?}, without {plain:?}");
                }
            }
        }
    }

    #[test]
    fn damaged_documents_are_refused() {
        let comment = || Body::Comment("c".into());
        let label = |o: &[i64]| OrdPath::from_ordinals(o);
        let element = Body::Element {
            name: 1,
            namespaces: Vec::new(),
            empty: false,
        };
        let refused = |records: &[(OrdPath, Body, Option<prop::sample::Index>)]| {
            let bytes = chunk(records);
            let hinted = index(&bytes, true).unwrap_err().to_string();
            assert_eq!(hinted, index(&bytes, false).unwrap_err().to_string());
            hinted
        };
        // The same label twice, and a label before the one before it.
        let twice = [
            (label(&[]), Body::Document, None),
            (label(&[1]), comment(), None),
            (label(&[1]), comment(), None),
        ];
        assert!(refused(&twice).contains("out of document order"));
        let back = [
            (label(&[]), Body::Document, None),
            (label(&[3]), comment(), None),
            (label(&[1]), comment(), None),
        ];
        assert!(refused(&back).contains("out of document order"));
        // A node whose parent is missing, or is not an element.
        let orphan = [
            (label(&[]), Body::Document, None),
            (label(&[1]), element.clone(), None),
            (label(&[3, 1]), comment(), None),
        ];
        assert!(refused(&orphan).contains("has no parent"));
        let under_comment = [
            (label(&[]), Body::Document, None),
            (label(&[1]), comment(), None),
            (label(&[1, 1]), comment(), None),
        ];
        assert!(refused(&under_comment).contains("has no parent"));
        // No document node first.
        let headless = [(label(&[1]), element, None)];
        assert!(refused(&headless).contains("has no parent"));
        let empty = Builder::new(0, true).finish(1, Vec::new(), HashMap::new());
        assert!(empty.unwrap_err().to_string().contains("no document node"));
    }

    #[test]
    fn names_keep_their_places() {
        let mut builder = Builder::new(0, true);
        // Thousands of IDs, near and far apart, each asked for often.
        let ids: Vec<u32> = (0..3000u32)
            .map(|i| i.wrapping_mul(2_654_435_761) % 5000 + (i % 3) * 0x4000_0000)
            .collect();
        let places: Vec<u32> = ids.iter().map(|&id| builder.name(id).unwrap()).collect();
        for (&id, &place) in ids.iter().zip(&places) {
            assert_eq!(builder.used_names()[place as usize], id);
            assert_eq!(builder.name(id).unwrap(), place);
        }
        let mut distinct = ids.clone();
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(builder.used_names().len(), distinct.len());
    }
}
