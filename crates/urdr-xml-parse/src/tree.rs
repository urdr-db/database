//! An immutable in-memory XDM tree built from parser events (P1-01).
//!
//! [`Tree`] holds one document as a flat table of nodes in document order:
//! the document node first, then each element followed by its attributes
//! and then its children. A node's [`NodeKey`] is its index in that table,
//! so comparing keys gives document order, and the nodes below a node are
//! exactly the indices up to its last descendant.
//!
//! The tree implements [`TreeSource`], so its nodes can be queried. It is
//! used for `fn:doc`, `fn:parse-xml`, constructed nodes and test source
//! documents; stored documents use the node store instead.
//!
//! What the tree keeps is what XDM sees, not what the author typed: entity
//! references are expanded, CDATA sections become text, adjacent text is
//! merged into one text node and the document type declaration is dropped,
//! apart from the unparsed entities it declares, which the document node
//! keeps (`TreeSource::unparsed_entity`).
//! Lossless storage (invariant 21) is the node store's job.
//!
//! Namespace nodes are not materialized; the in-scope namespaces of an
//! element are available through [`TreeSource::in_scope_namespaces`].

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{
    NodeHandle, NodeKey, NodeKind, QName, Scan, TreeId, TreeMark, TreeSource, XML_NAMESPACE,
};

use crate::error::{ErrorKind, XmlError};
use crate::{AttributeType, Event, ParseOptions, Parser};

/// The XML namespace, bound to the `xml` prefix in every element.
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// A name the builder has made: the namespace URI and prefix it was made
/// for, and its place among the tree's names ([`Names`]).
type Named = (Option<String>, Option<String>, u32);

/// A namespace binding: `(prefix, uri)`.
type Binding = (Arc<str>, Arc<str>);

/// Marks "no node" in the link fields.
const NONE: u32 = u32::MAX;

/// A table of fewer nodes than this grows by doubling, whatever is known
/// of the document ([`TreeBuilder::progress`]): too few nodes say little
/// about the rest.
const SMALL_TABLE: usize = 4096;

/// How many names a builder keeps at hand ([`recent_slot`]); a power of
/// two.
const RECENT_NAMES: usize = 64;

/// Where a builder keeps a name at hand: a number below
/// [`RECENT_NAMES`] made of the local name's length and its first and
/// last bytes, which tells most names of a document apart. Two names
/// with one number take the place in turn, and are then found by the
/// table of all names.
fn recent_slot(local: &str) -> usize {
    let bytes = local.as_bytes();
    let first = bytes.first().copied().unwrap_or(0) as usize;
    let last = bytes.last().copied().unwrap_or(0) as usize;
    (bytes.len() * 31 + first * 7 + last) & (RECENT_NAMES - 1)
}

/// Whether two strings are one string in memory, or both absent: then
/// they are equal, and nothing of them was read to know it.
fn one_string(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => std::ptr::eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// Whether two names are one name in memory: the parts of both lie at
/// the same places. Two copies of one [`QName`] are, and a builder asks
/// this before it compares the parts of a name with those it holds. Two
/// equal names made apart are not, and are found by their parts.
fn one_name(a: &QName, b: &QName) -> bool {
    std::ptr::eq(a.local_name(), b.local_name())
        && one_string(a.namespace(), b.namespace())
        && one_string(a.prefix(), b.prefix())
}

/// A table with room for no more nodes than this is nearly full: one
/// event seldom adds more (an element and its attributes).
const NEARLY_FULL: usize = 256;

/// The size of a block of values. The first block of a tree grows to it
/// as a string does, so a small tree has a small block; a block that
/// has reached it is not made larger, and the next value starts another:
/// the values of a large tree are never copied to make room, and no
/// block is left more than a value short of full. A value longer than
/// this has a block of its own. Larger blocks gain nothing and cost
/// memory: the allocator gives a block of a megabyte more room than it
/// asks for.
const BLOCK: usize = 64 << 10;

/// How many names lie in the tree itself ([`Names`]), and how many a
/// builder looks through one by one before it keeps a table of them.
const INLINE_NAMES: usize = 4;

/// The names of a tree's nodes: a node holds the place of its name here,
/// not the name, so a document has each of its names once. The first few
/// lie in the tree itself and the others in a list, so a small tree, such
/// as an element a query constructs, has no list.
#[derive(Debug, Default)]
struct Names {
    first: [Option<QName>; INLINE_NAMES],
    more: Vec<QName>,
}

impl Names {
    /// The name at `index`; none at [`NONE`].
    #[inline]
    fn get(&self, index: u32) -> Option<&QName> {
        let index = index as usize;
        match self.first.get(index) {
            Some(name) => name.as_ref(),
            None => self.more.get(index - INLINE_NAMES),
        }
    }

    /// Adds a name; its place.
    fn push(&mut self, name: QName) -> Result<u32, XmlError> {
        if let Some((at, free)) = (self.first.iter_mut().enumerate()).find(|(_, n)| n.is_none()) {
            *free = Some(name);
            return u32::try_from(at).map_err(|_| too_large());
        }
        let at = u32::try_from(INLINE_NAMES + self.more.len())
            .ok()
            .filter(|i| *i != NONE)
            .ok_or_else(too_large)?;
        self.more.push(name);
        Ok(at)
    }
}

/// One node. A node takes 32 bytes: a tree has one for every node of its
/// document, and reading a large document is in good part writing them.
#[derive(Debug, Clone, Copy)]
struct Node {
    /// The place of the node's name among the tree's names ([`Names`]),
    /// or [`NONE`] for a node without one.
    name: u32,
    /// Three numbers that say one thing of a node that holds nodes (a
    /// document or an element) and another of every other node, since no
    /// node needs both.
    ///
    /// Of a document or element: its first child, its first attribute,
    /// and the place of its namespace declarations in the tree's table
    /// of declarations, each or [`NONE`]. Few elements have declarations.
    ///
    /// Of a text, attribute, comment, processing-instruction or
    /// namespace node, its value: the block of the tree's values it is
    /// in, where it starts there, and its length in bytes. The values of
    /// a tree are a few long strings, not a string for each node.
    data: [u32; 3],
    parent: u32,
    /// Next sibling; for attributes, the next attribute.
    next: u32,
    /// Index of the last node below this one (itself for leaves).
    last_descendant: u32,
    kind: NodeKind,
    /// For attributes: the declared type, for `fn:id` and `fn:idref`.
    declared: AttributeType,
    /// For text: serialize without escaping (`disable-output-escaping`).
    unescaped: bool,
}

const _: () = assert!(std::mem::size_of::<Node>() == 32);

impl Node {
    fn new(kind: NodeKind, parent: u32) -> Self {
        let holds_nodes = matches!(kind, NodeKind::Document | NodeKind::Element);
        Self {
            kind,
            parent,
            next: NONE,
            last_descendant: NONE,
            name: NONE,
            data: if holds_nodes { [NONE; 3] } else { [0; 3] },
            declared: AttributeType::Cdata,
            unescaped: false,
        }
    }

    /// Whether the node is a document or an element: what [`Self::data`]
    /// says of it.
    #[inline]
    fn holds_nodes(&self) -> bool {
        matches!(self.kind, NodeKind::Document | NodeKind::Element)
    }

    /// One of the three links of a node that holds nodes; [`NONE`] for
    /// any other node.
    #[inline]
    fn link(&self, which: usize) -> u32 {
        if self.holds_nodes() {
            self.data[which]
        } else {
            NONE
        }
    }

    #[inline]
    fn first_child(&self) -> u32 {
        self.link(0)
    }

    #[inline]
    fn first_attribute(&self) -> u32 {
        self.link(1)
    }

    #[inline]
    fn namespaces(&self) -> u32 {
        self.link(2)
    }

    /// Sets one of the three links of a node that holds nodes; any other
    /// node is left as it is.
    #[inline]
    fn set_link(&mut self, which: usize, to: u32) {
        if self.holds_nodes() {
            self.data[which] = to;
        }
    }

    /// Where the value of a node that has one is: block, start and
    /// length. A node that holds nodes has the empty value.
    #[inline]
    fn value(&self) -> (u32, u32, u32) {
        if self.holds_nodes() {
            (0, 0, 0)
        } else {
            (self.data[0], self.data[1], self.data[2])
        }
    }

    /// Gives a node that holds no nodes its value.
    #[inline]
    fn set_value(&mut self, (block, start, len): (u32, u32, u32)) {
        if !self.holds_nodes() {
            self.data = [block, start, len];
        }
    }
}

/// An immutable document tree. See the [module documentation](self).
#[derive(Debug)]
pub struct Tree {
    /// The tree's number, and its place if it was made where a query's
    /// work is divided.
    mark: TreeMark,
    nodes: Vec<Node>,
    /// The names of the nodes ([`Node::name`]).
    names: Names,
    /// The values of all nodes, one after the other in blocks
    /// ([`Node::value`]).
    values: Values,
    /// The namespace declarations of the elements that have any, as
    /// `(prefix, uri)` ([`Node::namespaces`]).
    declarations: Vec<Vec<Binding>>,
    document_uri: Option<Arc<str>>,
    base_uri: Option<Arc<str>>,
    /// The elements and processing instructions written in an external
    /// entity their parent is not in, each with the location of that
    /// entity: its base URI before its own `xml:base` (XML Base, section
    /// 4.2).
    entity_bases: HashMap<u64, Arc<str>>,
    /// The unparsed entities of the document node, by name.
    unparsed: HashMap<String, urdr_xdm::UnparsedEntity>,
    /// The ID values of the tree, built the first time `fn:id` or
    /// `fn:element-with-id` asks: the tree never changes.
    ids: std::sync::OnceLock<urdr_xdm::IdIndex>,
    /// What a query counted for the tree, given back when the tree is
    /// dropped ([`TreeSource::keep_until_dropped`]).
    kept: std::sync::OnceLock<Kept>,
}

/// A value a tree keeps until it is dropped.
struct Kept(#[allow(dead_code)] Box<dyn std::any::Any + Send + Sync>);

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Kept")
    }
}

thread_local! {
    /// The binding of the `xml` prefix, which every element has in scope:
    /// made once on each thread, so that asking for an element's
    /// namespaces makes no string and building a tree makes none either.
    static XML_BINDING: Binding = (Arc::from("xml"), Arc::from(XML_NS));
}

/// The bytes a name holds behind its handle: shared names are counted
/// once for each tree that holds them, which overstates a little.
fn qname_bytes(name: &QName) -> usize {
    // The parts and the shared allocation's counts.
    4 * std::mem::size_of::<usize>()
        + name.local_name().len()
        + name.namespace().map_or(0, str::len)
        + name.prefix().map_or(0, str::len)
}

fn link(k: u32) -> Option<NodeKey> {
    (k != NONE).then_some(NodeKey(u64::from(k)))
}

impl Tree {
    fn get(&self, key: NodeKey) -> Option<&Node> {
        usize::try_from(key.0).ok().and_then(|i| self.nodes.get(i))
    }

    /// The number of nodes, attributes included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// The bytes the tree holds on the heap: its table of nodes, its
    /// values, names and namespace declarations, as allocated (the room a
    /// table keeps for growth included). This is what a query that holds
    /// the tree counts against its memory limit; a tree of a document
    /// is usually several times as large as the document's text, since
    /// each node takes [`Self::NODE_BYTES`] bytes besides its value.
    /// What the allocator keeps beside each allocation is not counted.
    #[must_use]
    pub fn heap_bytes(&self) -> usize {
        let names = self.names.more.capacity() * std::mem::size_of::<QName>()
            + self
                .names
                .first
                .iter()
                .flatten()
                .chain(&self.names.more)
                .map(qname_bytes)
                .sum::<usize>();
        let values = self.values.first.capacity()
            + self.values.more.capacity() * std::mem::size_of::<String>()
            + self.values.more.iter().map(String::capacity).sum::<usize>();
        let declarations = self.declarations.capacity() * std::mem::size_of::<Vec<Binding>>()
            + self
                .declarations
                .iter()
                .map(|d| {
                    d.capacity() * std::mem::size_of::<Binding>()
                        + d.iter().map(|(p, u)| p.len() + u.len()).sum::<usize>()
                })
                .sum::<usize>();
        let maps = self.entity_bases.capacity()
            * (std::mem::size_of::<u64>() + std::mem::size_of::<Arc<str>>())
            + self
                .unparsed
                .keys()
                .map(|k| k.capacity() + std::mem::size_of::<urdr_xdm::UnparsedEntity>())
                .sum::<usize>();
        self.nodes.capacity() * Self::NODE_BYTES + names + values + declarations + maps
    }

    /// The bytes a node takes in the tree's table, besides its value.
    pub const NODE_BYTES: usize = std::mem::size_of::<Node>();

    /// Always `false`: a tree has at least its document node.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// A handle to the document node.
    #[must_use]
    pub fn root_handle(self: &Arc<Self>) -> NodeHandle {
        let tree: Arc<dyn TreeSource> = Arc::clone(self) as Arc<dyn TreeSource>;
        NodeHandle::new(tree, NodeKey(0))
    }

