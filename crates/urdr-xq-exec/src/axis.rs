//! Axis iterators over any [`TreeSource`].
//!
//! Forward axes yield nodes in document order, reverse axes in reverse
//! document order, as predicates number them. Everything that can be
//! produced one node at a time is; `preceding` and `preceding-sibling`
//! collect first because the tree has no backward links.

use std::sync::Arc;

use urdr_xdm::{NodeHandle, NodeKey, NodeKind, TreeSource};
use urdr_xq_plan::Axis;

type Tree = Arc<dyn TreeSource>;

/// The nodes of `axis` from `node`.
pub(crate) fn axis(node: &NodeHandle, axis: Axis) -> Box<dyn Iterator<Item = NodeHandle>> {
    if let Some((element, _)) = node.namespace_owner() {
        return namespace_node_axis(node, element.clone(), axis);
    }
    let tree = Arc::clone(node.tree());
    let key = node.key();
    let wrap = move |t: &Tree, k: NodeKey| NodeHandle::new(Arc::clone(t), k);
    match axis {
        Axis::SelfAxis => Box::new(std::iter::once(node.clone())),
        Axis::Child => {
            let first = tree.first_child(key);
            Box::new(siblings(tree, first).map(move |(t, k)| wrap(&t, k)))
        }
        Axis::Attribute => {
            let mut next = tree.first_attribute(key);
            Box::new(std::iter::from_fn(move || {
                let k = next?;
                next = tree.next_attribute(k);
                Some(wrap(&tree, k))
            }))
        }
        Axis::Descendant => {
            let first = tree.first_child(key);
            Box::new(Descendants {
                tree,
                origin: key,
                next: first,
            })
        }
        Axis::DescendantOrSelf => Box::new(Descendants {
            tree,
            origin: key,
            next: Some(key),
        }),
        Axis::Parent => Box::new(tree.parent(key).map(|k| wrap(&tree, k)).into_iter()),
        Axis::Ancestor | Axis::AncestorOrSelf => {
            let mut next = if axis == Axis::Ancestor {
                tree.parent(key)
            } else {
                Some(key)
            };
            Box::new(std::iter::from_fn(move || {
                let k = next?;
                next = tree.parent(k);
                Some(wrap(&tree, k))
            }))
        }
        Axis::FollowingSibling => {
            if is_attribute_like(&tree, key) {
                return Box::new(std::iter::empty());
            }
            let first = tree.next_sibling(key);
            Box::new(siblings(tree, first).map(move |(t, k)| wrap(&t, k)))
        }
        Axis::PrecedingSibling => {
            if is_attribute_like(&tree, key) {
                return Box::new(std::iter::empty());
            }
            let mut before = Vec::new();
            if let Some(parent) = tree.parent(key) {
                let mut c = tree.first_child(parent);
                while let Some(k) = c {
                    if k == key {
                        break;
                    }
                    before.push(k);
                    c = tree.next_sibling(k);
                }
            }
            Box::new(before.into_iter().rev().map(move |k| wrap(&tree, k)))
        }
        Axis::Namespace => Box::new(node.namespace_nodes().into_iter()),
        Axis::Following => Box::new(following(tree, key).map(move |(t, k)| wrap(&t, k))),
        Axis::Preceding => {
            let nodes = preceding(&tree, key);
            Box::new(nodes.into_iter().rev().map(move |k| wrap(&tree, k)))
        }
    }
}

/// The nodes of `axis` from a namespace node of `element`. Its tree holds
/// only the element's namespace nodes, so the axes that leave the node go
/// through the element: it is the parent, and the namespace node comes
/// before the element's attributes and children in document order.
fn namespace_node_axis(
    node: &NodeHandle,
    element: NodeHandle,
    a: Axis,
) -> Box<dyn Iterator<Item = NodeHandle>> {
    match a {
        Axis::SelfAxis | Axis::DescendantOrSelf => Box::new(std::iter::once(node.clone())),
        Axis::Parent => Box::new(std::iter::once(element)),
        Axis::Ancestor => {
            let above = axis(&element, Axis::Ancestor);
            Box::new(std::iter::once(element).chain(above))
        }
        Axis::AncestorOrSelf => {
            let above = axis(&element, Axis::Ancestor);
            Box::new([node.clone(), element].into_iter().chain(above))
        }
        Axis::Following => {
            let inside = axis(&element, Axis::Descendant);
            Box::new(inside.chain(axis(&element, Axis::Following)))
        }
        Axis::Preceding => axis(&element, Axis::Preceding),
        Axis::Child
        | Axis::Descendant
        | Axis::Attribute
        | Axis::Namespace
        | Axis::FollowingSibling
        | Axis::PrecedingSibling => Box::new(std::iter::empty()),
    }
}

