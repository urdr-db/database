//! Nodes, abstracted over where they live.
//!
//! A [`NodeHandle`] pairs a shared [`TreeSource`] (a stored document, a
//! document parsed into memory, or a tree built by a constructor expression) with
//! a [`NodeKey`] that identifies one node inside that tree. Cloning a handle is a
//! reference-count increment, and handles from different sources can sit in the
//! same sequence.
//!
//! The count a handle writes is one of its own thread (decision
//! `values-per-thread`): each thread that works with a tree holds the
//! tree once, by the count that all threads share, and its handles count
//! that one hold. So threads that walk the same document do not write to
//! the same place for every node they take or let go.

use std::any::Any;
use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use crate::annotation::TypeAnnotation;
use crate::atomic::{AtomicType, AtomicValue};
use crate::place::Place;
use crate::qname::QName;

/// The seven XDM node kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// A document node.
    Document,
    /// An element node.
    Element,
    /// An attribute node.
    Attribute,
    /// A text node.
    Text,
    /// A namespace node.
    Namespace,
    /// A processing-instruction node.
    ProcessingInstruction,
    /// A comment node.
    Comment,
}

/// A process-wide unique identifier of one tree.
///
/// It tells a tree from every other. For trees made one after the other
/// it also gives the stable, implementation-dependent order between
/// nodes of different trees that XDM requires: a later tree has a
/// greater identifier. A tree made where a query's work is divided has a
/// [`Place`] for that instead, so trees are ordered with
/// [`crate::place::tree_order`], never by comparing identifiers, which
/// nothing but that function and tests does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TreeId(u64);

/// The next [`TreeId`] to allocate.
static NEXT_TREE: AtomicU64 = AtomicU64::new(1);

/// How many identifiers of trees with a place have been allocated. They
/// are counted apart, so that the trees a thread makes one after the
/// other get the same numbers whatever the threads beside it make.
static PLACED_TREES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// How many identifiers this thread has allocated, with what was
    /// allocated for it elsewhere ([`TreeId::made_for_here`]).
    static MADE_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The bit that marks the identifier of a tree with a place.
const PLACED: u64 = 1 << 63;

impl TreeId {
    /// Allocates a new identifier, greater than every identifier allocated before it.
    pub fn fresh() -> TreeId {
        MADE_HERE.set(MADE_HERE.get().wrapping_add(1));
        TreeId(NEXT_TREE.fetch_add(1, AtomicOrdering::Relaxed))
    }

    /// Allocates an identifier that no tree gets: the first number of
    /// the places under a divided piece of work
    /// ([`Place::for_division`]). It is not counted as a tree this
    /// thread made ([`TreeId::made_here`]).
    pub(crate) fn fresh_for_division() -> TreeId {
        TreeId(NEXT_TREE.fetch_add(1, AtomicOrdering::Relaxed))
    }

    /// Allocates the identifier of a tree with a place.
    pub(crate) fn fresh_placed() -> TreeId {
        MADE_HERE.set(MADE_HERE.get().wrapping_add(1));
        TreeId(PLACED | PLACED_TREES.fetch_add(1, AtomicOrdering::Relaxed))
    }

    /// Allocates the identifier of a tree that stands at a place given
    /// to it ([`crate::TreeMark::at`]). It is not counted as a tree this
    /// thread made ([`TreeId::made_here`]): such a tree is the same one
    /// whichever thread came to it first.
    pub(crate) fn fresh_at_a_place() -> TreeId {
        TreeId(PLACED | PLACED_TREES.fetch_add(1, AtomicOrdering::Relaxed))
    }

    /// Whether this is the identifier of a tree with a [`Place`].
    #[must_use]
    pub fn is_placed(self) -> bool {
        self.0 & PLACED != 0
    }

    /// How many identifiers have been allocated so far, on any thread,
    /// for trees with a place and without. When this is the same before
    /// and after a piece of work, that work made no new tree, so no node
    /// with a new identity.
    pub fn allocated() -> u64 {
        NEXT_TREE
            .load(AtomicOrdering::Relaxed)
            .wrapping_add(PLACED_TREES.load(AtomicOrdering::Relaxed))
    }

    /// How many identifiers this thread has allocated so far, for trees
    /// with a place and without, with those other threads allocated for
    /// it ([`TreeId::made_for_here`]). When this is the same before and
    /// after a piece of work of this thread, that work made no new tree,
    /// whatever other threads made meanwhile.
    #[must_use]
    pub fn made_here() -> u64 {
        MADE_HERE.get()
    }

    /// Counts for this thread `trees` identifiers that other threads
    /// allocated doing this thread's work, such as the turns of its loop.
    pub fn made_for_here(trees: u64) {
        MADE_HERE.set(MADE_HERE.get().wrapping_add(trees));
    }

    /// Puts this thread's count ([`TreeId::made_here`]) back to `count`,
    /// which it was earlier: for work whose trees were all dropped and
    /// which is to count as not done.
    pub fn made_here_back(count: u64) {
        MADE_HERE.set(count);
    }

    /// The raw identifier value.
    pub fn get(self) -> u64 {
        self.0
    }
}

/// Identifies one node within its tree. The meaning is private to the tree
/// source: a stored document may use a record locator for an ORDPATH identifier,
/// an in-memory tree an index into its node table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeKey(pub u64);

/// How [`TreeSource::next_below`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scan {
    /// The next node asked for.
    Found(NodeKey),
    /// The scan read as many nodes as it was allowed and none was asked
    /// for: it goes on when asked again from this key.
    Paused(NodeKey),
    /// Nothing more below the origin is asked for.
    End,
}