    /// The value of a node that has one; of others, the empty string.
    fn value(&self, node: &Node) -> &str {
        let (block, start, len) = node.value();
        let start = start as usize;
        self.values
            .get(block)
            .and_then(|block| block.get(start..start + len as usize))
            .unwrap_or_default()
    }

    /// The namespace declarations of an element.
    fn declared(&self, node: &Node) -> &[Binding] {
        self.declarations
            .get(node.namespaces() as usize)
            .map_or(&[], Vec::as_slice)
    }

    /// The `xml:base` attribute value of an element, if it has one.
    fn xml_base(&self, node: &Node) -> Option<&str> {
        let mut a = node.first_attribute();
        while let Some(attr) = self.nodes.get(a as usize) {
            if let Some(name) = self.names.get(attr.name)
                && name.local_name() == "base"
                && name.namespace() == Some(XML_NS)
            {
                return Some(self.value(attr));
            }
            a = attr.next;
        }
        None
    }
}

/// Resolves a relative reference against a base URI: enough for `xml:base`
/// values that are absolute, absolute paths or plain relative paths.
fn resolve_uri(base: Option<&str>, reference: &str) -> Arc<str> {
    match base {
        Some(base) if !crate::uri::has_scheme(reference) => {
            match crate::uri::resolve_reference(reference, base) {
                Some(r) => Arc::from(r),
                // A relative base: join paths without normalizing.
                None if reference.starts_with('/') => Arc::from(reference),
                None => {
                    let dir = base.rfind('/').map_or("", |i| &base[..=i]);
                    Arc::from(format!("{dir}{reference}"))
                }
            }
        }
        _ => Arc::from(reference),
    }
}

impl TreeSource for Tree {
    fn tree_id(&self) -> TreeId {
        self.mark.id()
    }

    fn heap_bytes(&self) -> usize {
        Tree::heap_bytes(self)
    }

    fn keep_until_dropped(
        &self,
        held: Box<dyn std::any::Any + Send + Sync>,
    ) -> Result<(), Box<dyn std::any::Any + Send + Sync>> {
        self.kept.set(Kept(held)).map_err(|Kept(held)| held)
    }

    fn place(&self) -> Option<&urdr_xdm::Place> {
        self.mark.place()
    }

    fn root(&self) -> NodeKey {
        NodeKey(0)
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        self.get(node).map_or(NodeKind::Document, |n| n.kind)
    }

    fn name(&self, node: NodeKey) -> Option<QName> {
        self.get(node).and_then(|n| self.names.get(n.name).cloned())
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        self.get(node).and_then(|n| link(n.parent))
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        self.get(node).and_then(|n| link(n.first_child()))
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        self.get(node)
            .filter(|n| n.kind != NodeKind::Attribute)
            .and_then(|n| link(n.next))
    }

    fn links_backward(&self) -> bool {
        true
    }

    /// The nodes are in document order, so the node before is the one at
    /// the index before, past any attributes of an element.
    fn previous_in_order(&self, node: NodeKey) -> Option<NodeKey> {
        let n = self.get(node)?;
        if n.kind == NodeKind::Attribute {
            return link(n.parent);
        }
        let mut i = usize::try_from(node.0).ok()?.checked_sub(1)?;
        while self.nodes.get(i)?.kind == NodeKind::Attribute {
            i = i.checked_sub(1)?;
        }
        Some(NodeKey(i as u64))
    }

    fn scans(&self) -> bool {
        true
    }

    /// The nodes are in document order, an element's attributes just
    /// after it, so what lies below `origin` is the table from the node
    /// after it up to its last descendant: the scan reads that, with no
    /// step from one node's links to the next.
    fn next_below(
        &self,
        origin: NodeKey,
        after: NodeKey,
        kind: Option<NodeKind>,
        namespace: Option<&str>,
        local: Option<&str>,
        limit: usize,
    ) -> Scan {
        if matches!(kind, Some(NodeKind::Attribute | NodeKind::Namespace)) {
            return Scan::End;
        }
        let (Ok(first), Ok(after)) = (usize::try_from(origin.0), usize::try_from(after.0)) else {
            return Scan::End;
        };
        // An attribute's last descendant is no node, and so no index.
        let Some(last) = (self.nodes.get(first))
            .map(|n| n.last_descendant as usize)
            .filter(|&last| last < self.nodes.len())
        else {
            return Scan::End;
        };
        let start = after.max(first).saturating_add(1);
        if start > last {
            return Scan::End;
        }
        let end = last.min(start.saturating_add(limit.max(1) - 1));
        let Some(nodes) = self.nodes.get(start..=end) else {
            return Scan::End;
        };
        let found = if namespace.is_none() && local.is_none() {
            match kind {
                Some(kind) => nodes.iter().position(|n| n.kind == kind),
                None => nodes.iter().position(|n| n.kind != NodeKind::Attribute),
            }
        } else {
            // A name is compared once: the first 64 names of the tree,
            // which are all the names of most documents, are then known
            // by their places to be the name asked for or another.
            let (mut wanted, mut other) = (0u64, 0u64);
            nodes.iter().position(|n| {
                if !kind.map_or(n.kind != NodeKind::Attribute, |kind| n.kind == kind) {
                    return false;
                }
                let bit = 1u64.checked_shl(n.name).unwrap_or(0);
                if wanted & bit != 0 {
                    return true;
                }
                if other & bit != 0 {
                    return false;
                }
                let is = self.names.get(n.name).is_some_and(|q| {
                    local.is_none_or(|l| l == q.local_name())
                        && namespace.is_none_or(|ns| q.in_namespace(ns))
                });
                if is {
                    wanted |= bit;
                } else {
                    other |= bit;
                }
                is
            })
        };
        match found {
            Some(i) => Scan::Found(NodeKey((start + i) as u64)),
            None if end == last => Scan::End,
            None => Scan::Paused(NodeKey(end as u64)),
        }
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.get(node).and_then(|n| link(n.first_attribute()))
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.get(node)
            .filter(|n| n.kind == NodeKind::Attribute)
            .and_then(|n| link(n.next))
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        if self.get(node).is_none_or(|n| n.kind != NodeKind::Element) {
            return Vec::new();
        }
        let mut out: Vec<Binding> = Vec::with_capacity(4);
        out.push(XML_BINDING.with(Clone::clone));
        // Prefixes an element nearer to `node` undeclared: a declaration
        // further up does not bring them back. Few documents have any.
        let mut undeclared: Vec<&Arc<str>> = Vec::new();
        let mut current = Some(node);
        while let Some(n) = current.and_then(|k| self.get(k)) {
            for (prefix, uri) in self.declared(n) {
                if out.iter().any(|(p, _)| p == prefix) || undeclared.contains(&prefix) {
                    continue;
                }
                // An empty URI undeclares the default namespace.
                if uri.is_empty() {
                    undeclared.push(prefix);
                } else {
                    out.push((Arc::clone(prefix), Arc::clone(uri)));
                }
            }
            current = link(n.parent);
        }
        out
    }

    /// The bindings [`Self::in_scope_namespaces`] lists, in its order,
    /// without the list: no counted string is copied, and the prefixes
    /// already met are kept in place while there are few.
    fn each_in_scope_namespace(&self, node: NodeKey, visit: &mut dyn FnMut(&str, &str) -> bool) {
        if self.get(node).is_none_or(|n| n.kind != NodeKind::Element) {
            return;
        }
        if !visit("xml", XML_NS) {
            return;
        }
        // The prefixes met so far, bound or undeclared: a declaration
        // further up does not count for them.
        let mut few = ["xml"; 8];
        let mut met = 1;
        let mut more: Vec<&str> = Vec::new();
        let mut current = Some(node);
        while let Some(n) = current.and_then(|k| self.get(k)) {
            for (prefix, uri) in self.declared(n) {
                let prefix: &str = prefix;
                if few.get(..met).is_some_and(|few| few.contains(&prefix)) || more.contains(&prefix)
                {
                    continue;
                }
                match few.get_mut(met) {
                    Some(place) => {
                        *place = prefix;
                        met += 1;
                    }
                    None => more.push(prefix),
                }
                // An empty URI undeclares the default namespace.
                if !uri.is_empty() && !visit(prefix, uri) {
                    return;
                }
            }
            current = link(n.parent);
        }
    }

    /// An element without declarations of its own has the namespaces of
    /// its parent.
    fn declares_namespaces(&self, node: NodeKey) -> bool {
        self.get(node).is_none_or(|n| n.namespaces() != NONE)
    }

    fn string_value_ref(&self, node: NodeKey) -> Option<&str> {
        let n = self.get(node)?;
        match n.kind {
            NodeKind::Document | NodeKind::Element => None,
            _ => Some(self.value(n)),
        }
    }

    fn string_value(&self, node: NodeKey) -> String {
        let Some(n) = self.get(node) else {
            return String::new();
        };
        match n.kind {
            NodeKind::Document | NodeKind::Element => {
                let start = usize::try_from(node.0).unwrap_or(usize::MAX);
                let end = n.last_descendant as usize;
                let mut s = String::new();
                for d in self.nodes.get(start + 1..=end).unwrap_or(&[]) {
                    if d.kind == NodeKind::Text {
                        s.push_str(self.value(d));
                    }
                }
                s
            }
            _ => self.value(n).to_owned(),
        }
    }

    fn base_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        // Collect xml:base values from the node up, then resolve top down.
        let mut bases = Vec::new();
        // Other nodes take their parent's base URI; without a parent they
        // have none (XDM 3.1, section 5.2).
        let mut current = match self.get(node) {
            Some(n) if matches!(n.kind, NodeKind::Element | NodeKind::Document) => Some(node),
            Some(n)
                if n.kind == NodeKind::ProcessingInstruction
                    && self.entity_bases.contains_key(&node.0) =>
            {
                return self.entity_bases.get(&node.0).cloned();
            }
            Some(n) => Some(link(n.parent)?),
            None => None,
        };
        let mut base = self.base_uri.clone();
        while let Some((k, n)) = current.and_then(|k| Some((k, self.get(k)?))) {
            if n.kind == NodeKind::Element {
                if let Some(b) = self.xml_base(n) {
                    bases.push(b);
                }
                // An element at the top of an external entity starts
                // from the entity's location, not from its parent.
                if let Some(e) = self.entity_bases.get(&k.0) {
                    base = Some(Arc::clone(e));
                    break;
                }
            }
            current = link(n.parent);
        }
        for b in bases.iter().rev() {
            base = Some(resolve_uri(base.as_deref(), b));
        }
        base
    }

    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        (node.0 == 0).then(|| self.document_uri.clone()).flatten()
    }

    fn unparsed_entity(&self, node: NodeKey, name: &str) -> Option<urdr_xdm::UnparsedEntity> {
        if node.0 != 0 || self.get(node)?.kind != NodeKind::Document {
            return None;
        }
        self.unparsed.get(name).cloned()
    }

    fn unparsed_entities(&self, node: NodeKey) -> Vec<(Arc<str>, urdr_xdm::UnparsedEntity)> {
        if node.0 != 0 || self.get(node).map(|n| n.kind) != Some(NodeKind::Document) {
            return Vec::new();
        }
        let mut all: Vec<(Arc<str>, urdr_xdm::UnparsedEntity)> = self
            .unparsed
            .iter()
            .map(|(n, e)| (Arc::from(n.as_str()), e.clone()))
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        a.0.cmp(&b.0)
    }

    fn is_id(&self, node: NodeKey) -> bool {
        self.get(node)
            .is_some_and(|n| n.kind == NodeKind::Attribute && n.declared == AttributeType::Id)
    }

    fn id_index(&self) -> Option<&urdr_xdm::IdIndex> {
        Some(
            self.ids
                .get_or_init(|| urdr_xdm::IdIndex::build(self, NodeKey(0))),
        )
    }

    fn is_idrefs(&self, node: NodeKey) -> bool {
        self.get(node).is_some_and(|n| {
            n.kind == NodeKind::Attribute
                && matches!(n.declared, AttributeType::Idref | AttributeType::Idrefs)
        })
    }

    fn escaping_disabled(&self, node: NodeKey) -> bool {
        self.get(node).is_some_and(|n| n.unescaped)
    }
}