fn is_attribute_like(tree: &Tree, key: NodeKey) -> bool {
    matches!(tree.kind(key), NodeKind::Attribute | NodeKind::Namespace)
}

/// `first` and its following siblings.
fn siblings(tree: Tree, first: Option<NodeKey>) -> impl Iterator<Item = (Tree, NodeKey)> {
    let mut next = first;
    std::iter::from_fn(move || {
        let k = next?;
        next = tree.next_sibling(k);
        Some((Arc::clone(&tree), k))
    })
}

/// Pre-order walk of the subtree below `origin`, starting at `next`.
struct Descendants {
    tree: Tree,
    origin: NodeKey,
    next: Option<NodeKey>,
}

impl Descendants {
    fn successor(&self, current: NodeKey) -> Option<NodeKey> {
        if let Some(c) = self.tree.first_child(current) {
            return Some(c);
        }
        let mut n = current;
        loop {
            if n == self.origin {
                return None;
            }
            if let Some(s) = self.tree.next_sibling(n) {
                return Some(s);
            }
            n = self.tree.parent(n)?;
        }
    }
}

impl Iterator for Descendants {
    type Item = NodeHandle;

    fn next(&mut self) -> Option<NodeHandle> {
        let current = self.next?;
        self.next = self.successor(current);
        Some(NodeHandle::new(Arc::clone(&self.tree), current))
    }
}

/// The `following` axis: for the node and each ancestor, the following
/// siblings and their subtrees. For an attribute, the subtree of its
/// element comes first.
fn following(tree: Tree, key: NodeKey) -> impl Iterator<Item = (Tree, NodeKey)> {
    let mut start = Vec::new();
    let mut n = Some(key);
    if is_attribute_like(&tree, key) {
        if let Some(parent) = tree.parent(key) {
            start.push(Descendants {
                tree: Arc::clone(&tree),
                origin: parent,
                next: tree.first_child(parent),
            });
        }
        n = tree.parent(key);
    }
    let mut chain: Vec<NodeKey> = Vec::new();
    while let Some(k) = n {
        chain.push(k);
        n = tree.parent(k);
    }
    let rest = chain.into_iter().flat_map({
        let tree = Arc::clone(&tree);
        move |a| {
            let tree2 = Arc::clone(&tree);
            siblings(Arc::clone(&tree), tree.next_sibling(a)).flat_map(move |(_, s)| Descendants {
                tree: Arc::clone(&tree2),
                origin: s,
                next: Some(s),
            })
        }
    });
    start
        .into_iter()
        .flatten()
        .chain(rest)
        .map(move |h| (Arc::clone(&tree), h.key()))
}

/// The `preceding` axis in document order: nodes before `key` that are not
/// its ancestors (and never attributes).
fn preceding(tree: &Tree, key: NodeKey) -> Vec<NodeKey> {
    let stop = if is_attribute_like(tree, key) {
        match tree.parent(key) {
            Some(p) => p,
            None => return Vec::new(),
        }
    } else {
        key
    };
    let mut ancestors = Vec::new();
    let mut a = tree.parent(stop);
    while let Some(k) = a {
        ancestors.push(k);
        a = tree.parent(k);
    }
    let root = tree.root();
    let walk = Descendants {
        tree: Arc::clone(tree),
        origin: root,
        next: Some(root),
    };
    walk.map(|h| h.key())
        .take_while(|k| *k != stop)
        .filter(|k| !ancestors.contains(k))
        .collect()
}