/// A tree of nodes that XDM can navigate: the interface every node backend implements.
///
/// Methods take a [`NodeKey`] that the same source handed out; passing a key from
/// another source is a logic error and may return arbitrary nodes, but must not
/// panic. Navigation is cursor-style (first child, next sibling) so the trait stays
/// object-safe and allocation-free.
pub trait TreeSource: Send + Sync + fmt::Debug {
    /// The tree's unique identifier.
    fn tree_id(&self) -> TreeId;

    /// Where in a query the tree was made, for a tree made where the
    /// query's work is divided ([`crate::place`]); `None` for every
    /// other tree. A tree that keeps a [`crate::TreeMark`] answers with
    /// the mark's place, and a tree that stands for another one with
    /// that one's.
    fn place(&self) -> Option<&Place> {
        None
    }

    /// The key of the tree's root node.
    fn root(&self) -> NodeKey;

    /// The kind of a node.
    fn kind(&self, node: NodeKey) -> NodeKind;

    /// The node name of elements, attributes, processing instructions (local
    /// name only) and namespace nodes (the prefix as local name, if any).
    fn name(&self, node: NodeKey) -> Option<QName>;

    /// The parent node, or `None` for the root and for parentless nodes.
    fn parent(&self, node: NodeKey) -> Option<NodeKey>;

    /// The first child of a document or element node, in document order.
    fn first_child(&self, node: NodeKey) -> Option<NodeKey>;

    /// The next sibling among the parent's children. Always `None` for
    /// attribute and namespace nodes.
    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey>;

    /// Whether [`previous_in_order`](Self::previous_in_order) answers
    /// without reading a parent's children from the first, so that the
    /// `preceding` and `preceding-sibling` axes can step backwards one
    /// node at a time instead of collecting what comes before the node.
    fn links_backward(&self) -> bool {
        false
    }

    /// The node just before `node` in document order, leaving out
    /// attribute and namespace nodes: the last descendant of its previous
    /// sibling, or else its parent. For an attribute or namespace node,
    /// its element. The default reads the parent's children from the
    /// first; trees that can do better say so with
    /// [`links_backward`](Self::links_backward).
    fn previous_in_order(&self, node: NodeKey) -> Option<NodeKey> {
        let parent = self.parent(node)?;
        if matches!(self.kind(node), NodeKind::Attribute | NodeKind::Namespace) {
            return Some(parent);
        }
        let mut before = None;
        let mut c = self.first_child(parent);
        while let Some(k) = c {
            if k == node {
                break;
            }
            before = Some(k);
            c = self.next_sibling(k);
        }
        let Some(mut last) = before else {
            return Some(parent);
        };
        while let Some(mut c) = self.first_child(last) {
            while let Some(n) = self.next_sibling(c) {
                c = n;
            }
            last = c;
        }
        Some(last)
    }

    /// Whether [`next_below`](Self::next_below) reads this tree's nodes
    /// in the order it keeps them, far faster than a step for each link,
    /// so that the `descendant` axes ask it for the next node instead of
    /// walking.
    fn scans(&self) -> bool {
        false
    }

    /// The next node after `after` in document order inside the subtree
    /// of `origin`, leaving out attribute and namespace nodes: with
    /// `kind`, the next of that kind; with `namespace` (`""` for none) or
    /// `local`, the next whose name has that part. `after` is `origin`,
    /// or a key this method gave for the same `origin`, so the
    /// descendants of a node are found by asking from the node itself
    /// and then from each answer. The origin itself is never an answer,
    /// and an attribute or a text node has nothing below it.
    ///
    /// No more than `limit` nodes are read (at least one): when none of
    /// them is an answer the scan stops with [`Scan::Paused`], so that
    /// the caller can see whether its query was cancelled before it asks
    /// again.
    ///
    /// The default goes from node to node through
    /// [`first_child`](Self::first_child),
    /// [`next_sibling`](Self::next_sibling) and
    /// [`parent`](Self::parent). A tree that keeps its nodes in document
    /// order reads through them instead and says so with
    /// [`scans`](Self::scans).
    fn next_below(
        &self,
        origin: NodeKey,
        after: NodeKey,
        kind: Option<NodeKind>,
        namespace: Option<&str>,
        local: Option<&str>,
        limit: usize,
    ) -> Scan {
        let mut current = after;
        for _ in 0..limit.max(1) {
            current = match self.first_child(current) {
                Some(child) => child,
                None => {
                    let mut n = current;
                    loop {
                        if n == origin {
                            return Scan::End;
                        }
                        if let Some(sibling) = self.next_sibling(n) {
                            break sibling;
                        }
                        let Some(parent) = self.parent(n) else {
                            return Scan::End;
                        };
                        n = parent;
                    }
                }
            };
            if kind.is_none_or(|k| self.kind(current) == k)
                && ((namespace.is_none() && local.is_none())
                    || self.name(current).is_some_and(|q| {
                        local.is_none_or(|l| l == q.local_name())
                            && namespace.is_none_or(|ns| q.in_namespace(ns))
                    }))
            {
                return Scan::Found(current);
            }
        }
        Scan::Paused(current)
    }

    /// The first attribute of an element node.
    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey>;

    /// The next attribute of the same element.
    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey>;