/// Builds a [`Tree`] from parser [`Event`]s.
///
/// Feed every event of one document with [`TreeBuilder::event`], then call
/// [`TreeBuilder::finish`]. Events must be well formed (as the parser
/// produces them): the builder checks only what it needs to stay consistent.
#[derive(Debug)]
pub struct TreeBuilder {
    nodes: Vec<Node>,
    /// See [`Tree::values`].
    values: Values,
    /// See [`Tree::declarations`].
    declarations: Vec<Vec<Binding>>,
    /// Open document and element nodes.
    open: Vec<u32>,
    /// Last child added to each open node.
    last_child: Vec<u32>,
    text: String,
    /// The pending text is to be serialized without escaping.
    text_unescaped: bool,
    /// See [`Tree::names`].
    table: Names,
    /// The names made so far, by local name: each with the namespace and
    /// prefix it was made for and its place in `table`, so a name seen
    /// again is found without a copy of its parts. Empty while the names
    /// all lie in the tree itself ([`INLINE_NAMES`]): they are looked
    /// through one by one.
    names: HashMap<String, Vec<Named>>,
    /// The places in `table` of the names looked up last, each at the
    /// place [`recent_slot`] gives its local name: a document uses few
    /// names again and again, and a name found here is not hashed. Empty
    /// until `names` is in use.
    recent: Vec<u32>,
    document_uri: Option<Arc<str>>,
    base_uri: Option<Arc<str>>,
    unparsed: HashMap<String, urdr_xdm::UnparsedEntity>,
    /// Built with [`TreeBuilder::fragment`]: no implicit document node, and
    /// text at the top of a document is kept.
    fragment: bool,
    /// The entities being expanded, each with its location when it is
    /// external and [`TreeBuilder::event_of`] learned it.
    entities: Vec<Option<Arc<str>>>,
    /// The location of the entity the next `StartEntity` event starts.
    entity_location: Option<Arc<str>>,
    /// For each element opened by an event, how many entities were being
    /// expanded at its start tag.
    entity_depths: Vec<usize>,
    /// See [`Tree::entity_bases`].
    entity_bases: HashMap<u64, Arc<str>>,
    /// Set in a builder of one part of a document ([`Self::begin_part`]).
    outside: Option<Box<Outside>>,
}

/// What the builder of one part of a document that is read in parts
/// ([`crate::divide`]) knows of the nodes that were open where its part
/// begins. It was given their start tags again and made a node for each,
/// which stands for the node the builder of an earlier part made:
/// [`TreeBuilder::join`] leaves these out and ties what the part added to
/// the nodes they stand for.
#[derive(Debug)]
struct Outside {
    /// The nodes open where the part begins, outermost first: the
    /// document node and the elements read again.
    open: Vec<u32>,
    /// How many nodes were made for them (their attributes too): the
    /// part's own nodes come after.
    nodes: u32,
    /// How many lists of namespace declarations were made for them.
    declarations: u32,
    /// For each of them that the part closed, innermost first: its last
    /// child in the part, and the last node there was when it closed.
    closed: Vec<(u32, u32)>,
}

/// Where what one part of a document made comes to lie in the whole
/// ([`TreeBuilder::join`]).
#[derive(Debug)]
struct Moved {
    /// How many nodes the part made for the nodes open where it begins:
    /// its own nodes come after.
    own: u32,
    /// Where its own nodes come to lie: the node at `own + i` in the
    /// part is the node at `base + i`.
    base: u32,
    /// For each node before the part's own, the open node it stands for,
    /// if it stands for one.
    outer: Vec<u32>,
    /// The places of the part's names among the names of the whole.
    names: Vec<u32>,
    /// What is added to the number of a block of the part's values.
    shift: u32,
    /// Where the part's own namespace declarations come to lie, and how
    /// many it made before them.
    declared: u32,
    skipped: u32,
}

impl Moved {
    /// The node of the whole that the part knows as `node`.
    fn at(&self, node: u32) -> u32 {
        match node.checked_sub(self.own) {
            _ if node == NONE => NONE,
            Some(i) => self.base + i,
            None => self.outer.get(node as usize).copied().unwrap_or(NONE),
        }
    }

    /// Tells one of the part's own nodes where it and what it points to
    /// lie in the whole.
    fn settle(&self, node: &mut Node) {
        node.name = self.names.get(node.name as usize).copied().unwrap_or(NONE);
        node.parent = self.at(node.parent);
        node.next = self.at(node.next);
        node.last_descendant = self.at(node.last_descendant);
        if node.holds_nodes() {
            let declarations = match node.data[2].checked_sub(self.skipped) {
                Some(i) if node.data[2] != NONE => self.declared + i,
                _ => NONE,
            };
            node.data = [self.at(node.data[0]), self.at(node.data[1]), declarations];
        } else {
            node.data[0] += self.shift;
        }
    }
}

impl Default for TreeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

fn value_too_large() -> XmlError {
    XmlError::new(
        ErrorKind::Limit,
        "a value of the document is too long for an in-memory tree",
    )
}

/// The room the first block of a tree's values starts with: the values
/// of a small tree, such as an element a query constructs, fit in it, so
/// that tree has one allocation for all its values.
const FIRST_BLOCK: usize = 64;

/// The values of a tree's nodes, one after the other in blocks. The
/// first block lies in the tree itself and the others in a list, so a
/// tree whose values fit in one block has no list.
#[derive(Debug, Default)]
struct Values {
    first: String,
    more: Vec<String>,
}

impl Values {
    /// Block `block`: 0 is the first.
    #[inline]
    fn get(&self, block: u32) -> Option<&str> {
        match block.checked_sub(1) {
            None => Some(&self.first),
            Some(b) => self.more.get(b as usize).map(String::as_str),
        }
    }

    /// Writes `value` after the values held: the block it is in, where it
    /// starts there, and its length.
    #[inline]
    fn store(&mut self, value: &str) -> Result<(u32, u32, u32), XmlError> {
        // Nearly every value fits in the last block as it is.
        let index = self.more.len();
        let block = self.more.last_mut().unwrap_or(&mut self.first);
        if block.capacity() - block.len() >= value.len()
            && let (Ok(index), Ok(start), Ok(len)) = (
                u32::try_from(index),
                u32::try_from(block.len()),
                u32::try_from(value.len()),
            )
        {
            block.push_str(value);
            return Ok((index, start, len));
        }
        self.store_with_room(value)
    }

    /// [`Self::store`], when the last block has no room for `value` as it
    /// is.
    #[cold]
    fn store_with_room(&mut self, value: &str) -> Result<(u32, u32, u32), XmlError> {
        let len = u32::try_from(value.len()).map_err(|_| value_too_large())?;
        // A block that has reached its size is left as it is. The first
        // block starts small and grows; a tree that fills it is a large
        // one, and its later blocks are whole from the start.
        if self.more.last().unwrap_or(&self.first).capacity() >= BLOCK {
            self.more
                .push(String::with_capacity(BLOCK.max(value.len())));
        }
        let index = u32::try_from(self.more.len()).map_err(|_| too_large())?;
        let block = self.more.last_mut().unwrap_or(&mut self.first);
        if block.capacity() == 0 {
            block.reserve(FIRST_BLOCK.max(value.len()));
        }
        let start = u32::try_from(block.len()).map_err(|_| value_too_large())?;
        block.push_str(value);
        Ok((index, start, len))
    }
}

fn too_large() -> XmlError {
    XmlError::new(
        ErrorKind::Limit,
        "the document has too many nodes for an in-memory tree",
    )
}

impl TreeBuilder {
    /// A builder for a new document.
    #[must_use]
    pub fn new() -> Self {
        let mut builder = Self::fragment();
        builder.nodes.push(Node::new(NodeKind::Document, NONE));
        builder.open.push(0);
        builder.last_child.push(NONE);
        builder.fragment = false;
        builder
    }

    /// A builder for one constructed node of any kind (XQuery node
    /// constructors): the first node added becomes the root of the tree,
    /// and there is no implicit document node. Build it with
    /// [`start_document`](Self::start_document),
    /// [`start_element`](Self::start_element), [`attribute`](Self::attribute),
    /// [`text`](Self::text), [`comment`](Self::comment),
    /// [`processing_instruction`](Self::processing_instruction),
    /// [`namespace`](Self::namespace) and [`end`](Self::end).
    ///
    /// A new builder owns no memory: a small node costs what its own
    /// nodes and values take.
    #[must_use]
    pub fn fragment() -> Self {
        Self {
            nodes: Vec::new(),
            values: Values::default(),
            declarations: Vec::new(),
            open: Vec::new(),
            last_child: Vec::new(),
            text: String::new(),
            text_unescaped: false,
            table: Names::default(),
            names: HashMap::new(),
            recent: Vec::new(),
            document_uri: None,
            base_uri: None,
            unparsed: HashMap::new(),
            fragment: true,
            entities: Vec::new(),
            entity_location: None,
            entity_depths: Vec::new(),
            entity_bases: HashMap::new(),
            outside: None,
        }
    }

    /// Sets the unparsed entities of the document node, as
    /// [`Parser::unparsed_entities`] gives them.
    pub fn unparsed_entities(&mut self, entities: Vec<crate::doctype::UnparsedEntity>) {
        self.unparsed = entities
            .into_iter()
            .map(|e| (e.name, (Arc::from(e.system_id), e.public_id.map(Arc::from))))
            .collect();
    }

    /// Sets the base URI without a document URI.
    #[must_use]
    pub fn with_base_uri(mut self, uri: Option<&str>) -> Self {
        self.base_uri = uri.map(Arc::from);
        self
    }

    /// Gives the root the base URI of the node it is a copy of. A root
    /// element with its own `xml:base` attribute keeps the base URI the
    /// builder has, which that attribute is resolved against (XSLT 3.0,
    /// section 11.9.1); so call this once the root has its attributes.
    pub fn copied_base_uri(&mut self, uri: &str) {
        let own = self.nodes.first().is_some_and(|root| {
            let mut a = root.first_attribute();
            while let Some(attr) = self.nodes.get(a as usize) {
                if (self.table.get(attr.name))
                    .is_some_and(|n| n.local_name() == "base" && n.namespace() == Some(XML_NS))
                {
                    return root.kind == NodeKind::Element;
                }
                a = attr.next;
            }
            false
        });
        if !own {
            self.base_uri = Some(Arc::from(uri));
        }
    }

