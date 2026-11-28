//! The types an updated tree keeps (`upd:removeType`).
//!
//! [`crate::apply`] builds the next version of a tree as a new, untyped
//! [`Tree`]. When the old tree was validated, or the updates insert typed
//! copies, the nodes the updates leave alone keep what validation found
//! about them; the nodes whose type the updates remove, and their
//! ancestors, become `xs:anyType` elements and `xs:untypedAtomic`
//! attributes (XQUF 3.0, section 3.2.4). [`TypedTree`] is the new tree
//! with those properties.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{
    AtomicType, AtomicValue, NodeKey, NodeKind, QName, TreeId, TreeSource, TypeAnnotation,
    UnparsedEntity,
};
use urdr_xml_parse::Tree;

/// What validation found about a node, as a copy keeps it.
#[derive(Debug, Clone)]
pub(crate) struct Kept {
    annotation: Option<TypeAnnotation>,
    /// The typed value, or `None` for the inner tree's.
    typed: Option<Option<Vec<AtomicValue>>>,
    nilled: Option<bool>,
    is_id: bool,
    is_idrefs: bool,
}

impl Kept {
    /// The properties of `node`, or `None` when they are those of a node
    /// that was not validated, so the copy needs no record.
    pub(crate) fn of(tree: &dyn TreeSource, node: NodeKey) -> Option<Kept> {
        let kind = tree.kind(node);
        let annotation = tree.type_annotation(node);
        let untyped = match kind {
            NodeKind::Element => matches!(annotation, Some(TypeAnnotation::Untyped)),
            NodeKind::Attribute => matches!(
                annotation,
                Some(TypeAnnotation::Atomic(AtomicType::UntypedAtomic))
            ),
            _ => return None,
        };
        let nilled = tree.nilled(node);
        let is_idrefs = tree.is_idrefs(node);
        if untyped && nilled != Some(true) && !is_idrefs {
            return None;
        }
        Some(Kept {
            annotation,
            typed: Some(tree.typed_value(node)),
            nilled,
            is_id: tree.is_id(node),
            is_idrefs,
        })
    }

    /// An element whose type the updates removed: `xs:anyType`, unless it
    /// was `xs:untyped`, and not nilled or an ID.
    pub(crate) fn removed(tree: &dyn TreeSource, node: NodeKey) -> Option<Kept> {
        if tree.kind(node) != NodeKind::Element
            || matches!(tree.type_annotation(node), Some(TypeAnnotation::Untyped))
        {
            return None;
        }
        Some(Kept {
            annotation: Some(TypeAnnotation::AnyType),
            // `xs:anyType` content: the string value, untyped.
            typed: None,
            nilled: Some(false),
            is_id: false,
            is_idrefs: false,
        })
    }
}

/// An updated tree with the types its nodes keep; everything else is the
/// inner tree's.
#[derive(Debug)]
pub(crate) struct TypedTree {
    pub(crate) inner: Arc<Tree>,
    pub(crate) kept: HashMap<NodeKey, Kept>,
}

impl TreeSource for TypedTree {
    fn tree_id(&self) -> TreeId {
        self.inner.tree_id()
    }

    fn place(&self) -> Option<&urdr_xdm::Place> {
        self.inner.place()
    }

    fn root(&self) -> NodeKey {
        self.inner.root()
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        self.inner.kind(node)
    }

    fn name(&self, node: NodeKey) -> Option<QName> {
        self.inner.name(node)
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.parent(node)
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.first_child(node)
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.next_sibling(node)
    }

    fn links_backward(&self) -> bool {
        self.inner.links_backward()
    }

    fn previous_in_order(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.previous_in_order(node)
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.first_attribute(node)
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.next_attribute(node)
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        self.inner.in_scope_namespaces(node)
    }

    fn each_in_scope_namespace(&self, node: NodeKey, visit: &mut dyn FnMut(&str, &str) -> bool) {
        self.inner.each_in_scope_namespace(node, visit);
    }

    fn string_value(&self, node: NodeKey) -> String {
        self.inner.string_value(node)
    }

    fn base_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.inner.base_uri(node)
    }

    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.inner.document_uri(node)
    }

    fn unparsed_entity(&self, node: NodeKey, name: &str) -> Option<UnparsedEntity> {
        self.inner.unparsed_entity(node, name)
    }

    fn unparsed_entities(&self, node: NodeKey) -> Vec<(Arc<str>, UnparsedEntity)> {
        self.inner.unparsed_entities(node)
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        self.inner.compare(a, b)
    }

    fn escaping_disabled(&self, node: NodeKey) -> bool {
        self.inner.escaping_disabled(node)
    }

    fn type_annotation(&self, node: NodeKey) -> Option<TypeAnnotation> {
        match self.kept.get(&node) {
            Some(k) => k.annotation.clone(),
            None => self.inner.type_annotation(node),
        }
    }

    fn typed_value(&self, node: NodeKey) -> Option<Vec<AtomicValue>> {
        match self.kept.get(&node) {
            Some(Kept {
                typed: Some(typed), ..
            }) => typed.clone(),
            _ => self.inner.typed_value(node),
        }
    }

    fn nilled(&self, node: NodeKey) -> Option<bool> {
        match self.kept.get(&node) {
            Some(k) => k.nilled,
            None => self.inner.nilled(node),
        }
    }

    fn is_id(&self, node: NodeKey) -> bool {
        match self.kept.get(&node) {
            Some(k) => k.is_id,
            None => self.inner.is_id(node),
        }
    }

    fn is_idrefs(&self, node: NodeKey) -> bool {
        match self.kept.get(&node) {
            Some(k) => k.is_idrefs,
            None => self.inner.is_idrefs(node),
        }
    }
}