    /// The in-scope namespace bindings of an element, as `(prefix, uri)` pairs;
    /// the default namespace has an empty prefix.
    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)>;

    /// Gives `visit` the prefix and the URI of each in-scope namespace
    /// binding of an element until it answers `false`: the pairs of
    /// [`in_scope_namespaces`](Self::in_scope_namespaces) in their order,
    /// without those whose URI is empty (an undeclared default
    /// namespace is no binding) and each prefix once (where the list
    /// names a prefix again, the later URI stands at the earlier place).
    ///
    /// A reader that only looks at the bindings, such as a copy of the
    /// element, asks this way. A tree that can walk its bindings without
    /// building the list overrides it; what it visits must be what this
    /// default visits.
    fn each_in_scope_namespace(&self, node: NodeKey, visit: &mut dyn FnMut(&str, &str) -> bool) {
        let mut bindings: Vec<(Arc<str>, Arc<str>)> = Vec::new();
        for (prefix, uri) in self.in_scope_namespaces(node) {
            if uri.is_empty() {
                continue;
            }
            match bindings.iter_mut().find(|(p, _)| *p == prefix) {
                Some(b) => b.1 = uri,
                None => bindings.push((prefix, uri)),
            }
        }
        for (prefix, uri) in &bindings {
            if !visit(prefix, uri) {
                break;
            }
        }
    }

    /// Whether the in-scope namespaces of the element `node` may differ
    /// from those of its parent element. A tree that knows the element
    /// declares none of its own answers `false`, and a reader that has
    /// the parent's bindings need not ask for the element's
    /// ([`in_scope_namespaces`](Self::in_scope_namespaces) walks up the
    /// tree). The default, `true`, is always right.
    fn declares_namespaces(&self, _node: NodeKey) -> bool {
        true
    }

    /// The string value of a node, as defined by XDM `dm:string-value`.
    fn string_value(&self, node: NodeKey) -> String;

    /// The string value of `node`, lent: for a tree that keeps the value
    /// of a text, attribute, comment or processing-instruction node as
    /// one string, so that a reader need not own a copy of it. The
    /// default, `None`, sends the reader to
    /// [`string_value`](Self::string_value).
    fn string_value_ref(&self, _node: NodeKey) -> Option<&str> {
        None
    }

    /// The base URI of a node, if known.
    fn base_uri(&self, node: NodeKey) -> Option<Arc<str>>;

    /// The document URI of a document node, if any.
    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>>;

    /// Compares two nodes of this tree in document order.
    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering;

    /// The type annotation (`dm:type-name`): `None` for document, comment,
    /// processing-instruction and namespace nodes.
    ///
    /// The default is the answer for a tree that was not validated:
    /// `xs:untyped` for elements, `xs:untypedAtomic` for attributes and
    /// text. Trees built by schema validation override it.
    fn type_annotation(&self, node: NodeKey) -> Option<TypeAnnotation> {
        match self.kind(node) {
            NodeKind::Element => Some(TypeAnnotation::Untyped),
            NodeKind::Attribute | NodeKind::Text => {
                Some(TypeAnnotation::Atomic(AtomicType::UntypedAtomic))
            }
            _ => None,
        }
    }

    /// The typed value (`dm:typed-value`), or `None` when the node has
    /// none: a validated element whose type allows only child elements.
    /// Atomizing such an element is the error `FOTY0012`.
    ///
    /// The default is the answer for a tree that was not validated: the
    /// string value as `xs:string` for comments, processing instructions
    /// and namespace nodes, and as `xs:untypedAtomic` for every other node.
    fn typed_value(&self, node: NodeKey) -> Option<Vec<AtomicValue>> {
        let s = self.string_value(node);
        Some(match self.kind(node) {
            NodeKind::Comment | NodeKind::ProcessingInstruction | NodeKind::Namespace => {
                vec![AtomicValue::string(s)]
            }
            _ => vec![AtomicValue::untyped(s)],
        })
    }

    /// The `nilled` property: `Some` for elements, `None` for other nodes.
    /// The default is `Some(false)` for elements, as for a tree that was not
    /// validated.
    fn nilled(&self, node: NodeKey) -> Option<bool> {
        (self.kind(node) == NodeKind::Element).then_some(false)
    }

    /// The `is-id` property. The default is `true` only for `xml:id`
    /// attributes, which are IDs without validation.
    fn is_id(&self, node: NodeKey) -> bool {
        self.kind(node) == NodeKind::Attribute
            && self
                .name(node)
                .is_some_and(|n| n.namespace() == Some(XML_NAMESPACE) && n.local_name() == "id")
    }

    /// A table of the ID values below the tree's root, for `fn:id` and
    /// `fn:element-with-id`, or `None` for callers to walk the tree. A tree
    /// that never changes may build it once, with [`crate::IdIndex::build`]
    /// over itself, and keep it; it must give what that walk gives. The
    /// default is `None`.
    fn id_index(&self) -> Option<&crate::IdIndex> {
        None
    }

    /// The `is-idrefs` property. The default is `false`: only validation
    /// makes a node an IDREF.
    fn is_idrefs(&self, _node: NodeKey) -> bool {
        false
    }

    /// Whether a text node is marked to be serialized without escaping
    /// (XSLT's `disable-output-escaping`, an extension of the data model
    /// that only the serializer reads). The default is `false`.
    fn escaping_disabled(&self, _node: NodeKey) -> bool {
        false
    }

    /// The unparsed entity `name` of a document node (the
    /// `unparsed-entities` property, XDM 3.1, section 6.1.2), as its
    /// absolute system identifier and its public identifier. `None` when
    /// the document declares no such entity, for other nodes, and by
    /// default, for trees that keep no DTD.
    fn unparsed_entity(&self, _node: NodeKey, _name: &str) -> Option<UnparsedEntity> {
        None
    }

    /// The bytes the tree holds on the heap, for a tree that knows: a
    /// query counts a tree it parses at this size against its memory
    /// limit. 0 by default, for trees that are counted otherwise or not
    /// at all.
    fn heap_bytes(&self) -> usize {
        0
    }

    /// Keeps `held` until the tree is dropped, for a tree that can, and
    /// gives it back otherwise (by default). A query keeps here what it
    /// counted for the tree ([`TreeSource::heap_bytes`]), so the count
    /// lasts exactly as long as the tree. A tree keeps one such value;
    /// a second is given back.
    ///
    /// # Errors
    /// `held` itself, when the tree does not keep it.
    fn keep_until_dropped(
        &self,
        held: Box<dyn Any + Send + Sync>,
    ) -> Result<(), Box<dyn Any + Send + Sync>> {
        Err(held)
    }

    /// Every unparsed entity of a document node, by name, as
    /// [`TreeSource::unparsed_entity`] gives each; empty for other nodes
    /// and by default.
    fn unparsed_entities(&self, _node: NodeKey) -> Vec<(Arc<str>, UnparsedEntity)> {
        Vec::new()
    }

    /// For a namespace node that [`NodeHandle::namespace_nodes`] made, its
    /// element and its prefix. `None` for every node of an ordinary tree,
    /// which is the default. The element is in the form that crosses
    /// threads, because a tree may be read by several.
    fn namespace_owner(&self, _node: NodeKey) -> Option<(&crate::SentNode, &str)> {
        None
    }
}