    /// Opens a document node, which must be the root.
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] if the tree already has a node.
    pub fn start_document(&mut self) -> Result<(), XmlError> {
        let index = self.add_child(Node::new(NodeKind::Document, NONE))?;
        self.open.push(index);
        self.last_child.push(NONE);
        Ok(())
    }

    /// Opens an element with its namespace declarations as
    /// `(prefix, uri)`; an empty prefix is the default namespace and an
    /// empty URI undeclares it.
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] for a second root, or
    /// [`ErrorKind::Limit`] for too many nodes.
    pub fn start_element(
        &mut self,
        name: QName,
        namespaces: Vec<(Arc<str>, Arc<str>)>,
    ) -> Result<(), XmlError> {
        self.flush_text()?;
        let mut node = Node::new(NodeKind::Element, NONE);
        node.name = self.name_of(&name)?;
        if !namespaces.is_empty() {
            node.set_link(2, self.declare(namespaces)?);
        }
        let index = self.add_child(node)?;
        self.open.push(index);
        self.last_child.push(NONE);
        Ok(())
    }

    /// Adds an attribute to the element just opened, before its children;
    /// with no open element, the attribute is the root.
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] after a child of the element, or
    /// [`ErrorKind::Limit`] for too many nodes.
    pub fn attribute(&mut self, name: QName, value: &str) -> Result<(), XmlError> {
        let declared = if name.local_name() == "id" && name.namespace() == Some(XML_NAMESPACE) {
            AttributeType::Id
        } else {
            AttributeType::Cdata
        };
        self.typed_attribute(name, value, declared)
    }

    /// Adds an attribute as [`TreeBuilder::attribute`] does, with a
    /// declared type: a copy keeps the type of the attribute it copies.
    ///
    /// # Errors
    /// As [`TreeBuilder::attribute`].
    pub fn typed_attribute(
        &mut self,
        name: QName,
        value: &str,
        declared: AttributeType,
    ) -> Result<(), XmlError> {
        let mut a = Node::new(NodeKind::Attribute, NONE);
        a.name = self.name_of(&name)?;
        self.set_value(&mut a, value)?;
        a.declared = declared;
        self.leaf_attribute(a)
    }

    /// The key that the innermost open document or element node has in
    /// the finished tree, or `None` if no node is open.
    #[must_use]
    pub fn open_key(&self) -> Option<NodeKey> {
        self.open
            .last()
            .filter(|i| **i != NONE)
            .map(|i| NodeKey(u64::from(*i)))
    }

    /// The key that the node added last (an attribute, say) has in the
    /// finished tree, or `None` if no node was added. Text is added when
    /// the next node starts, so after [`TreeBuilder::text`] this is still
    /// the node before it.
    #[must_use]
    pub fn last_key(&self) -> Option<NodeKey> {
        self.nodes
            .len()
            .checked_sub(1)
            .and_then(|i| u64::try_from(i).ok())
            .map(NodeKey)
    }

    /// Gives the element just opened another name, before its children:
    /// namespace fixup may have to choose another prefix for it.
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] with no open element or after a
    /// child of the element.
    pub fn rename_open(&mut self, name: QName) -> Result<(), XmlError> {
        let Some(&element) = self.open.last() else {
            return Err(XmlError::new(
                ErrorKind::WellFormedness,
                "no element is open",
            ));
        };
        self.check_no_children(element)?;
        let name = self.name_of(&name)?;
        if let Some(e) = self.nodes.get_mut(element as usize) {
            e.name = name;
        }
        Ok(())
    }

    /// Adds a namespace node: to the element just opened as a declaration,
    /// or as the root.
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] after a child of the element, or
    /// [`ErrorKind::Limit`] for too many nodes.
    pub fn namespace(&mut self, prefix: &str, uri: &str) -> Result<(), XmlError> {
        let Some(&element) = self.open.last() else {
            let mut n = Node::new(NodeKind::Namespace, NONE);
            if !prefix.is_empty() {
                n.name = self.name_index(None, None, prefix, None)?;
            }
            self.set_value(&mut n, uri)?;
            return self.add_child(n).map(|_| ());
        };
        self.check_no_children(element)?;
        let binding = (Arc::from(prefix), Arc::from(uri));
        let declared = self
            .nodes
            .get(element as usize)
            .map_or(NONE, Node::namespaces);
        if let Some(list) = self.declarations.get_mut(declared as usize) {
            list.retain(|(p, _)| &**p != prefix);
            list.push(binding);
            return Ok(());
        }
        let declared = self.declare(vec![binding])?;
        if let Some(e) = self.nodes.get_mut(element as usize) {
            e.set_link(2, declared);
        }
        Ok(())
    }

    /// Keeps the namespace declarations of one element; their place in
    /// the table.
    fn declare(&mut self, declarations: Vec<Binding>) -> Result<u32, XmlError> {
        let index = u32::try_from(self.declarations.len())
            .ok()
            .filter(|i| *i != NONE)
            .ok_or_else(too_large)?;
        self.declarations.push(declarations);
        Ok(index)
    }

    /// Gives `node` the value `value`, written after the values so far.
    fn set_value(&mut self, node: &mut Node, value: &str) -> Result<(), XmlError> {
        node.set_value(self.values.store(value)?);
        Ok(())
    }

    fn check_no_children(&self, element: u32) -> Result<(), XmlError> {
        let has_children = !self.text.is_empty()
            || self.last_child.last().is_some_and(|c| *c != NONE)
            || self.nodes.get(element as usize).map(|e| e.kind) != Some(NodeKind::Element);
        if has_children {
            return Err(XmlError::new(
                ErrorKind::WellFormedness,
                "attributes must come before the children of an element",
            ));
        }
        Ok(())
    }

    fn leaf_attribute(&mut self, mut a: Node) -> Result<(), XmlError> {
        let Some(&element) = self.open.last() else {
            return self.add_child(a).map(|_| ());
        };
        self.check_no_children(element)?;
        a.parent = element;
        let index = self.push(a)?;
        if let Some(n) = self.nodes.get_mut(index as usize) {
            n.last_descendant = index;
        }
        let mut prev = self
            .nodes
            .get(element as usize)
            .map_or(NONE, Node::first_attribute);
        if prev == NONE {
            if let Some(e) = self.nodes.get_mut(element as usize) {
                e.set_link(1, index);
            }
        } else {
            while let Some(next) = self.nodes.get(prev as usize).map(|n| n.next)
                && next != NONE
            {
                prev = next;
            }
            if let Some(p) = self.nodes.get_mut(prev as usize) {
                p.next = index;
            }
        }
        Ok(())
    }

    /// Adds character data; adjacent text is merged into one node, and
    /// empty text makes none.
    pub fn text(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// Adds character data to be serialized without escaping (XSLT's
    /// `disable-output-escaping`), as a text node of its own: it is not
    /// merged with the text around it.
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] for text at the top of a document,
    /// or [`ErrorKind::Limit`] for too many nodes.
    pub fn text_unescaped(&mut self, text: &str) -> Result<(), XmlError> {
        if text.is_empty() {
            return Ok(());
        }
        self.flush_text()?;
        self.text.push_str(text);
        self.text_unescaped = true;
        self.flush_text()
    }

    /// Adds a text node even when `text` is empty: for a root text node.
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] if the tree already has a root.
    pub fn text_root(&mut self, text: &str) -> Result<(), XmlError> {
        self.root_text(text, false)
    }

    /// Adds a root text node to be serialized without escaping; see
    /// [`TreeBuilder::text_unescaped`].
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] if the tree already has a root.
    pub fn text_root_unescaped(&mut self, text: &str) -> Result<(), XmlError> {
        self.root_text(text, true)
    }

    fn root_text(&mut self, text: &str, unescaped: bool) -> Result<(), XmlError> {
        let mut node = Node::new(NodeKind::Text, NONE);
        self.set_value(&mut node, text)?;
        node.unescaped = unescaped;
        self.add_child(node).map(|_| ())
    }

    /// Adds a comment.
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] for a second root, or
    /// [`ErrorKind::Limit`] for too many nodes.
    pub fn comment(&mut self, text: &str) -> Result<(), XmlError> {
        self.flush_text()?;
        let mut node = Node::new(NodeKind::Comment, NONE);
        self.set_value(&mut node, text)?;
        self.add_child(node)?;
        Ok(())
    }

    /// Adds a processing instruction.
    ///
    /// # Errors
    /// [`ErrorKind::WellFormedness`] for a second root, or
    /// [`ErrorKind::Limit`] for too many nodes.
    pub fn processing_instruction(&mut self, target: &str, data: &str) -> Result<(), XmlError> {
        self.flush_text()?;
        let mut node = Node::new(NodeKind::ProcessingInstruction, NONE);
        node.name = self.name_index(None, None, target, None)?;
        self.set_value(&mut node, data)?;
        let pi = self.add_child(node)?;
        // A processing instruction has a base URI of its own
        // (XML Infoset, section 2.4).
        let outer = self.entity_depths.last().copied().unwrap_or(0);
        if let Some(location) = self
            .entities
            .get(outer..)
            .and_then(|inner| inner.iter().rev().flatten().next())
        {
            self.entity_bases
                .insert(u64::from(pi), Arc::clone(location));
        }
        Ok(())
    }

    /// Closes the innermost open element or document node.
    ///
    /// # Errors
    /// [`ErrorKind::Limit`] if pending text would exceed the node limit.
    pub fn end(&mut self) -> Result<(), XmlError> {
        self.flush_text()?;
        self.close();
        Ok(())
    }

    /// Sets the document URI, which is also the base URI.
    #[must_use]
    pub fn with_document_uri(mut self, uri: Option<&str>) -> Self {
        self.document_uri = uri.map(Arc::from);
        self.base_uri = self.document_uri.clone();
        self
    }

    /// A builder for the document `options` describe: its `base_uri` is
    /// the base URI, and the document URI too unless the document is
    /// [`unnamed`](crate::ParseOptions::unnamed).
    #[must_use]
    pub fn located(options: &crate::ParseOptions<'_>) -> Self {
        if options.unnamed {
            Self::new().with_base_uri(options.base_uri)
        } else {
            Self::new().with_document_uri(options.base_uri)
        }
    }

    /// Makes room for `nodes` more nodes at once, when a caller knows how
    /// many are coming (a copy of a tree of known size). Without it the
    /// table of nodes doubles as it fills, which copies it each time and
    /// leaves it up to half unused. Room that cannot be had is not an
    /// error: the table then grows as it would have.
    pub fn reserve(&mut self, nodes: usize) {
        let room = (NONE as usize).saturating_sub(self.nodes.len());
        // Declined by the allocator, the table grows step by step.
        let _ = self.nodes.try_reserve_exact(nodes.min(room));
    }

    /// Tells the builder that `read` of the `total` bytes of its document
    /// are read. When the table of nodes is nearly full, it makes room
    /// for the rest of the document at once, taking the bytes to come to
    /// hold nodes as densely as the bytes read (and an eighth more),
    /// instead of doubling the table again and again. A small table, and
    /// one that still has room, is left alone, so this may be called
    /// after every event.
    pub fn progress(&mut self, read: u64, total: u64) {
        let nodes = self.nodes.len();
        if self.nodes.capacity() - nodes > NEARLY_FULL
            || nodes < SMALL_TABLE
            || read == 0
            || read >= total
        {
            return;
        }
        let rest = u128::from(total - read) * nodes as u128 / u128::from(read);
        let rest = usize::try_from(rest + rest / 8).unwrap_or(usize::MAX);
        self.reserve(rest.saturating_add(SMALL_TABLE));
    }

    /// The place of `name` among the tree's names, added if it is new.
    fn name_of(&mut self, name: &QName) -> Result<u32, XmlError> {
        self.name_index(
            name.namespace(),
            name.prefix(),
            name.local_name(),
            Some(name),
        )
    }

    /// The place among the tree's names of the name with these parts,
    /// added if it is new: as `made`, if the caller has the name, so that
    /// none is made for it.
    fn name_index(
        &mut self,
        uri: Option<&str>,
        prefix: Option<&str>,
        local: &str,
        made: Option<&QName>,
    ) -> Result<u32, XmlError> {
        let is =
            |q: &QName| q.local_name() == local && q.namespace() == uri && q.prefix() == prefix;
        let make = || made.map_or_else(|| QName::new(uri, prefix, local), QName::clone);
        // A tree of few names, such as an element a query constructs,
        // looks through them and keeps no table: it owns no memory for
        // its names.
        if self.table.more.is_empty() {
            // A constructor gives the name it was compiled with each
            // time, so the name is most often the very one held, and
            // that is seen without reading either.
            if let Some(made) = made {
                let held = |q: &Option<QName>| q.as_ref().is_some_and(|q| one_name(q, made));
                if let Some(at) = self.table.first.iter().position(held) {
                    return u32::try_from(at).map_err(|_| too_large());
                }
            }
            let mut full = true;
            for (at, name) in self.table.first.iter().enumerate() {
                match name {
                    Some(q) if is(q) => return u32::try_from(at).map_err(|_| too_large()),
                    Some(_) => {}
                    None => {
                        full = false;
                        break;
                    }
                }
            }
            if !full {
                return self.table.push(make());
            }
            // One name more than lie in the tree: from here on the names
            // are found through `recent` and `names`.
            for (at, q) in self.table.first.iter().flatten().enumerate() {
                let at = u32::try_from(at).map_err(|_| too_large())?;
                self.names
                    .entry(q.local_name().to_owned())
                    .or_default()
                    .push((
                        q.namespace().map(str::to_owned),
                        q.prefix().map(str::to_owned),
                        at,
                    ));
            }
        }
        let slot = recent_slot(local);
        if let Some(&at) = self.recent.get(slot)
            && (self.table.get(at)).is_some_and(|q| made.is_some_and(|m| one_name(q, m)) || is(q))
        {
            return Ok(at);
        }
        let same = |n: &&Named| n.0.as_deref() == uri && n.1.as_deref() == prefix;
        let known = self
            .names
            .get(local)
            .and_then(|v| v.iter().find(same))
            .map(|known| known.2);
        let found = match known {
            Some(at) => at,
            None => {
                let at = self.table.push(make())?;
                self.names.entry(local.to_owned()).or_default().push((
                    uri.map(str::to_owned),
                    prefix.map(str::to_owned),
                    at,
                ));
                at
            }
        };
        if self.recent.is_empty() {
            self.recent.resize(RECENT_NAMES, NONE);
        }
        if let Some(recent) = self.recent.get_mut(slot) {
            *recent = found;
        }
        Ok(found)
    }

    /// The place among the tree's names of a name the parser read.
    fn qname(&mut self, name: &crate::NameRef<'_>) -> Result<u32, XmlError> {
        self.name_index(name.uri, name.prefix, name.local, None)
    }

    fn push(&mut self, node: Node) -> Result<u32, XmlError> {
        let index = u32::try_from(self.nodes.len())
            .ok()
            .filter(|i| *i != NONE)
            .ok_or_else(too_large)?;
        self.nodes.push(node);
        Ok(index)
    }

    /// Adds a child to the innermost open node.
    fn add_child(&mut self, mut node: Node) -> Result<u32, XmlError> {
        let parent = self.open.last().copied().unwrap_or(NONE);
        if parent == NONE && !self.nodes.is_empty() {
            return Err(XmlError::new(
                ErrorKind::WellFormedness,
                "a constructed tree has one root",
            ));
        }
        node.parent = parent;
        node.last_descendant = NONE;
        let index = self.push(node)?;
        if let Some(n) = self.nodes.get_mut(index as usize) {
            n.last_descendant = index;
        }
        let prev = self.last_child.last().copied().unwrap_or(NONE);
        if prev == NONE {
            if let Some(p) = self.nodes.get_mut(parent as usize) {
                p.set_link(0, index);
            }
        } else if let Some(p) = self.nodes.get_mut(prev as usize) {
            p.next = index;
        }
        if let Some(last) = self.last_child.last_mut() {
            *last = index;
        }
        Ok(index)
    }

    fn flush_text(&mut self) -> Result<(), XmlError> {
        let unescaped = std::mem::take(&mut self.text_unescaped);
        if self.text.is_empty() {
            return Ok(());
        }
        if self.open.len() == 1 && !self.fragment {
            // Whitespace outside the document element is not part of XDM.
            self.text.clear();
            return Ok(());
        }
        let mut node = Node::new(NodeKind::Text, NONE);
        node.set_value(self.values.store(&self.text)?);
        // The buffer is kept for the next text node.
        self.text.clear();
        node.unescaped = unescaped;
        self.add_child(node)?;
        Ok(())
    }

    /// Closes the innermost open node.
    fn close(&mut self) {
        if let Some(index) = self.open.pop() {
            self.last_child.pop();
            let last = u32::try_from(self.nodes.len().saturating_sub(1)).unwrap_or(NONE);
            if let Some(n) = self.nodes.get_mut(index as usize) {
                n.last_descendant = last;
            }
        }
    }

    /// Tells the builder of one part of a document that the nodes it has
    /// made so far, and has open, stand for the nodes open where its part
    /// begins: what follows is the part itself ([`Outside`]).
    ///
    /// # Errors
    /// [`ErrorKind::Limit`] for more nodes than a tree holds.
    pub(crate) fn begin_part(&mut self) -> Result<(), XmlError> {
        self.flush_text()?;
        // Each of them has the next as its only child so far; what the
        // part adds to one is then seen as what it holds.
        for &open in &self.open {
            if let Some(n) = self.nodes.get_mut(open as usize) {
                n.set_link(0, NONE);
            }
        }
        self.last_child.fill(NONE);
        self.outside = Some(Box::new(Outside {
            open: self.open.clone(),
            nodes: u32::try_from(self.nodes.len()).map_err(|_| too_large())?,
            declarations: u32::try_from(self.declarations.len()).map_err(|_| too_large())?,
            closed: Vec::new(),
        }));
        Ok(())
    }

    /// The builder of a document from the builders of its parts, in the
    /// order of the document: the first read the start of the document,
    /// and each of the others began with [`Self::begin_part`]. The result
    /// is the builder a single reader of the whole document would be at
    /// its end. `None` if the parts do not fit together or are too many
    /// nodes for one tree; the caller then reads the document in one
    /// piece.
    pub(crate) fn join(parts: Vec<Self>) -> Option<Self> {
        let mut parts = parts.into_iter();
        let mut whole = parts.next()?;
        if whole.outside.is_some() {
            return None;
        }
        whole.flush_text().ok()?;
        // Where the nodes, names, values and declarations of each part
        // come to lie, from those of the parts before it.
        let mut rest = Vec::new();
        let mut open = whole.open.clone();
        let mut base = u32::try_from(whole.nodes.len()).ok()?;
        let mut shift = u32::try_from(whole.values.more.len()).ok()?;
        let mut declared = u32::try_from(whole.declarations.len()).ok()?;
        for mut part in parts {
            part.flush_text().ok()?;
            let outside = part.outside.take()?;
            let levels = outside.open.len();
            if levels == 0 || levels != open.len() || outside.closed.len() >= levels {
                return None;
            }
            let own = outside.nodes;
            let mut outer = vec![NONE; own as usize];
            for (stands, open) in outside.open.iter().zip(&open) {
                *outer.get_mut(*stands as usize)? = *open;
            }
            let mut names = Vec::new();
            for name in (part.table.first.iter().flatten()).chain(&part.table.more) {
                names.push(whole.name_of(name).ok()?);
            }
            // The first block of a part becomes a block of the list.
            shift = shift.checked_add(1)?;
            let moved = Moved {
                own,
                base,
                outer,
                names,
                shift,
                declared,
                skipped: outside.declarations,
            };
            let count = u32::try_from(part.nodes.len()).ok()?.checked_sub(own)?;
            base = base.checked_add(count).filter(|end| *end < NONE)?;
            shift = shift.checked_add(u32::try_from(part.values.more.len()).ok()?)?;
            let more = part
                .declarations
                .len()
                .checked_sub(moved.skipped as usize)?;
            declared = declared
                .checked_add(u32::try_from(more).ok()?)
                .filter(|end| *end < NONE)?;
            let still = levels - outside.closed.len();
            open.truncate(still);
            open.extend(part.open.get(still..)?.iter().map(|k| moved.at(*k)));
            rest.push((part, outside, moved));
        }
        // Each part's nodes are told where they lie, each part on a
        // thread of its own: this touches every node.
        crate::divide::each_of(&mut rest, |(part, _, moved)| {
            for node in part.nodes.iter_mut().skip(moved.own as usize) {
                moved.settle(node);
            }
        })?;
        whole.reserve((base as usize).saturating_sub(whole.nodes.len()));
        for (part, outside, moved) in rest {
            whole.append(part, &outside, &moved)?;
        }
        Some(whole)
    }

    /// Adds the nodes of the next part of the document, which know where
    /// they lie ([`Self::join`]).
    fn append(&mut self, mut part: Self, outside: &Outside, moved: &Moved) -> Option<()> {
        let levels = outside.open.len();
        if levels != self.open.len() || moved.base as usize != self.nodes.len() {
            return None;
        }
        self.values
            .more
            .push(std::mem::take(&mut part.values.first));
        self.values.more.append(&mut part.values.more);
        self.declarations
            .extend(part.declarations.drain(moved.skipped as usize..));
        self.nodes
            .extend_from_slice(part.nodes.get(moved.own as usize..)?);
        // What the part added to an open node follows that node's
        // children so far.
        let still = levels - outside.closed.len();
        for level in 0..levels {
            let stands = *outside.open.get(level)?;
            let first = part.nodes.get(stands as usize)?.first_child();
            if first == NONE {
                continue;
            }
            let last = if level < still {
                *part.last_child.get(level)?
            } else {
                outside.closed.get(levels - 1 - level)?.0
            };
            match *self.last_child.get(level)? {
                NONE => {
                    let open = *self.open.get(level)?;
                    self.nodes
                        .get_mut(open as usize)?
                        .set_link(0, moved.at(first));
                }
                before => self.nodes.get_mut(before as usize)?.next = moved.at(first),
            }
            *self.last_child.get_mut(level)? = moved.at(last);
        }
        // An open node the part closed ends with the node that was the
        // last when it closed: one of the part's, or the last before it.
        for (i, &(_, last)) in outside.closed.iter().enumerate() {
            let open = *self.open.get(levels - 1 - i)?;
            let last = match last.checked_sub(moved.own) {
                Some(i) => moved.base + i,
                None => moved.base.checked_sub(1)?,
            };
            self.nodes.get_mut(open as usize)?.last_descendant = last;
        }
        self.open.truncate(still);
        self.last_child.truncate(still);
        self.open
            .extend(part.open.get(still..)?.iter().map(|k| moved.at(*k)));
        self.last_child
            .extend(part.last_child.get(still..)?.iter().map(|k| moved.at(*k)));
        Some(())
    }

    /// Adds one event.
    ///
    /// # Errors
    /// [`ErrorKind::Limit`] if the tree would exceed `u32::MAX - 1` nodes.
    pub fn event(&mut self, event: Event) -> Result<(), XmlError> {
        match event {
            Event::Text(t) | Event::CData(t) => self.text.push_str(&t),
            Event::StartEntity(_) => {
                let location = self.entity_location.take();
                self.entities.push(location);
            }
            Event::EndEntity(_) => {
                self.entities.pop();
            }
            Event::SkippedEntity(_) | Event::XmlDeclaration { .. } | Event::Doctype { .. } => {}
            Event::Comment(c) => self.comment(&c)?,
            Event::ProcessingInstruction { target, data } => {
                self.processing_instruction(&target, &data)?;
            }
            Event::StartElement(start) => {
                let attributes: Vec<_> = start
                    .attributes
                    .iter()
                    .map(crate::Attribute::as_attribute_ref)
                    .collect();
                let namespaces: Vec<_> = start
                    .namespaces
                    .iter()
                    .map(|n| crate::NamespaceRef {
                        prefix: n.prefix.as_deref(),
                        uri: &n.uri,
                    })
                    .collect();
                self.start(&crate::StartTag {
                    name: start.name.as_name_ref(),
                    attributes: &attributes,
                    namespaces: &namespaces,
                    empty: start.empty,
                })?;
            }
            Event::EndElement(_) => self.end_tag()?,
        }
        Ok(())
    }

    /// Adds an element with the attributes and namespace declarations of
    /// its start tag, and leaves it open.
    fn start(&mut self, start: &crate::StartTag<'_>) -> Result<(), XmlError> {
        self.flush_text()?;
        let mut node = Node::new(NodeKind::Element, NONE);
        node.name = self.qname(&start.name)?;
        if !start.namespaces.is_empty() {
            let declarations = start
                .namespaces
                .iter()
                .map(|d| (Arc::from(d.prefix.unwrap_or("")), Arc::from(d.uri)))
                .collect();
            node.set_link(2, self.declare(declarations)?);
        }
        let element = self.add_child(node)?;
        let outer = self.entity_depths.last().copied().unwrap_or(0);
        if let Some(location) = self
            .entities
            .get(outer..)
            .and_then(|inner| inner.iter().rev().flatten().next())
        {
            self.entity_bases
                .insert(u64::from(element), Arc::clone(location));
        }
        self.entity_depths.push(self.entities.len());
        let mut prev = NONE;
        for attr in start.attributes {
            let mut a = Node::new(NodeKind::Attribute, element);
            a.name = self.qname(&attr.name)?;
            self.set_value(&mut a, &attr.value)?;
            a.declared = attr.declared;
            let index = self.push(a)?;
            if let Some(n) = self.nodes.get_mut(index as usize) {
                n.last_descendant = index;
            }
            if prev == NONE {
                if let Some(e) = self.nodes.get_mut(element as usize) {
                    e.set_link(1, index);
                }
            } else if let Some(p) = self.nodes.get_mut(prev as usize) {
                p.next = index;
            }
            prev = index;
        }
        self.open.push(element);
        self.last_child.push(NONE);
        Ok(())
    }

    /// Closes the element an end tag ends.
    fn end_tag(&mut self) -> Result<(), XmlError> {
        self.flush_text()?;
        self.entity_depths.pop();
        if self.open.len() > 1 {
            // An element that was open where the part begins: what closes
            // it is said to the node it stands for when the parts are
            // joined. Only a parser's end tag closes one, so this is
            // looked at here and not for every node a query closes.
            if let Some(outside) = &mut self.outside
                && self.open.len() + outside.closed.len() <= outside.open.len()
            {
                let last_child = self.last_child.last().copied().unwrap_or(NONE);
                let last = u32::try_from(self.nodes.len().saturating_sub(1)).unwrap_or(NONE);
                outside.closed.push((last_child, last));
            }
            self.close();
        }
        Ok(())
    }

    /// Adds the next event of `parser`, as [`TreeBuilder::event`] does,
    /// and notes where an external entity that starts here was loaded
    /// from, so that the elements written in it have its location as
    /// their base URI.
    ///
    /// # Errors
    /// As [`TreeBuilder::event`].
    pub fn event_of(&mut self, parser: &Parser<'_>, event: Event) -> Result<(), XmlError> {
        if matches!(event, Event::StartEntity(_)) {
            self.entity_location = parser.entity_location().map(Arc::from);
        }
        self.event(event)
    }

    /// Finishes the document and returns the tree.
    ///
    /// # Errors
    /// [`ErrorKind::Limit`] if pending text would exceed the node limit.
    pub fn finish(self) -> Result<Arc<Tree>, XmlError> {
        self.finish_marked(None)
    }

    /// [`Self::finish`] for a tree whose mark was taken before it was
    /// built ([`TreeMark::early`]); with `None` the tree is marked now.
    ///
    /// # Errors
    /// As [`Self::finish`].
    pub fn finish_marked(mut self, mark: Option<TreeMark>) -> Result<Arc<Tree>, XmlError> {
        self.flush_text()?;
        while !self.open.is_empty() {
            self.close();
        }
        Ok(Arc::new(Tree {
            mark: mark.unwrap_or_else(TreeMark::fresh),
            nodes: self.nodes,
            names: self.table,
            values: self.values,
            declarations: self.declarations,
            document_uri: self.document_uri,
            base_uri: self.base_uri,
            entity_bases: self.entity_bases,
            unparsed: self.unparsed,
            ids: std::sync::OnceLock::new(),
            kept: std::sync::OnceLock::new(),
        }))
    }
}

