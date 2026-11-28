//! Stripping type annotations from a tree (XSLT 3.0, section 4.4.1):
//! the same nodes, every element `xs:untyped` and
//! every attribute `xs:untypedAtomic`, with their string values as typed
//! values.

use std::cmp::Ordering;
use std::sync::Arc;

use crate::annotation::TypeAnnotation;
use crate::atomic::AtomicType;
use crate::node::{NodeHandle, NodeKey, NodeKind, TreeId, TreeSource, UnparsedEntity};
use crate::place::{Place, TreeMark};
use crate::qname::QName;

/// The node `node` in a copy of its tree without type annotations, or
/// `node` itself when its tree has none. The copy is a new tree, so its
/// nodes are not identical to the originals; it shares their storage.
///
/// Elements become `xs:untyped`, attributes and text `xs:untypedAtomic`,
/// and no element is nilled. The `is-id` and `is-idrefs` properties are
/// kept.
#[must_use]
pub fn strip_type_annotations(node: &NodeHandle) -> NodeHandle {
    let tree = node.tree();
    if !is_typed(tree.as_ref()) {
        return node.clone();
    }
    let stripped = Untyped {
        mark: TreeMark::fresh(),
        inner: Arc::clone(tree),
    };
    NodeHandle::new(Arc::new(stripped), node.key())
}

/// Whether any element or attribute of `tree` has a type annotation other
/// than the untyped ones.
fn is_typed(tree: &dyn TreeSource) -> bool {
    let untyped = |k: NodeKey| {
        matches!(
            tree.type_annotation(k),
            None | Some(
                TypeAnnotation::Untyped | TypeAnnotation::Atomic(AtomicType::UntypedAtomic)
            )
        )
    };
    let mut stack = vec![tree.root()];
    while let Some(k) = stack.pop() {
        if !untyped(k) {
            return true;
        }
        let mut a = tree.first_attribute(k);
        while let Some(ak) = a {
            if !untyped(ak) {
                return true;
            }
            a = tree.next_attribute(ak);
        }
        let mut c = tree.first_child(k);
        while let Some(ck) = c {
            if tree.kind(ck) == NodeKind::Element {
                stack.push(ck);
            }
            c = tree.next_sibling(ck);
        }
    }
    false
}

/// A tree seen without its type annotations.
#[derive(Debug)]
struct Untyped {
    mark: TreeMark,
    inner: Arc<dyn TreeSource>,
}

impl TreeSource for Untyped {
    fn tree_id(&self) -> TreeId {
        self.mark.id()
    }

    fn place(&self) -> Option<&Place> {
        self.mark.place()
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

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        self.inner.compare(a, b)
    }

    fn is_id(&self, node: NodeKey) -> bool {
        self.inner.is_id(node)
    }

    fn is_idrefs(&self, node: NodeKey) -> bool {
        self.inner.is_idrefs(node)
    }

    fn escaping_disabled(&self, node: NodeKey) -> bool {
        self.inner.escaping_disabled(node)
    }

    fn unparsed_entity(&self, node: NodeKey, name: &str) -> Option<UnparsedEntity> {
        self.inner.unparsed_entity(node, name)
    }

    fn unparsed_entities(&self, node: NodeKey) -> Vec<(Arc<str>, UnparsedEntity)> {
        self.inner.unparsed_entities(node)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    /// A document with one element `e` that claims the type `xs:integer`.
    #[derive(Debug)]
    struct Typed;

    impl TreeSource for Typed {
        fn tree_id(&self) -> TreeId {
            TreeId::fresh()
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
            (node.0 == 1).then(|| QName::local("e"))
        }
        fn parent(&self, node: NodeKey) -> Option<NodeKey> {
            (node.0 == 1).then_some(NodeKey(0))
        }
        fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
            (node.0 == 0).then_some(NodeKey(1))
        }
        fn next_sibling(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        fn first_attribute(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        fn next_attribute(&self, _: NodeKey) -> Option<NodeKey> {
            None
        }
        fn in_scope_namespaces(&self, _: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
            Vec::new()
        }
        fn string_value(&self, _: NodeKey) -> String {
            "5".to_owned()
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
        fn type_annotation(&self, node: NodeKey) -> Option<TypeAnnotation> {
            (node.0 == 1).then_some(TypeAnnotation::Atomic(AtomicType::Integer))
        }
    }

    #[test]
    fn stripping_leaves_untyped_nodes() {
        let doc = NodeHandle::new(Arc::new(Typed), NodeKey(0));
        let stripped = strip_type_annotations(&doc);
        assert!(stripped != doc);
        let e = stripped.tree().first_child(stripped.key()).unwrap();
        assert!(matches!(
            stripped.tree().type_annotation(e),
            Some(TypeAnnotation::Untyped)
        ));
        assert!(matches!(
            doc.tree().type_annotation(e),
            Some(TypeAnnotation::Atomic(AtomicType::Integer))
        ));
        assert_eq!(stripped.tree().string_value(e), "5");
        // A tree without types is used as it is.
        assert!(strip_type_annotations(&stripped) == stripped);
    }
}