/// An unparsed entity of a document: `(system identifier, public
/// identifier)`, the system identifier an absolute URI.
pub type UnparsedEntity = (Arc<str>, Option<Arc<str>>);

/// The namespace nodes of one element, made on demand for the namespace
/// axis. Trees do not store namespace nodes; an element's in-scope
/// namespaces are a property of the element. Two namespace nodes made at
/// different times for the same element and prefix are the same node
/// (see [`NodeHandle`]'s equality), so the namespace axis gives the same
/// nodes each time it is used.
#[derive(Debug)]
struct NamespaceNodes {
    id: TreeId,
    element: crate::SentNode,
    /// `(prefix, uri)`, in the order of the nodes: sorted by prefix for
    /// the namespace axis.
    bindings: Vec<(Arc<str>, Arc<str>)>,
}

impl NamespaceNodes {
    fn binding(&self, node: NodeKey) -> Option<&(Arc<str>, Arc<str>)> {
        usize::try_from(node.0)
            .ok()
            .and_then(|i| self.bindings.get(i))
    }
}

impl TreeSource for NamespaceNodes {
    fn tree_id(&self) -> TreeId {
        self.id
    }

    fn root(&self) -> NodeKey {
        NodeKey(0)
    }

    fn kind(&self, _node: NodeKey) -> NodeKind {
        NodeKind::Namespace
    }

    /// The prefix as local name; the default namespace has no name.
    fn name(&self, node: NodeKey) -> Option<QName> {
        self.binding(node)
            .filter(|(prefix, _)| !prefix.is_empty())
            .map(|(prefix, _)| QName::new(None, None, prefix))
    }

    /// The element is the parent: see [`NodeHandle::parent`].
    fn parent(&self, _node: NodeKey) -> Option<NodeKey> {
        None
    }

    fn first_child(&self, _node: NodeKey) -> Option<NodeKey> {
        None
    }

    fn next_sibling(&self, _node: NodeKey) -> Option<NodeKey> {
        None
    }

    fn first_attribute(&self, _node: NodeKey) -> Option<NodeKey> {
        None
    }

    fn next_attribute(&self, _node: NodeKey) -> Option<NodeKey> {
        None
    }

    fn in_scope_namespaces(&self, _node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        Vec::new()
    }

    fn string_value(&self, node: NodeKey) -> String {
        self.binding(node)
            .map(|(_, uri)| uri.to_string())
            .unwrap_or_default()
    }

    fn base_uri(&self, _node: NodeKey) -> Option<Arc<str>> {
        None
    }

    fn document_uri(&self, _node: NodeKey) -> Option<Arc<str>> {
        None
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        a.cmp(&b)
    }

    fn namespace_owner(&self, node: NodeKey) -> Option<(&crate::SentNode, &str)> {
        self.binding(node)
            .map(|(prefix, _)| (&self.element, &**prefix))
    }
}

/// The namespace URI bound to the `xml` prefix.
pub const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

/// A reference to one node: the tree it belongs to and its key in that tree.
///
/// Equality is node identity (XPath `is`), and [`Ord`] is document order. Nodes
/// of different trees are ordered by [`TreeId`], which is stable for the life of
/// the trees.
///
/// A handle belongs to the thread that works with it: it cannot be sent
/// to another thread or shared with one. To another thread a node goes
/// as a [`crate::SentNode`] ([`NodeHandle::to_sent`]): decision
/// `values-per-thread`.
///
/// ```compile_fail
/// fn crosses<T: Send>() {}
/// crosses::<urdr_xdm::NodeHandle>();
/// ```
///
/// ```compile_fail
/// fn shared<T: Sync>() {}
/// shared::<urdr_xdm::Sequence>();
/// ```
#[derive(Clone)]
pub struct NodeHandle {
    tree: LocalTree,
    key: NodeKey,
}

/// A thread's hold on a tree: the tree, held once by the count that all
/// threads share, and counted from there by this thread alone.
///
/// The handles of a tree's nodes ([`NodeHandle`]) each have a clone of
/// the hold of their thread, so taking a node and letting it go write
/// memory only this thread writes. Whatever makes many handles of one
/// tree keeps a hold and makes them from it ([`LocalTree::node`]).
#[derive(Clone)]
pub struct LocalTree(Rc<Arc<dyn TreeSource>>);