impl crate::Handler for TreeBuilder {
    fn start_element(&mut self, start: &crate::StartTag<'_>) -> Result<(), XmlError> {
        self.start(start)
    }

    fn end_element(&mut self, _name: &crate::NameRef<'_>) -> Result<(), XmlError> {
        self.end_tag()
    }

    fn text(&mut self, text: &str) -> Result<(), XmlError> {
        self.text.push_str(text);
        Ok(())
    }

    fn event(&mut self, event: Event, location: Option<&str>) -> Result<(), XmlError> {
        if matches!(event, Event::StartEntity(_)) {
            self.entity_location = location.map(Arc::from);
        }
        self.event(event)
    }
}

/// Parses a document into a [`Tree`]. `options.base_uri` becomes the
/// document URI and base URI (the base URI alone for an
/// [`unnamed`](crate::ParseOptions::unnamed) document).
///
/// # Errors
/// The first parse error, or [`ErrorKind::Limit`] for a document too large
/// for an in-memory tree.
pub fn parse_tree(input: &[u8], options: ParseOptions<'_>) -> Result<Arc<Tree>, XmlError> {
    let mut parser = Parser::from_bytes(input, options)?;
    let mut builder = TreeBuilder::located(&options);
    let total = input.len() as u64;
    while parser.read(&mut builder)? {
        builder.progress(parser.position(), total);
    }
    builder.unparsed_entities(parser.unparsed_entities());
    builder.finish()
}

