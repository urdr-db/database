//! Nodes, abstracted over where they live.
//!
//! A [`NodeHandle`] pairs a shared [`TreeSource`] (a stored document, a
//! document parsed into memory, or a tree built by a constructor expression) with
//! a [`NodeKey`] that identifies one node inside that tree. Cloning a handle is a
//! reference-count increment, and handles from different sources can sit in the
//! same sequence.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use crate::annotation::TypeAnnotation;
use crate::atomic::{AtomicType, AtomicValue};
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
/// Tree identifiers give the stable, implementation-dependent order between
/// nodes of different trees that XDM requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TreeId(u64);

impl TreeId {
    /// Allocates a new identifier, greater than every identifier allocated before it.
    pub fn fresh() -> TreeId {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        TreeId(NEXT.fetch_add(1, AtomicOrdering::Relaxed))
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

/// A tree of nodes that XDM can navigate: the interface every node backend implements.
///
/// Methods take a [`NodeKey`] that the same source handed out; passing a key from
/// another source is a logic error and may return arbitrary nodes, but must not
/// panic. Navigation is cursor-style (first child, next sibling) so the trait stays
/// object-safe and allocation-free.
pub trait TreeSource: Send + Sync + fmt::Debug {
    /// The tree's unique identifier.
    fn tree_id(&self) -> TreeId;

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

    /// The first attribute of an element node.
    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey>;

    /// The next attribute of the same element.
    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey>;

    /// The in-scope namespace bindings of an element, as `(prefix, uri)` pairs;
    /// the default namespace has an empty prefix.
    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)>;

    /// The string value of a node, as defined by XDM `dm:string-value`.
    fn string_value(&self, node: NodeKey) -> String;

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

    /// The `is-idrefs` property. The default is `false`: only validation
    /// makes a node an IDREF.
    fn is_idrefs(&self, _node: NodeKey) -> bool {
        false
    }
}

/// The namespace URI bound to the `xml` prefix.
pub const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

/// A reference to one node: the tree it belongs to and its key in that tree.
///
/// Equality is node identity (XPath `is`), and [`Ord`] is document order. Nodes
/// of different trees are ordered by [`TreeId`], which is stable for the life of
/// the trees.
#[derive(Clone)]
pub struct NodeHandle {
    tree: Arc<dyn TreeSource>,
    key: NodeKey,
}

impl NodeHandle {
    /// Creates a handle for the node `key` of `tree`.
    pub fn new(tree: Arc<dyn TreeSource>, key: NodeKey) -> Self {
        Self { tree, key }
    }

    /// The tree the node belongs to.
    pub fn tree(&self) -> &Arc<dyn TreeSource> {
        &self.tree
    }

    /// The node's key within its tree.
    pub fn key(&self) -> NodeKey {
        self.key
    }

    fn sibling(&self, key: Option<NodeKey>) -> Option<NodeHandle> {
        key.map(|key| NodeHandle {
            tree: Arc::clone(&self.tree),
            key,
        })
    }

    /// The node kind.
    pub fn kind(&self) -> NodeKind {
        self.tree.kind(self.key)
    }

    /// The node name, if the node kind has one.
    pub fn name(&self) -> Option<QName> {
        self.tree.name(self.key)
    }

    /// The parent node.
    pub fn parent(&self) -> Option<NodeHandle> {
        self.sibling(self.tree.parent(self.key))
    }

    /// The root of the node's tree.
    pub fn root(&self) -> NodeHandle {
        NodeHandle {
            tree: Arc::clone(&self.tree),
            key: self.tree.root(),
        }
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
}

impl PartialEq for NodeHandle {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.tree.tree_id() == other.tree.tree_id()
    }
}

impl Eq for NodeHandle {}

impl Hash for NodeHandle {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tree.tree_id().hash(state);
        self.key.hash(state);
    }
}

impl Ord for NodeHandle {
    fn cmp(&self, other: &Self) -> Ordering {
        let (a, b) = (self.tree.tree_id(), other.tree.tree_id());
        if a != b {
            return a.cmp(&b);
        }
        self.tree.compare(self.key, other.key)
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