impl LocalTree {
    /// A hold on `tree` for the thread that calls this: an allocation.
    pub fn new(tree: Arc<dyn TreeSource>) -> Self {
        LocalTree(Rc::new(tree))
    }

    /// The node `key` of the tree.
    #[must_use]
    pub fn node(&self, key: NodeKey) -> NodeHandle {
        NodeHandle {
            tree: self.clone(),
            key,
        }
    }

    /// The tree as every thread may hold it.
    pub fn shared(&self) -> &Arc<dyn TreeSource> {
        &self.0
    }
}

impl std::ops::Deref for LocalTree {
    type Target = dyn TreeSource;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref().as_ref()
    }
}

impl fmt::Debug for LocalTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LocalTree({})", self.tree_id().0)
    }
}

/// How many trees a thread remembers its hold on
/// ([`NodeHandle::of`]).
const HOLDS: usize = 4;

/// The holds a thread last took by [`NodeHandle::of`]. A hold is
/// remembered weakly: it ends with the last handle that counts on it.
struct Held {
    trees: [Option<Weak<Arc<dyn TreeSource>>>; HOLDS],
    next: usize,
}

thread_local! {
    static HELD: RefCell<Held> = const {
        RefCell::new(Held {
            trees: [None, None, None, None],
            next: 0,
        })
    };
}

impl NodeHandle {
    /// Creates a handle for the node `key` of `tree`.
    ///
    /// This takes a hold on the tree for the handle ([`LocalTree`]): an
    /// allocation. For another node of a tree that a handle is at hand
    /// for, use [`NodeHandle::other`], which is a count.
    pub fn new(tree: Arc<dyn TreeSource>, key: NodeKey) -> Self {
        LocalTree::new(tree).node(key)
    }

    /// The node `key` of the tree this node is in.
    #[must_use]
    pub fn other(&self, key: NodeKey) -> NodeHandle {
        self.tree.node(key)
    }

    /// The hold this thread has on the node's tree.
    pub fn local_tree(&self) -> &LocalTree {
        &self.tree
    }

    /// The node `key` of `tree`, by a hold this thread already has on
    /// the tree if `tree` is one of the last few it asked this for: then
    /// neither an allocation nor a write to the count the threads share.
    /// For nodes that arrive one at a time from outside the thread (a
    /// sent node, a table of trees); whatever makes many nodes of one
    /// tree at once keeps a [`LocalTree`].
    pub fn of(tree: &Arc<dyn TreeSource>, key: NodeKey) -> Self {
        HELD.with(|held| {
            let mut held = held.borrow_mut();
            for hold in held.trees.iter().flatten() {
                if let Some(mine) = hold.upgrade()
                    && Arc::ptr_eq(&mine, tree)
                {
                    return LocalTree(mine).node(key);
                }
            }
            let mine = LocalTree::new(Arc::clone(tree));
            let at = held.next;
            held.trees[at] = Some(Rc::downgrade(&mine.0));
            held.next = (at + 1) % HOLDS;
            mine.node(key)
        })
    }

    /// The tree the node belongs to.
    pub fn tree(&self) -> &Arc<dyn TreeSource> {
        self.tree.shared()
    }

    /// The node's key within its tree.
    pub fn key(&self) -> NodeKey {
        self.key
    }

    fn sibling(&self, key: Option<NodeKey>) -> Option<NodeHandle> {
        key.map(|key| self.other(key))
    }

    /// The node kind.
    pub fn kind(&self) -> NodeKind {
        self.tree.kind(self.key)
    }

    /// The node name, if the node kind has one.
    pub fn name(&self) -> Option<QName> {
        self.tree.name(self.key)
    }

    /// The parent node. The parent of a namespace node is its element.
    pub fn parent(&self) -> Option<NodeHandle> {
        if let Some((element, _)) = self.namespace_owner() {
            return Some(element);
        }
        self.sibling(self.tree.parent(self.key))
    }

    /// The root of the node's tree.
    pub fn root(&self) -> NodeHandle {
        if let Some((element, _)) = self.namespace_owner() {
            return element.root();
        }
        self.other(self.tree.root())
    }

    /// For a namespace node of an element (made by
    /// [`namespace_nodes`](Self::namespace_nodes)), the element and the
    /// namespace prefix.
    pub fn namespace_owner(&self) -> Option<(NodeHandle, &str)> {
        self.tree
            .namespace_owner(self.key)
            .map(|(element, prefix)| (element.to_local(), prefix))
    }

    /// The namespace nodes of an element, in a stable order: one for each
    /// in-scope namespace, and one for the `xml` prefix, which is always in
    /// scope. Empty for other nodes.
    pub fn namespace_nodes(&self) -> Vec<NodeHandle> {
        self.namespace_nodes_in(true)
    }

    /// The namespace nodes of an element for its in-scope namespaces other
    /// than `xml`, in the order the tree lists them (for a parsed tree, the
    /// element's own declarations first, as written, then its ancestors').
    /// A copy of the element declares its namespaces in this order. Empty
    /// for other nodes.
    pub fn declared_namespace_nodes(&self) -> Vec<NodeHandle> {
        self.namespace_nodes_in(false)
    }

    /// The prefix and namespace URI of each of
    /// [`declared_namespace_nodes`](Self::declared_namespace_nodes), in
    /// their order, without making the nodes: what a copy of the element
    /// declares. Empty for other nodes.
    pub fn declared_namespaces(&self) -> Vec<(Arc<str>, Arc<str>)> {
        self.bindings(false)
    }