/// Parses a document into a [`Tree`], and gives the declarations of its
/// DTD as well (`None` without a document type declaration), for DTD
/// validation.
///
/// # Errors
/// As [`parse_tree`].
pub fn parse_document(
    input: &[u8],
    options: ParseOptions<'_>,
) -> Result<(Arc<Tree>, Option<crate::doctype::DocumentType>), XmlError> {
    let mut parser = Parser::from_bytes(input, options)?;
    let mut builder = TreeBuilder::located(&options);
    let total = input.len() as u64;
    while parser.read(&mut builder)? {
        builder.progress(parser.position(), total);
    }
    builder.unparsed_entities(parser.unparsed_entities());
    let dtd = parser.document_type().cloned();
    Ok((builder.finish()?, dtd))
}

/// How two trees differ, for a test that holds one reader to another:
/// every node with its kind, name as written, links, value and
/// namespace declarations, and what the trees say of themselves. `None`
/// for trees that are the same but for their marks.
#[cfg(test)]
pub(crate) fn differs(a: &Tree, b: &Tree) -> Option<String> {
    if a.nodes.len() != b.nodes.len() {
        return Some(format!("{} nodes and {}", a.nodes.len(), b.nodes.len()));
    }
    for (i, (x, y)) in a.nodes.iter().zip(&b.nodes).enumerate() {
        let name = |t: &Tree, n: &Node| {
            t.names.get(n.name).map(|q| {
                (
                    q.namespace().map(str::to_owned),
                    q.prefix().map(str::to_owned),
                    q.local_name().to_owned(),
                )
            })
        };
        let declared = |t: &Tree, n: &Node| t.declarations.get(n.namespaces() as usize).cloned();
        let same = x.kind == y.kind
            && name(a, x) == name(b, y)
            && (x.parent, x.next, x.last_descendant) == (y.parent, y.next, y.last_descendant)
            && (x.first_child(), x.first_attribute()) == (y.first_child(), y.first_attribute())
            && declared(a, x) == declared(b, y)
            && a.value(x) == b.value(y)
            && (x.declared, x.unescaped) == (y.declared, y.unescaped);
        if !same {
            return Some(format!(
                "node {i}: {x:?} {:?} {:?} {:?} and {y:?} {:?} {:?} {:?}",
                name(a, x),
                a.value(x),
                declared(a, x),
                name(b, y),
                b.value(y),
                declared(b, y)
            ));
        }
    }
    let names = |t: &Tree| -> Vec<String> {
        (t.names.first.iter().flatten())
            .chain(&t.names.more)
            .map(ToString::to_string)
            .collect()
    };
    if names(a) != names(b) {
        return Some(format!("names {:?} and {:?}", names(a), names(b)));
    }
    let of = |t: &Tree| {
        (
            t.document_uri.clone(),
            t.base_uri.clone(),
            t.entity_bases.len(),
            t.unparsed.len(),
        )
    };
    (of(a) != of(b)).then(|| format!("{:?} and {:?}", of(a), of(b)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn tree(xml: &str) -> Arc<Tree> {
        parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap()
    }

    #[test]
    fn keeps_unparsed_entities() {
        let t = parse_tree(
            br#"<!DOCTYPE d [
              <!NOTATION gif SYSTEM "gif">
              <!ENTITY pic SYSTEM "img/pic.gif" NDATA gif>
              <!ENTITY pic SYSTEM "second.gif" NDATA gif>
              <!ENTITY logo PUBLIC "-//X//Logo//EN" "urn:x:logo" NDATA gif>
              <!ENTITY text "parsed">
            ]><d/>"#,
            ParseOptions {
                base_uri: Some("http://example.com/a/doc.xml"),
                ..ParseOptions::default()
            },
        )
        .unwrap();
        let root = t.root_handle();
        assert_eq!(
            root.unparsed_entity("pic"),
            Some((Arc::from("http://example.com/a/img/pic.gif"), None))
        );
        assert_eq!(
            root.unparsed_entity("logo"),
            Some((Arc::from("urn:x:logo"), Some(Arc::from("-//X//Logo//EN"))))
        );
        assert_eq!(root.unparsed_entity("text"), None);
        let d = root.children().next().unwrap();
        assert_eq!(d.unparsed_entity("pic"), None);
    }

    #[test]
    fn layout_and_links() {
        let t = tree("<?pi x?><a xmlns:p='u' p:x='1' y='2'>t<b/>&amp;<![CDATA[c]]><!--k--></a>");
        let doc = t.root_handle();
        let kids: Vec<_> = doc.children().map(|n| n.kind()).collect();
        assert_eq!(kids, [NodeKind::ProcessingInstruction, NodeKind::Element]);
        let a = doc.children().nth(1).unwrap();
        let attrs: Vec<_> = a
            .attributes()
            .map(|n| n.name().unwrap().to_string())
            .collect();
        assert_eq!(attrs, ["p:x", "y"]);
        let kids: Vec<_> = a.children().map(|n| n.kind()).collect();
        assert_eq!(
            kids,
            [
                NodeKind::Text,
                NodeKind::Element,
                NodeKind::Text,
                NodeKind::Comment
            ]
        );
        // Entity expansion and CDATA merge into one text node.
        assert_eq!(a.children().nth(2).unwrap().string_value(), "&c");
        assert_eq!(a.string_value(), "t&c");
        assert_eq!(doc.string_value(), "t&c");
        let x = a.attributes().next().unwrap();
        assert_eq!(x.name().unwrap().namespace(), Some("u"));
        assert_eq!(x.parent(), Some(a.clone()));
        assert!(doc < a && a < x);
        let ns = t.in_scope_namespaces(a.key());
        assert!(ns.iter().any(|(p, u)| &**p == "p" && &**u == "u"));
        assert!(ns.iter().any(|(p, _)| &**p == "xml"));
    }

    #[test]
    fn unescaped_text_is_a_node_of_its_own() {
        let mut b = TreeBuilder::new();
        b.start_element(QName::new(None, None, "a"), Vec::new())
            .unwrap();
        b.text("x");
        b.text_unescaped("<b/>").unwrap();
        b.text("y");
        b.end().unwrap();
        let tree = b.finish().unwrap();
        let a = tree.root_handle().children().next().unwrap();
        let texts: Vec<(String, bool)> = a
            .children()
            .map(|t| (t.string_value(), t.escaping_disabled()))
            .collect();
        assert_eq!(
            texts,
            vec![
                ("x".to_owned(), false),
                ("<b/>".to_owned(), true),
                ("y".to_owned(), false)
            ]
        );
    }

    #[test]
    fn in_scope_namespaces_nearest_first() {
        // The `xml` binding first, then each prefix once, as its nearest
        // declaration binds it; a default namespace undeclared on the
        // way is not in scope, whatever an element further up declares.
        let t =
            tree("<a xmlns='u' xmlns:p='one' xmlns:q='q'><b xmlns='' xmlns:p='two'><c/></b></a>");
        let scope = |k: u64| -> Vec<(String, String)> {
            t.in_scope_namespaces(NodeKey(k))
                .iter()
                .map(|(p, u)| (p.to_string(), u.to_string()))
                .collect()
        };
        let pair = |p: &str, u: &str| (p.to_owned(), u.to_owned());
        let a = scope(1);
        assert_eq!(a[0], pair("xml", XML_NS));
        assert_eq!(a.len(), 4);
        assert!(a.contains(&pair("", "u")) && a.contains(&pair("p", "one")));
        for k in [2, 3] {
            let inner = scope(k);
            assert_eq!(inner[0], pair("xml", XML_NS));
            assert_eq!(inner.len(), 3, "{inner:?}");
            assert!(inner.contains(&pair("p", "two")) && inner.contains(&pair("q", "q")));
        }
    }

    #[test]
    fn undeclared_default_namespace() {
        let t = tree("<a xmlns='u'><b xmlns=''/></a>");
        let b = t
            .root_handle()
            .children()
            .next()
            .unwrap()
            .children()
            .next()
            .unwrap();
        assert_eq!(b.name().unwrap().namespace(), None);
        assert!(
            !t.in_scope_namespaces(b.key())
                .iter()
                .any(|(p, _)| p.is_empty())
        );
    }

    #[test]
    fn lends_leaf_values_and_knows_elements_without_declarations() {
        let t = tree("<a xmlns:p='u' x='1'><b>t<!--k--><?pi d?></b><c xmlns='v'><d/></c></a>");
        let a = t.root_handle().children().next().unwrap();
        let [b, c] = a.children().collect::<Vec<_>>().try_into().unwrap();
        // The values of leaves are lent; an element's or a document's is
        // put together, so it is not.
        let x = a.attributes().next().unwrap();
        assert_eq!(t.string_value_ref(x.key()), Some("1"));
        let leaves: Vec<_> = b.children().collect();
        let values: Vec<_> = leaves.iter().map(NodeHandle::string_value_cow).collect();
        assert_eq!(values, ["t", "k", "d"]);
        assert!(
            values
                .iter()
                .all(|v| matches!(v, std::borrow::Cow::Borrowed(_)))
        );
        assert_eq!(t.string_value_ref(b.key()), None);
        assert_eq!(t.string_value_ref(t.root()), None);
        assert_eq!(b.string_value_cow(), "t");
        // Only an element with declarations of its own can have other
        // namespaces in scope than its parent.
        assert!(a.declares_namespaces());
        assert!(!b.declares_namespaces());
        assert!(c.declares_namespaces());
        let d = c.children().next().unwrap();
        assert!(!d.declares_namespaces());
        assert_eq!(
            t.in_scope_namespaces(d.key()),
            t.in_scope_namespaces(c.key())
        );
    }

    #[test]
    fn base_uri() {
        let t = parse_tree(
            b"<a xml:base='http://x.org/d/'><b xml:base='e/f.xml'/></a>",
            ParseOptions {
                base_uri: Some("file:///doc.xml"),
                ..ParseOptions::default()
            },
        )
        .unwrap();
        let a = t.root_handle().children().next().unwrap();
        let b = a.children().next().unwrap();
        assert_eq!(
            t.base_uri(b.key()).as_deref(),
            Some("http://x.org/d/e/f.xml")
        );
        assert_eq!(
            t.document_uri(NodeKey(0)).as_deref(),
            Some("file:///doc.xml")
        );
        assert_eq!(t.document_uri(a.key()), None);
    }

    #[test]
    fn an_unnamed_document_has_a_base_uri_and_no_document_uri() {
        let t = parse_tree(
            b"<a><b xml:base='e/f.xml'/></a>",
            ParseOptions {
                base_uri: Some("file:///s/main.xsl"),
                unnamed: true,
                ..ParseOptions::default()
            },
        )
        .unwrap();
        let a = t.root_handle().children().next().unwrap();
        let b = a.children().next().unwrap();
        assert_eq!(t.base_uri(a.key()).as_deref(), Some("file:///s/main.xsl"));
        assert_eq!(t.base_uri(b.key()).as_deref(), Some("file:///s/e/f.xml"));
        assert_eq!(t.document_uri(NodeKey(0)), None);
    }

    #[test]
    fn base_uri_in_external_entities() {
        /// Serves one external entity from memory.
        struct One;
        impl crate::EntityResolver for One {
            fn resolve(
                &self,
                _public_id: Option<&str>,
                system_id: &str,
                _base: Option<&str>,
            ) -> std::io::Result<(Box<dyn std::io::Read>, String)> {
                assert_eq!(system_id, "dir/e.xml");
                Ok((
                    Box::new(&b"<x><y xml:base='sub/'/><z/></x><?p at the top?>"[..]),
                    "file:///dir/e.xml".to_owned(),
                ))
            }
        }
        let t = parse_tree(
            b"<!DOCTYPE a [<!ENTITY e SYSTEM 'dir/e.xml'><!ENTITY i '<in/>'>]><a>&e;<b>&i;</b></a>",
            ParseOptions {
                base_uri: Some("file:///doc.xml"),
                resolver: Some(&One),
                ..ParseOptions::default()
            },
        )
        .unwrap();
        let base = |path: &[usize]| {
            let mut n = t.root_handle();
            for i in path {
                let child = n.children().nth(*i).unwrap();
                n = child;
            }
            t.base_uri(n.key()).as_deref().map(str::to_owned).unwrap()
        };
        // `a` and `b` are written in the document, `x` and its children
        // in the external entity, `in` in an internal one.
        assert_eq!(base(&[0]), "file:///doc.xml");
        assert_eq!(base(&[0, 0]), "file:///dir/e.xml");
        assert_eq!(base(&[0, 0, 0]), "file:///dir/sub/");
        assert_eq!(base(&[0, 0, 1]), "file:///dir/e.xml");
        // A processing instruction at the top of the entity has the
        // entity's location too, unlike the text and comments there.
        assert_eq!(base(&[0, 1]), "file:///dir/e.xml");
        assert_eq!(base(&[0, 2]), "file:///doc.xml");
        assert_eq!(base(&[0, 2, 0]), "file:///doc.xml");
    }

    #[test]
    fn fragments() {
        let mut b = TreeBuilder::fragment();
        b.start_element(QName::local("a"), vec![(Arc::from("p"), Arc::from("u"))])
            .unwrap();
        b.attribute(QName::local("x"), "1").unwrap();
        b.namespace("q", "v").unwrap();
        b.text("t");
        b.text("u");
        b.start_element(QName::new(Some("u"), Some("p"), "b"), Vec::new())
            .unwrap();
        b.end().unwrap();
        b.comment("c").unwrap();
        // Attributes come before children.
        assert!(b.attribute(QName::local("y"), "2").is_err());
        b.end().unwrap();
        // One root only.
        assert!(b.comment("d").is_err());
        let t = b.finish().unwrap();
        let a = t.root_handle();
        assert_eq!(a.kind(), NodeKind::Element);
        assert_eq!(a.parent(), None);
        assert_eq!(a.attributes().count(), 1);
        let kinds: Vec<_> = a.children().map(|n| n.kind()).collect();
        assert_eq!(
            kinds,
            [NodeKind::Text, NodeKind::Element, NodeKind::Comment]
        );
        assert_eq!(a.string_value(), "tu");
        let ns = t.in_scope_namespaces(a.key());
        assert!(ns.iter().any(|(p, u)| &**p == "q" && &**u == "v"));

        // A text node may be the root, even an empty one.
        let mut b = TreeBuilder::fragment();
        b.text_root("").unwrap();
        let t = b.finish().unwrap();
        assert_eq!(t.root_handle().kind(), NodeKind::Text);

        // A document keeps text at its top level.
        let mut b = TreeBuilder::fragment();
        b.start_document().unwrap();
        b.text("x");
        b.end().unwrap();
        assert_eq!(b.finish().unwrap().root_handle().string_value(), "x");
    }

    #[test]
    fn a_copy_takes_the_base_uri_of_its_original() {
        let root_base = |xml_base: Option<&str>| {
            let mut b = TreeBuilder::fragment().with_base_uri(Some("http://example.com/s/"));
            b.start_element(QName::local("e"), Vec::new()).unwrap();
            if let Some(v) = xml_base {
                let name = QName::new(Some(XML_NS), Some("xml"), "base");
                b.attribute(name, v).unwrap();
            }
            b.end().unwrap();
            b.copied_base_uri("http://example.com/o/");
            let t = b.finish().unwrap();
            t.base_uri(t.root()).map(|u| u.to_string())
        };
        assert_eq!(root_base(None).as_deref(), Some("http://example.com/o/"));
        // Its own xml:base is resolved against the builder's base URI.
        assert_eq!(
            root_base(Some("x/")).as_deref(),
            Some("http://example.com/s/x/")
        );
    }

    #[test]
    fn rename_open_element() {
        let mut b = TreeBuilder::fragment();
        assert!(b.rename_open(QName::local("x")).is_err());
        b.start_element(QName::new(Some("u"), Some("p"), "e"), Vec::new())
            .unwrap();
        b.rename_open(QName::new(Some("u"), Some("q"), "e"))
            .unwrap();
        b.text("t");
        assert!(b.rename_open(QName::local("x")).is_err());
        b.end().unwrap();
        let t = b.finish().unwrap();
        let root = t.root_handle();
        assert_eq!(root.name().unwrap().prefix(), Some("q"));
    }

    /// The tree of `xml` built from events, without a word about how
    /// much of the document is read.
    fn from_events(xml: &str) -> Arc<Tree> {
        let mut parser = Parser::from_bytes(xml.as_bytes(), ParseOptions::default()).unwrap();
        let mut builder = TreeBuilder::new();
        while let Some(e) = parser.next_event().unwrap() {
            builder.event_of(&parser, e).unwrap();
        }
        builder.finish().unwrap()
    }

    fn dump(tree: &Tree) -> Vec<String> {
        (0..tree.len() as u64)
            .map(|i| {
                let k = NodeKey(i);
                format!(
                    "{:?} {:?} {:?} {:?} {:?} {:?}",
                    tree.kind(k),
                    tree.name(k),
                    tree.parent(k),
                    tree.next_sibling(k),
                    tree.first_attribute(k),
                    tree.string_value_ref(k),
                )
            })
            .collect()
    }

    #[test]
    fn makes_room_for_the_rest_of_a_document() {
        // Many nodes, evenly spread: the table grows once past its small
        // start, to little more than it needs, and holds the same tree.
        let items: String = (0..20_000)
            .map(|i| format!("<i n='{i}'>text {i}</i>\n"))
            .collect();
        let xml = format!("<list>{items}</list>");
        let even = tree(&xml);
        assert_eq!(even.len(), 80_002);
        assert!(
            even.nodes.capacity() < even.len() + even.len() / 4 + 2 * SMALL_TABLE,
            "{} nodes in room for {}",
            even.len(),
            even.nodes.capacity()
        );
        assert_eq!(dump(&even), dump(&from_events(&xml)));
        // Nodes that come thicker at the end than at the start: the room
        // made was too little, and more is made.
        let sparse = "x".repeat(200);
        let thin: String = (0..3_000).map(|_| format!("<t>{sparse}</t>")).collect();
        let thick: String = (0..40_000).map(|_| "<d a='1'/>").collect();
        let xml = format!("<list>{thin}{thick}</list>");
        let uneven = tree(&xml);
        assert_eq!(uneven.len(), 2 + 6_000 + 80_000);
        assert_eq!(dump(&uneven), dump(&from_events(&xml)));
    }

    #[test]
    fn room_that_cannot_be_had_is_not_an_error() {
        let mut b = TreeBuilder::new();
        b.reserve(usize::MAX);
        b.reserve(10);
        b.progress(0, 100);
        b.progress(100, 100);
        b.progress(200, 100);
        b.start_element(QName::local("a"), Vec::new()).unwrap();
        b.text("x");
        b.end().unwrap();
        assert_eq!(b.finish().unwrap().len(), 3);
    }

    #[test]
    fn values_are_kept_in_one_block() {
        // Every kind of node with a value reads back what it was given,
        // empty values and values of several bytes for a character too.
        let mut b = TreeBuilder::fragment();
        b.start_element(QName::local("a"), Vec::new()).unwrap();
        b.namespace("p", "urn:p").unwrap();
        b.namespace("p", "urn:q").unwrap();
        b.attribute(QName::local("empty"), "").unwrap();
        b.attribute(QName::local("x"), "žluť").unwrap();
        b.text("one ");
        b.text("text");
        b.comment("c").unwrap();
        b.processing_instruction("pi", "data").unwrap();
        b.text_unescaped("<raw>").unwrap();
        b.start_element(QName::local("b"), Vec::new()).unwrap();
        b.end().unwrap();
        b.text("ő");
        b.end().unwrap();
        let t = b.finish().unwrap();
        let values: Vec<_> = (0..t.len() as u64)
            .map(|i| (t.kind(NodeKey(i)), t.string_value_ref(NodeKey(i))))
            .collect();
        assert_eq!(
            values,
            [
                (NodeKind::Element, None),
                (NodeKind::Attribute, Some("")),
                (NodeKind::Attribute, Some("žluť")),
                (NodeKind::Text, Some("one text")),
                (NodeKind::Comment, Some("c")),
                (NodeKind::ProcessingInstruction, Some("data")),
                (NodeKind::Text, Some("<raw>")),
                (NodeKind::Element, None),
                (NodeKind::Text, Some("ő")),
            ]
        );
        assert_eq!(t.string_value(NodeKey(0)), "one text<raw>ő");
        // The second declaration of a prefix replaces the first.
        let scope = t.in_scope_namespaces(NodeKey(0));
        assert_eq!(scope.len(), 2);
        assert_eq!((&*scope[1].0, &*scope[1].1), ("p", "urn:q"));
        assert!(t.declares_namespaces(NodeKey(0)));
        assert!(!t.declares_namespaces(NodeKey(7)));

        // A namespace node and an empty text node as roots.
        let mut b = TreeBuilder::fragment();
        b.namespace("p", "urn:p").unwrap();
        assert_eq!(b.finish().unwrap().string_value(NodeKey(0)), "urn:p");
        let mut b = TreeBuilder::fragment();
        b.text_root("").unwrap();
        assert_eq!(b.finish().unwrap().string_value_ref(NodeKey(0)), Some(""));
    }

    #[test]
    fn values_go_on_in_further_blocks() {
        // More values than one block holds, and one longer than a block:
        // each node still reads its own.
        let long = "x".repeat(BLOCK + 1000);
        let mut xml = String::from("<a>");
        for i in 0..4000 {
            xml.push_str(&format!("<b n='{i}'>text number {i} of this document</b>"));
        }
        xml.push_str(&format!("<c>{long}</c><d>after</d></a>"));
        let t = tree(&xml);
        assert!(!t.values.more.is_empty());
        let mut texts = 0;
        for k in 0..t.len() as u64 {
            let key = NodeKey(k);
            if t.kind(key) == NodeKind::Text {
                let v = t.string_value(key);
                assert!(
                    v == long
                        || v == "after"
                        || v == format!("text number {texts} of this document"),
                    "{v}"
                );
                texts += 1;
            }
        }
        assert_eq!(texts, 4002);
    }

    /// The nodes below `origin` that are no attributes, found link by
    /// link.
    fn nodes_below(t: &Tree, origin: NodeKey, out: &mut Vec<NodeKey>) {
        let mut child = t.first_child(origin);
        while let Some(c) = child {
            out.push(c);
            nodes_below(t, c, out);
            child = t.next_sibling(c);
        }
    }

    /// What `next_below` finds below `origin`, asked again from each
    /// answer and each pause, reading `limit` nodes at a time.
    fn scanned(
        t: &dyn TreeSource,
        origin: NodeKey,
        kind: Option<NodeKind>,
        name: (Option<&str>, Option<&str>),
        limit: usize,
    ) -> Vec<NodeKey> {
        let mut found = Vec::new();
        let mut after = origin;
        loop {
            match t.next_below(origin, after, kind, name.0, name.1, limit) {
                Scan::Found(next) => {
                    found.push(next);
                    after = next;
                }
                Scan::Paused(at) => {
                    assert_ne!(at, after, "a pause goes forward");
                    after = at;
                }
                Scan::End => return found,
            }
        }
    }

    /// A tree that answers `next_below` as a source does that has only
    /// its links: with the default of [`TreeSource`].
    #[derive(Debug)]
    struct Linked(Arc<Tree>);

    impl TreeSource for Linked {
        fn tree_id(&self) -> TreeId {
            self.0.tree_id()
        }
        fn place(&self) -> Option<&urdr_xdm::Place> {
            self.0.place()
        }
        fn kind(&self, node: NodeKey) -> NodeKind {
            self.0.kind(node)
        }
        fn name(&self, node: NodeKey) -> Option<QName> {
            self.0.name(node)
        }
        fn string_value(&self, node: NodeKey) -> String {
            self.0.string_value(node)
        }
        fn parent(&self, node: NodeKey) -> Option<NodeKey> {
            self.0.parent(node)
        }
        fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
            self.0.first_child(node)
        }
        fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
            self.0.next_sibling(node)
        }
        fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
            self.0.first_attribute(node)
        }
        fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
            self.0.next_attribute(node)
        }
        fn root(&self) -> NodeKey {
            self.0.root()
        }
        fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
            self.0.in_scope_namespaces(node)
        }
        fn base_uri(&self, node: NodeKey) -> Option<Arc<str>> {
            self.0.base_uri(node)
        }
        fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
            self.0.document_uri(node)
        }
        fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
            self.0.compare(a, b)
        }
    }

    #[test]
    fn the_next_node_below_is_found_in_the_table() {
        // Attributes, text, comments and elements of other names lie
        // between; names differ by prefix, by namespace and by local name.
        let t = tree(
            "<a xmlns:p='u' xmlns:q='u' x='1'>t<b y='2'><p:b/><!--c--><b>u<q:b z='3'/></b></b>\
             <c><b/><?b d?></c><p:b>v</p:b><b/></a>",
        );
        assert!(t.scans());
        let linked = Linked(tree(
            "<a xmlns:p='u' xmlns:q='u' x='1'>t<b y='2'><p:b/><!--c--><b>u<q:b z='3'/></b></b>\
             <c><b/><?b d?></c><p:b>v</p:b><b/></a>",
        ));
        assert!(!linked.scans());
        let kinds = [
            None,
            Some(NodeKind::Element),
            Some(NodeKind::Text),
            Some(NodeKind::Comment),
            Some(NodeKind::ProcessingInstruction),
            Some(NodeKind::Attribute),
        ];
        let names = [
            (None, None),
            (Some(""), Some("b")),
            (Some("u"), Some("b")),
            (None, Some("b")),
            (Some("u"), None),
            (Some(""), None),
            (Some("u"), Some("c")),
        ];
        for origin in 0..t.len() as u64 {
            let origin = NodeKey(origin);
            let mut all = Vec::new();
            if !matches!(t.kind(origin), NodeKind::Attribute) {
                nodes_below(&t, origin, &mut all);
            }
            for kind in kinds {
                for name in names {
                    let expected: Vec<NodeKey> = all
                        .iter()
                        .copied()
                        .filter(|&k| kind.is_none_or(|kind| t.kind(k) == kind))
                        .filter(|&k| {
                            name == (None, None)
                                || t.name(k).is_some_and(|q| {
                                    name.0.is_none_or(|ns| ns == q.namespace().unwrap_or(""))
                                        && name.1.is_none_or(|l| l == q.local_name())
                                })
                        })
                        .collect();
                    for limit in [0, 1, 2, 3, 1000] {
                        let says = format!("{origin:?} {kind:?} {name:?} {limit}");
                        assert_eq!(scanned(&*t, origin, kind, name, limit), expected, "{says}");
                        if t.kind(origin) != NodeKind::Attribute {
                            assert_eq!(
                                scanned(&linked, origin, kind, name, limit),
                                expected,
                                "linked {says}"
                            );
                        }
                    }
                }
            }
        }
        // A key of no node finds nothing.
        let none =
            |origin, after| t.next_below(NodeKey(origin), NodeKey(after), None, None, None, 9);
        assert_eq!(none(999, 999), Scan::End);
        assert_eq!(none(0, 999), Scan::End);
        assert_eq!(none(u64::MAX, 0), Scan::End);
    }

    #[test]
    fn a_node_is_small() {
        // A tree has a node for every node of its document: 32 bytes
        // each, whatever a pointer takes.
        assert_eq!(std::mem::size_of::<Node>(), 32);
    }

    /// A document of more names than lie in the tree itself, and more
    /// than a scan knows by their places: 80 element names, each also
    /// with two prefixes of one namespace and in another namespace, an
    /// attribute name for each, and processing instructions named as
    /// the elements are. Each comes three times.
    fn many_names() -> (String, Vec<(NodeKind, Option<String>)>) {
        let mut xml = String::from("<r xmlns:p='u' xmlns:q='u' xmlns:o='v'>");
        let mut nodes = vec![
            (NodeKind::Document, None),
            (NodeKind::Element, Some("r".to_owned())),
        ];
        for round in 0..3 {
            for i in 0..80 {
                xml.push_str(&format!(
                    "<e{i} a{i}='{round}'><p:e{i}/><q:e{i}>{i}</q:e{i}><o:e{i}/><?e{i} d?></e{i}>"
                ));
                nodes.extend([
                    (NodeKind::Element, Some(format!("e{i}"))),
                    (NodeKind::Attribute, Some(format!("a{i}"))),
                    (NodeKind::Element, Some(format!("p:e{i}"))),
                    (NodeKind::Element, Some(format!("q:e{i}"))),
                    (NodeKind::Text, None),
                    (NodeKind::Element, Some(format!("o:e{i}"))),
                    (NodeKind::ProcessingInstruction, Some(format!("e{i}"))),
                ]);
            }
        }
        xml.push_str("</r>");
        (xml, nodes)
    }

    #[test]
    fn a_tree_has_each_of_its_names_once() {
        let (xml, nodes) = many_names();
        let t = tree(&xml);
        // `r`, and for each of the 80: the element's name (which the
        // processing instruction has too), the attribute's, and the
        // three with a prefix.
        assert_eq!(INLINE_NAMES + t.names.more.len(), 1 + 80 * 5);
        let found: Vec<_> = (0..t.len() as u64)
            .map(|k| {
                let k = NodeKey(k);
                (t.kind(k), t.name(k).map(|q| q.to_string()))
            })
            .collect();
        assert_eq!(found, nodes);
        // The prefix a name was written with tells two names apart that
        // are equal as names, and the namespace is the one it stood for.
        let name = |k| t.name(NodeKey(k)).unwrap();
        assert_eq!(name(4), name(5));
        assert_eq!(name(4).namespace(), Some("u"));
        assert_eq!(name(7).namespace(), Some("v"));
        assert_ne!(name(4), name(7));
        assert_eq!(name(2).namespace(), None);
        assert_eq!(t.string_value(NodeKey(6)), "0");
        assert_eq!(t.string_value(NodeKey(3)), "0");
    }

    #[test]
    fn a_scan_knows_names_beyond_those_it_knows_by_place() {
        let (xml, _) = many_names();
        let t = tree(&xml);
        let origin = t.root();
        let mut all = Vec::new();
        nodes_below(&t, origin, &mut all);
        let names = [
            (Some(""), Some("e0")),
            (Some("u"), Some("e1")),
            (Some("u"), Some("e79")),
            (Some("v"), Some("e40")),
            (None, Some("e79")),
            (Some("v"), None),
            (Some(""), Some("r")),
            (Some("u"), Some("a3")),
        ];
        for kind in [None, Some(NodeKind::Element)] {
            for name in names {
                let expected: Vec<NodeKey> = all
                    .iter()
                    .copied()
                    .filter(|&k| kind.is_none_or(|kind| t.kind(k) == kind))
                    .filter(|&k| {
                        t.name(k).is_some_and(|q| {
                            name.0.is_none_or(|ns| ns == q.namespace().unwrap_or(""))
                                && name.1.is_none_or(|l| l == q.local_name())
                        })
                    })
                    .collect();
                for limit in [1, 7, 1000, 100_000] {
                    assert_eq!(
                        scanned(&*t, origin, kind, name, limit),
                        expected,
                        "{kind:?} {name:?} {limit}"
                    );
                }
            }
        }
        // Three of each, and the processing instructions with the
        // elements of their name where any kind is asked for.
        let count = |kind, name| scanned(&*t, origin, kind, name, 1000).len();
        assert_eq!(count(Some(NodeKind::Element), (Some("u"), Some("e79"))), 6);
        assert_eq!(count(Some(NodeKind::Element), (Some(""), Some("e0"))), 3);
        assert_eq!(count(None, (Some(""), Some("e0"))), 6);
        assert_eq!(count(None, (Some("v"), None)), 240);
        assert_eq!(count(None, (Some("u"), Some("a3"))), 0);
    }

    #[test]
    fn bindings_are_visited_as_they_are_listed() {
        // Declarations at every level: a prefix bound again nearer to
        // the node, the default namespace bound, undeclared and bound
        // again, more prefixes than are kept in place, and the `xml`
        // prefix declared as it may be.
        let mut many = String::new();
        for i in 0..12 {
            many.push_str(&format!(" xmlns:m{i}='u:m{i}'"));
        }
        let xml = format!(
            "<a xmlns='u:a' xmlns:p='u:p1' xmlns:q='u:q'{many}>\
               <b xmlns:p='u:p2' xmlns:xml='http://www.w3.org/XML/1998/namespace'>\
                 <c xmlns='' xmlns:m3='u:other' at='1'>text\
                   <d xmlns='u:d' xmlns:r='u:r'><e/></d>\
                 </c>\
               </b>\
               <f/>\
             </a>"
        );
        let tree = crate::parse_tree(xml.as_bytes(), crate::ParseOptions::default()).unwrap();
        let source: &Tree = &tree;
        let mut elements = 0;
        for key in (0..tree.len() as u64).map(NodeKey) {
            // What the list gives: every pair but one with an empty URI.
            let listed: Vec<(String, String)> = source
                .in_scope_namespaces(key)
                .iter()
                .filter(|(_, uri)| !uri.is_empty())
                .map(|(p, u)| (p.to_string(), u.to_string()))
                .collect();
            let mut visited = Vec::new();
            source.each_in_scope_namespace(key, &mut |p, u| {
                visited.push((p.to_owned(), u.to_owned()));
                true
            });
            assert_eq!(visited, listed, "node {}", key.0);
            if source.kind(key) == NodeKind::Element {
                elements += 1;
                assert_eq!(visited.first().map(|b| b.0.as_str()), Some("xml"));
            } else {
                assert!(visited.is_empty());
            }
            // The visit ends when the visitor says so.
            for stop in 1..=listed.len() {
                let mut seen = 0;
                source.each_in_scope_namespace(key, &mut |_, _| {
                    seen += 1;
                    seen < stop
                });
                assert_eq!(seen, stop);
            }
        }
        assert_eq!(elements, 6);
        // In `c` the default namespace is undeclared and `p` is the
        // nearer one; in `d` the default is bound again.
        let bindings = |local: &str| {
            let key = (0..tree.len() as u64)
                .map(NodeKey)
                .find(|k| source.name(*k).is_some_and(|n| n.local_name() == local))
                .unwrap();
            let mut found = Vec::new();
            source.each_in_scope_namespace(key, &mut |p, u| {
                found.push(format!("{p}={u}"));
                true
            });
            found
        };
        let c = bindings("c");
        assert!(c.contains(&"p=u:p2".to_owned()) && c.contains(&"m3=u:other".to_owned()));
        assert!(!c.iter().any(|b| b.starts_with('=')));
        assert_eq!(c.len(), 1 + 2 + 12);
        assert!(bindings("d").contains(&"=u:d".to_owned()));
        assert!(bindings("f").contains(&"=u:a".to_owned()));
    }

    #[test]
    fn a_built_tree_finds_its_names_again() {
        // A tree of few names keeps no table of them, and one of more
        // does; a name is found again either way, also after an element
        // was renamed, a root namespace node and a processing
        // instruction.
        for names in [1usize, 2, 3, 200] {
            let mut b = TreeBuilder::new();
            b.start_element(QName::local("was"), Vec::new()).unwrap();
            b.rename_open(QName::new(Some("u"), Some("p"), "n0"))
                .unwrap();
            // A name comes again as the name it was, as a constructor
            // gives it, or as an equal name made apart.
            let mut given: Vec<QName> = Vec::new();
            for round in 0..2 {
                for i in 0..names {
                    let name = match given.get(i) {
                        Some(name) if i % 2 == 0 => name.clone(),
                        _ => QName::new(Some("u"), Some("p"), &format!("n{i}")),
                    };
                    given.push(name.clone());
                    b.start_element(name, Vec::new()).unwrap();
                    b.attribute(QName::local(&format!("n{i}")), "v").unwrap();
                    b.processing_instruction(&format!("n{i}"), "d").unwrap();
                    b.text(&format!("{round}"));
                    b.end().unwrap();
                }
            }
            b.end().unwrap();
            let t = b.finish().unwrap();
            // `was`, and each name with the prefix and without.
            let held = t.names.first.iter().flatten().count() + t.names.more.len();
            assert_eq!(held, 1 + 2 * names, "{names} names");
            let root = t.root_handle().children().next().unwrap();
            assert_eq!(root.name().unwrap().to_string(), "p:n0");
            let mut at = 0;
            for e in root.children() {
                let i = at % names;
                at += 1;
                assert_eq!(e.name().unwrap().to_string(), format!("p:n{i}"));
                assert_eq!(e.name().unwrap().namespace(), Some("u"));
                let a = e.attributes().next().unwrap();
                assert_eq!(a.name().unwrap().to_string(), format!("n{i}"));
                assert_eq!(a.string_value(), "v");
                let kids: Vec<_> = e
                    .children()
                    .map(|n| (n.kind(), n.name().map(|q| q.to_string()), n.string_value()))
                    .collect();
                assert_eq!(
                    kids,
                    [
                        (
                            NodeKind::ProcessingInstruction,
                            Some(format!("n{i}")),
                            "d".to_owned()
                        ),
                        (NodeKind::Text, None, format!("{}", (at - 1) / names)),
                    ]
                );
            }
            assert_eq!(at, 2 * names);
        }
        let mut b = TreeBuilder::fragment();
        b.namespace("p", "urn:x").unwrap();
        let t = b.finish().unwrap();
        let ns = t.root_handle();
        assert_eq!(ns.kind(), NodeKind::Namespace);
        assert_eq!(ns.name().unwrap().to_string(), "p");
        assert_eq!(ns.string_value(), "urn:x");
    }

    #[test]
    fn a_node_says_its_links_or_its_value_and_not_both() {
        // The three numbers of an element are links and those of any
        // other node its value: neither is taken for the other.
        let t = tree("<a x='long enough'><b/>some text<!--c--><?p data?><c y='2'/></a>");
        for k in 0..t.len() as u64 {
            let k = NodeKey(k);
            let holds = matches!(t.kind(k), NodeKind::Document | NodeKind::Element);
            if !holds {
                assert_eq!(t.first_child(k), None, "{k:?}");
                assert_eq!(t.first_attribute(k), None, "{k:?}");
                assert!(!t.declares_namespaces(k), "{k:?}");
            }
        }
        let values: Vec<_> = (0..t.len() as u64)
            .map(|k| t.string_value(NodeKey(k)))
            .collect();
        assert_eq!(
            values,
            [
                "some text",
                "some text",
                "long enough",
                "",
                "some text",
                "c",
                "data",
                "",
                "2"
            ]
        );
        let a = t.root_handle().children().next().unwrap();
        assert_eq!(a.attributes().count(), 1);
        assert_eq!(a.children().count(), 5);
        let c = a.children().last().unwrap();
        assert_eq!(c.attributes().next().unwrap().string_value(), "2");
        assert_eq!(c.children().count(), 0);
    }

    #[test]
    fn foreign_keys_do_not_panic() {
        let t = tree("<a/>");
        let k = NodeKey(99);
        assert_eq!(t.parent(k), None);
        assert_eq!(t.string_value(k), "");
        assert!(t.in_scope_namespaces(k).is_empty());
    }
}