    /// Gives `visit` each prefix and namespace URI of
    /// [`declared_namespaces`](Self::declared_namespaces), in their
    /// order, until it answers `false`, without building the list where
    /// the tree can walk its bindings
    /// ([`TreeSource::each_in_scope_namespace`]). Nothing for other
    /// nodes.
    pub fn each_declared_namespace(&self, visit: &mut dyn FnMut(&str, &str) -> bool) {
        if self.kind() != NodeKind::Element {
            return;
        }
        self.tree
            .each_in_scope_namespace(self.key, &mut |prefix, uri| {
                prefix == "xml" || visit(prefix, uri)
            });
    }

    /// The in-scope namespaces of an element as the tree lists them, each
    /// prefix once: without `xml` unless `axis`, and without an undeclared
    /// default namespace. Empty for other nodes.
    fn bindings(&self, axis: bool) -> Vec<(Arc<str>, Arc<str>)> {
        if self.kind() != NodeKind::Element {
            return Vec::new();
        }
        let mut bindings: Vec<(Arc<str>, Arc<str>)> = Vec::new();
        for (prefix, uri) in self.tree.in_scope_namespaces(self.key) {
            // An undeclared default namespace is no binding.
            if uri.is_empty() || (!axis && &*prefix == "xml") {
                continue;
            }
            match bindings.iter_mut().find(|(p, _)| *p == prefix) {
                Some(b) => b.1 = uri,
                None => bindings.push((prefix, uri)),
            }
        }
        bindings
    }

    /// The namespace nodes of an element: sorted by prefix with `xml`
    /// among them (`axis`), or as the tree lists them without `xml`.
    fn namespace_nodes_in(&self, axis: bool) -> Vec<NodeHandle> {
        if self.kind() != NodeKind::Element {
            return Vec::new();
        }
        let mut bindings = self.bindings(axis);
        if axis {
            if !bindings.iter().any(|(p, _)| &**p == "xml") {
                bindings.push((Arc::from("xml"), Arc::from(XML_NAMESPACE)));
            }
            bindings.sort_by(|a, b| a.0.cmp(&b.0));
        }
        let count = bindings.len() as u64;
        let tree: Arc<dyn TreeSource> = Arc::new(NamespaceNodes {
            id: TreeId::fresh(),
            element: self.to_sent(),
            bindings,
        });
        (0..count)
            .map(|i| NodeHandle::new(Arc::clone(&tree), NodeKey(i)))
            .collect()
    }

    /// The node's children in document order.
    pub fn children(&self) -> impl Iterator<Item = NodeHandle> + '_ {
        let mut next = self.tree.first_child(self.key);
        std::iter::from_fn(move || {
            let current = next?;
            next = self.tree.next_sibling(current);
            self.sibling(Some(current))
        })
    }

    /// The node's attributes.
    pub fn attributes(&self) -> impl Iterator<Item = NodeHandle> + '_ {
        let mut next = self.tree.first_attribute(self.key);
        std::iter::from_fn(move || {
            let current = next?;
            next = self.tree.next_attribute(current);
            self.sibling(Some(current))
        })
    }

    /// The string value.
    pub fn string_value(&self) -> String {
        self.tree.string_value(self.key)
    }

    /// The string value, lent by the tree where it keeps the value as
    /// one string ([`TreeSource::string_value_ref`]) and owned otherwise.
    /// For a reader that only looks at the value.
    pub fn string_value_cow(&self) -> Cow<'_, str> {
        match self.tree.string_value_ref(self.key) {
            Some(s) => Cow::Borrowed(s),
            None => Cow::Owned(self.tree.string_value(self.key)),
        }
    }

    /// Whether the element's in-scope namespaces may differ from its
    /// parent element's ([`TreeSource::declares_namespaces`]).
    pub fn declares_namespaces(&self) -> bool {
        self.tree.declares_namespaces(self.key)
    }

    /// The type annotation, if the node kind has one.
    pub fn type_annotation(&self) -> Option<TypeAnnotation> {
        self.tree.type_annotation(self.key)
    }

    /// The typed value; `None` when the node has none (see
    /// [`TreeSource::typed_value`]).
    pub fn typed_value(&self) -> Option<Vec<AtomicValue>> {
        self.tree.typed_value(self.key)
    }

    /// The `nilled` property of an element.
    pub fn nilled(&self) -> Option<bool> {
        self.tree.nilled(self.key)
    }

    /// Whether the node is an ID.
    pub fn is_id(&self) -> bool {
        self.tree.is_id(self.key)
    }

    /// Whether the node is an IDREF or IDREFS.
    pub fn is_idrefs(&self) -> bool {
        self.tree.is_idrefs(self.key)
    }

    /// Whether this text node is to be serialized without escaping; see
    /// [`TreeSource::escaping_disabled`].
    pub fn escaping_disabled(&self) -> bool {
        self.tree.escaping_disabled(self.key)
    }

    /// The unparsed entity `name` of this document node; see
    /// [`TreeSource::unparsed_entity`].
    pub fn unparsed_entity(&self, name: &str) -> Option<UnparsedEntity> {
        self.tree.unparsed_entity(self.key, name)
    }

    /// [`TreeSource::unparsed_entities`].
    #[must_use]
    pub fn unparsed_entities(&self) -> Vec<(Arc<str>, UnparsedEntity)> {
        self.tree.unparsed_entities(self.key)
    }
}

// A namespace node of an element is identified by its element and prefix,
// not by the tree that [`NodeHandle::namespace_nodes`] made for it.

/// A node as its tree and its key in it: what a handle and its sent form
/// ([`crate::SentNode`]) both are, for the identity and the order they
/// share.
#[derive(Clone, Copy)]
pub(crate) struct At<'a>(pub(crate) &'a dyn TreeSource, pub(crate) NodeKey);

impl<'a> At<'a> {
    /// For a namespace node, its element and its prefix.
    fn owner(self) -> Option<(At<'a>, &'a str)> {
        let (element, prefix) = self.0.namespace_owner(self.1)?;
        Some((At(element.tree().as_ref(), element.key()), prefix))
    }

    /// Node identity (XPath `is`).
    pub(crate) fn is(self, other: At<'_>) -> bool {
        match (self.owner(), other.owner()) {
            (None, None) => self.1 == other.1 && self.0.tree_id() == other.0.tree_id(),
            (Some((a, p)), Some((b, q))) => p == q && a.is(b),
            _ => false,
        }
    }

    /// Hashes what [`At::is`] compares.
    pub(crate) fn hash<H: Hasher>(self, state: &mut H) {
        match self.owner() {
            Some((element, prefix)) => {
                element.hash(state);
                prefix.hash(state);
            }
            None => {
                self.0.tree_id().hash(state);
                self.1.hash(state);
            }
        }
    }

    /// Document order. An element's namespace nodes come right after the
    /// element, ordered by prefix, and before its attributes and children.
    pub(crate) fn order(self, other: At<'_>) -> Ordering {
        match (self.owner(), other.owner()) {
            (None, None) => {}
            (Some((e1, p1)), Some((e2, p2))) => {
                return e1.order(e2).then_with(|| p1.cmp(p2));
            }
            (Some((element, _)), None) => return element.before_its_namespaces(other),
            (None, Some((element, _))) => return element.before_its_namespaces(self).reverse(),
        }
        if self.0.tree_id() != other.0.tree_id() {
            return crate::place::tree_order(self.0, other.0);
        }
        self.0.compare(self.1, other.1)
    }

    /// The order of a namespace node of this element relative to `other`,
    /// which is not a namespace node: after the element, before
    /// everything that follows the element.
    fn before_its_namespaces(self, other: At<'_>) -> Ordering {
        if self.is(other) {
            Ordering::Greater
        } else {
            self.order(other)
        }
    }
}

impl NodeHandle {
    pub(crate) fn at(&self) -> At<'_> {
        At(&*self.tree, self.key)
    }
}

impl PartialEq for NodeHandle {
    fn eq(&self, other: &Self) -> bool {
        self.at().is(other.at())
    }
}

impl Eq for NodeHandle {}

impl Hash for NodeHandle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.at().hash(state);
    }
}

impl Ord for NodeHandle {
    /// Document order. An element's namespace nodes come right after the
    /// element, ordered by prefix, and before its attributes and children.
    fn cmp(&self, other: &Self) -> Ordering {
        self.at().order(other.at())
    }
}

impl PartialOrd for NodeHandle {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Debug for NodeHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Node({:?} {:?} in tree {})",
            self.kind(),
            self.key.0,
            self.tree.tree_id().0
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tree of one document node and `n` elements below it.
    #[derive(Debug)]
    struct Flat(TreeId, u64);

    impl TreeSource for Flat {
        fn tree_id(&self) -> TreeId {
            self.0
        }
        fn root(&self) -> NodeKey {
            NodeKey(0)
        }
        fn kind(&self, node: NodeKey) -> NodeKind {
            if node.0 == 0 {
                NodeKind::Document
            } else {
                NodeKind::Element
            }
        }
        fn name(&self, node: NodeKey) -> Option<QName> {
            (node.0 != 0).then(|| QName::local("e"))
        }
        fn parent(&self, node: NodeKey) -> Option<NodeKey> {
            (node.0 != 0).then_some(NodeKey(0))
        }
        fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
            (node.0 == 0 && self.1 > 0).then_some(NodeKey(1))
        }
        fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
            (node.0 != 0 && node.0 < self.1).then_some(NodeKey(node.0 + 1))
        }
        fn first_attribute(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        fn next_attribute(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        /// The first element lists more than its bindings: `xml`, a
        /// default namespace that a later pair undeclares in vain (an
        /// empty URI is no binding), and a prefix twice.
        fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
            if node.0 != 1 {
                return Vec::new();
            }
            [
                ("xml", "http://www.w3.org/XML/1998/namespace"),
                ("", "urn:default"),
                ("p", "urn:one"),
                ("", ""),
                ("q", "urn:q"),
                ("p", "urn:two"),
            ]
            .into_iter()
            .map(|(prefix, uri)| (Arc::from(prefix), Arc::from(uri)))
            .collect()
        }
        fn string_value(&self, _: NodeKey) -> String {
            String::new()
        }
        fn base_uri(&self, _: NodeKey) -> Option<Arc<str>> {
            None
        }
        fn document_uri(&self, _: NodeKey) -> Option<Arc<str>> {
            None
        }
        fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
            a.0.cmp(&b.0)
        }
    }

    fn flat(n: u64) -> Arc<dyn TreeSource> {
        Arc::new(Flat(TreeId::fresh(), n))
    }

    /// The bindings a copy of an element declares are visited as they
    /// are listed: the same pairs in the same order, for a tree that
    /// names a prefix twice and lists an undeclared default namespace
    /// too, and no further than the visitor asks.
    #[test]
    fn declared_namespaces_are_visited_as_they_are_listed() {
        let tree = flat(3);
        let visited = |node: &NodeHandle, most: usize| {
            let mut seen: Vec<(String, String)> = Vec::new();
            node.each_declared_namespace(&mut |prefix, uri| {
                seen.push((prefix.to_owned(), uri.to_owned()));
                seen.len() < most
            });
            seen
        };
        let listed = |node: &NodeHandle| -> Vec<(String, String)> {
            node.declared_namespaces()
                .iter()
                .map(|(prefix, uri)| (prefix.to_string(), uri.to_string()))
                .collect()
        };
        let element = NodeHandle::of(&tree, NodeKey(1));
        let all = visited(&element, usize::MAX);
        let pair = |prefix: &str, uri: &str| (prefix.to_owned(), uri.to_owned());
        assert_eq!(
            all,
            [
                pair("", "urn:default"),
                pair("p", "urn:two"),
                pair("q", "urn:q")
            ]
        );
        assert_eq!(all, listed(&element));
        assert_eq!(visited(&element, 2), all[..2]);
        assert_eq!(visited(&element, 1), all[..1]);
        // An element without bindings, and a node that is no element.
        for key in [0, 2] {
            let node = NodeHandle::of(&tree, NodeKey(key));
            assert!(visited(&node, usize::MAX).is_empty());
            assert!(listed(&node).is_empty());
        }
        // The tree's own visit keeps `xml`, which the axis has.
        let mut prefixes = Vec::new();
        tree.each_in_scope_namespace(NodeKey(1), &mut |prefix, _| {
            prefixes.push(prefix.to_owned());
            true
        });
        assert_eq!(prefixes, ["xml", "", "p", "q"]);
    }

    /// However many nodes of a tree a thread takes, it holds the tree
    /// once by the count the threads share, and lets it go with its last
    /// node.
    #[test]
    fn a_thread_holds_a_tree_once_for_all_its_nodes() {
        let tree = flat(50);
        assert_eq!(Arc::strong_count(&tree), 1);
        let root = NodeHandle::new(Arc::clone(&tree), NodeKey(0));
        assert_eq!(Arc::strong_count(&tree), 2);
        let children: Vec<NodeHandle> = root.children().collect();
        assert_eq!(children.len(), 50);
        let more: Vec<NodeHandle> = children
            .iter()
            .flat_map(|c| [c.clone(), c.root(), c.other(NodeKey(7))])
            .chain(children.iter().filter_map(NodeHandle::parent))
            .collect();
        assert_eq!(more.len(), 200);
        assert_eq!(Arc::strong_count(&tree), 2);
        assert!(more.iter().all(|n| Arc::ptr_eq(n.tree(), &tree)));
        assert_eq!(root.local_tree().node(NodeKey(3)), children[2]);
        drop((root, children));
        assert_eq!(Arc::strong_count(&tree), 2);
        drop(more);
        assert_eq!(Arc::strong_count(&tree), 1);
    }

    /// The nodes a thread reads of one tree, one at a time, count on one
    /// hold; the hold ends with the last of them, and a later node takes
    /// a new one.
    #[test]
    fn nodes_read_one_at_a_time_share_the_threads_hold() {
        let tree = flat(9);
        let sent: Vec<crate::SentNode> = (0..=9)
            .map(|k| crate::SentNode::new(Arc::clone(&tree), NodeKey(k)))
            .collect();
        let held = Arc::strong_count(&tree);
        let read: Vec<NodeHandle> = sent.iter().map(crate::SentNode::to_local).collect();
        assert_eq!(Arc::strong_count(&tree), held + 1);
        assert_eq!(read[4], NodeHandle::of(&tree, NodeKey(4)));
        assert_eq!(Arc::strong_count(&tree), held + 1);
        // More trees than a thread remembers: each is still held once
        // while it is the one being read, and the nodes are the same.
        let others: Vec<Arc<dyn TreeSource>> = (0..2 * HOLDS).map(|_| flat(1)).collect();
        let mixed: Vec<NodeHandle> = others
            .iter()
            .flat_map(|t| [NodeHandle::of(t, NodeKey(0)), NodeHandle::of(t, NodeKey(1))])
            .collect();
        assert!(others.iter().all(|t| Arc::strong_count(t) == 2));
        assert!(
            mixed
                .chunks(2)
                .zip(&others)
                .all(|(pair, t)| pair[1].parent().as_ref() == Some(&pair[0])
                    && Arc::ptr_eq(pair[0].tree(), t))
        );
        // The first tree is no longer remembered, and is found again.
        assert_eq!(NodeHandle::of(&tree, NodeKey(2)), read[2]);
        drop((read, mixed));
        assert_eq!(Arc::strong_count(&tree), held);
        assert!(others.iter().all(|t| Arc::strong_count(t) == 1));
        let again = NodeHandle::of(&tree, NodeKey(1));
        assert_eq!(Arc::strong_count(&tree), held + 1);
        assert_eq!(again.kind(), NodeKind::Element);
    }

    /// Each thread has its own hold: what one thread counts, another
    /// does not write.
    #[test]
    fn each_thread_has_its_own_hold() {
        let tree = flat(3);
        let here = NodeHandle::of(&tree, NodeKey(1));
        let sent = here.to_sent();
        let there = std::thread::spawn(move || {
            let node = sent.to_local();
            let many: Vec<NodeHandle> = (0..100).map(|_| node.clone()).collect();
            (Arc::strong_count(node.tree()), many.len(), node.to_sent())
        })
        .join();
        let Ok((held, many, back)) = there else {
            panic!("the other thread reads the node");
        };
        // The test's tree, this thread's hold, the sent node and the
        // other thread's hold.
        assert_eq!((held, many), (4, 100));
        assert_eq!(back.to_local(), here);
        drop(back);
        assert_eq!(Arc::strong_count(&tree), 2);
    }
}
