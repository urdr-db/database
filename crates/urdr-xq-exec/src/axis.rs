//! Axis iterators over any [`TreeSource`].
//!
//! Forward axes yield nodes in document order, reverse axes in reverse
//! document order, as predicates number them. Everything that can be
//! produced one node at a time is; `preceding` and `preceding-sibling`
//! step backwards one node at a time on trees that link backward
//! ([`TreeSource::links_backward`]); on others they collect a parent's
//! children, and `preceding` each subtree, when it gets to them.
//!
//! On a tree that keeps its nodes in document order
//! ([`TreeSource::scans`]) the `descendant` axes do not walk at all for
//! a test of a kind or a name: [`scan`] asks the tree for the next node
//! that passes it.

use std::sync::Arc;

use urdr_xdm::{NodeHandle, NodeKey, NodeKind, Scan, TreeSource};
use urdr_xq_plan::{Axis, NodeTest};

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
            if tree.links_backward() {
                let mut next = previous_sibling(&tree, key);
                return Box::new(std::iter::from_fn(move || {
                    let k = next?;
                    next = previous_sibling(&tree, k);
                    Some(wrap(&tree, k))
                }));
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
        Axis::Preceding if tree.links_backward() => {
            let stop = if is_attribute_like(&tree, key) {
                tree.parent(key)
            } else {
                Some(key)
            };
            let mut ancestor = stop.and_then(|k| tree.parent(k));
            let mut at = stop;
            Box::new(std::iter::from_fn(move || {
                loop {
                    let k = tree.previous_in_order(at?)?;
                    at = Some(k);
                    if Some(k) == ancestor {
                        ancestor = tree.parent(k);
                        continue;
                    }
                    return Some(wrap(&tree, k));
                }
            }))
        }
        Axis::Preceding => Box::new(preceding(tree, key).map(move |(t, k)| wrap(&t, k))),
    }
}

/// Hands the nodes of `axis` from `node` to `visit`, in the order
/// [`axis`] gives them, until there are no more or `visit` answers
/// `false`. The commonest axes are walked here, without an iterator made
/// for them.
#[inline]
pub(crate) fn each<E>(
    node: &NodeHandle,
    ax: Axis,
    mut visit: impl FnMut(NodeHandle) -> Result<bool, E>,
) -> Result<(), E> {
    if node.namespace_owner().is_none() {
        let tree = node.tree();
        let key = node.key();
        let wrap = |k: NodeKey| NodeHandle::new(Arc::clone(tree), k);
        let mut next = match ax {
            Axis::SelfAxis => {
                visit(node.clone())?;
                return Ok(());
            }
            Axis::Parent => {
                if let Some(parent) = tree.parent(key) {
                    visit(wrap(parent))?;
                }
                return Ok(());
            }
            Axis::Attribute => tree.first_attribute(key),
            Axis::Child => tree.first_child(key),
            Axis::Ancestor => tree.parent(key),
            Axis::AncestorOrSelf => Some(key),
            _ => return each_of(axis(node, ax), visit),
        };
        while let Some(k) = next {
            if !visit(wrap(k))? {
                break;
            }
            next = match ax {
                Axis::Attribute => tree.next_attribute(k),
                Axis::Child => tree.next_sibling(k),
                _ => tree.parent(k),
            };
        }
        return Ok(());
    }
    each_of(axis(node, ax), visit)
}

/// [`each`] for the nodes an iterator gives.
fn each_of<E>(
    nodes: impl Iterator<Item = NodeHandle>,
    mut visit: impl FnMut(NodeHandle) -> Result<bool, E>,
) -> Result<(), E> {
    for n in nodes {
        if !visit(n)? {
            break;
        }
    }
    Ok(())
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

/// The sibling before `key`, stepping back through the nodes before it
/// in document order: the first one whose parent is `key`'s parent is
/// it, and reaching the parent means there is none. For trees that
/// [link backward](TreeSource::links_backward).
fn previous_sibling(tree: &Tree, key: NodeKey) -> Option<NodeKey> {
    let parent = tree.parent(key)?;
    let mut k = tree.previous_in_order(key)?;
    while k != parent {
        let p = tree.parent(k)?;
        if p == parent {
            return Some(k);
        }
        k = p;
    }
    None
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

/// How many nodes a tree reads for [`Scanned`] before it stops to say
/// that it has found nothing yet. The reader checks there whether the
/// query was stopped, so a step that finds nothing in a large document
/// is cancelled as soon as one that finds a node every time.
pub(crate) const SCAN: usize = 1024;

/// The nodes `test` selects on `axis` from `node`, found by the tree
/// itself ([`TreeSource::next_below`]): for the `descendant` and
/// `descendant-or-self` axes, a test of a kind or of a name, and a tree
/// that says it [`scans`](TreeSource::scans). `None` for every other
/// step, which is walked ([`axis`]).
pub(crate) fn scan<'a>(node: &NodeHandle, axis: Axis, test: &'a NodeTest) -> Option<Scanned<'a>> {
    let or_self = match axis {
        Axis::Descendant => false,
        Axis::DescendantOrSelf => true,
        _ => return None,
    };
    let (kind, namespace, local) = match test {
        NodeTest::AnyKind => (None, None, None),
        NodeTest::Kind(
            kind @ (NodeKind::Element
            | NodeKind::Text
            | NodeKind::Comment
            | NodeKind::ProcessingInstruction),
        ) => (Some(*kind), None, None),
        NodeTest::Pi(target) => (Some(NodeKind::ProcessingInstruction), None, Some(&**target)),
        NodeTest::Name {
            kind: NodeKind::Element,
            namespace,
            local,
        } => (
            Some(NodeKind::Element),
            namespace.as_deref(),
            local.as_deref(),
        ),
        _ => return None,
    };
    if !node.tree().scans() || node.namespace_owner().is_some() {
        return None;
    }
    // The node itself, for `descendant-or-self`, is tested here: the
    // tree finds only what is below it.
    let own = or_self
        && kind.is_none_or(|k| node.kind() == k)
        && ((namespace.is_none() && local.is_none())
            || node.name().is_some_and(|q| {
                local.is_none_or(|l| l == q.local_name())
                    && namespace.is_none_or(|ns| ns == q.namespace().unwrap_or(""))
            }));
    Some(Scanned {
        tree: Arc::clone(node.tree()),
        origin: node.key(),
        own,
        after: Some(node.key()),
        kind,
        namespace,
        local,
    })
}

/// The nodes of [`scan`], in document order. An item is `None` where the
/// tree stopped without a node ([`SCAN`]): whoever reads it sees there
/// whether the query goes on, as it does at every node.
pub(crate) struct Scanned<'a> {
    tree: Tree,
    origin: NodeKey,
    /// Whether the origin itself is still to be given.
    own: bool,
    /// Where the tree is asked from next; `None` after the last node.
    after: Option<NodeKey>,
    kind: Option<NodeKind>,
    namespace: Option<&'a str>,
    local: Option<&'a str>,
}

impl Iterator for Scanned<'_> {
    type Item = Option<NodeHandle>;

    fn next(&mut self) -> Option<Option<NodeHandle>> {
        if self.own {
            self.own = false;
            return Some(Some(NodeHandle::new(Arc::clone(&self.tree), self.origin)));
        }
        let after = self.after?;
        let (kind, namespace, local) = (self.kind, self.namespace, self.local);
        match (self.tree).next_below(self.origin, after, kind, namespace, local, SCAN) {
            Scan::Found(key) => {
                self.after = Some(key);
                Some(Some(NodeHandle::new(Arc::clone(&self.tree), key)))
            }
            Scan::Paused(key) => {
                self.after = Some(key);
                Some(None)
            }
            Scan::End => {
                self.after = None;
                None
            }
        }
    }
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

/// The `preceding` axis, in reverse document order, on a tree without
/// backward links: for the node (an attribute's element) and then each
/// ancestor, its previous siblings, nearest first, each with its subtree read
/// forwards and given backwards. Each sibling list and
/// subtree is read only when the axis gets to it, so `preceding::x[1]`
/// stops at the first subtree holding an `x`.
fn preceding(tree: Tree, key: NodeKey) -> impl Iterator<Item = (Tree, NodeKey)> {
    let stop = if is_attribute_like(&tree, key) {
        tree.parent(key)
    } else {
        Some(key)
    };
    let mut chain = Vec::new();
    let mut n = stop;
    while let Some(k) = n {
        chain.push(k);
        n = tree.parent(k);
    }
    let t = Arc::clone(&tree);
    chain
        .into_iter()
        .flat_map(move |a| {
            let mut before = Vec::new();
            if let Some(parent) = t.parent(a) {
                let mut c = t.first_child(parent);
                while let Some(k) = c {
                    if k == a {
                        break;
                    }
                    before.push(k);
                    c = t.next_sibling(k);
                }
            }
            let t = Arc::clone(&t);
            before.into_iter().rev().flat_map(move |s| {
                let subtree: Vec<NodeKey> = Descendants {
                    tree: Arc::clone(&t),
                    origin: s,
                    next: Some(s),
                }
                .map(|h| h.key())
                .collect();
                subtree.into_iter().rev()
            })
        })
        .map(move |k| (Arc::clone(&tree), k))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use urdr_xml_parse::{ParseOptions, parse_tree};

    use super::*;

    fn named(local: &str) -> NodeTest {
        NodeTest::Name {
            kind: NodeKind::Element,
            namespace: Some(Arc::from("")),
            local: Some(Arc::from(local)),
        }
    }

    #[test]
    fn a_scan_stops_between_nodes_that_are_far_apart() {
        // 5,000 elements `a`, each with a text, then one `b`: some
        // 10,000 nodes lie before the only node the step selects.
        let mut xml = String::from("<r>");
        for _ in 0..5000 {
            xml.push_str("<a>t</a>");
        }
        xml.push_str("<b/></r>");
        let tree = parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap();
        let root = tree.root_handle();
        let b = named("b");
        let items: Vec<Option<NodeHandle>> = scan(&root, Axis::Descendant, &b).unwrap().collect();
        // The reader was given a chance to stop about every `SCAN` nodes.
        let pauses = items.iter().filter(|i| i.is_none()).count();
        assert!((9..=10).contains(&pauses), "{pauses} pauses");
        let found: Vec<&NodeHandle> = items.iter().flatten().collect();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name().unwrap().local_name(), "b");
        // Each node is found when it is asked for, not before.
        let a = named("a");
        let mut first = scan(&root, Axis::Descendant, &a).unwrap();
        assert!(first.next().unwrap().is_some());
        assert!(first.next().unwrap().is_some());
        // The node itself is given by `descendant-or-self` alone, and
        // only when it passes the test.
        let r = root.children().next().unwrap();
        let own = |axis, test: &NodeTest| {
            let first = scan(&r, axis, test).unwrap().next().unwrap().unwrap();
            first.name().unwrap().local_name().to_owned()
        };
        assert_eq!(own(Axis::DescendantOrSelf, &named("r")), "r");
        assert_eq!(own(Axis::DescendantOrSelf, &named("a")), "a");
        assert!(
            scan(&r, Axis::Descendant, &named("r"))
                .unwrap()
                .all(|i| i.is_none())
        );
        // Other axes and other tests are walked.
        assert!(scan(&r, Axis::Child, &a).is_none());
        assert!(scan(&r, Axis::Following, &a).is_none());
        let attribute = NodeTest::Kind(NodeKind::Attribute);
        assert!(scan(&r, Axis::Descendant, &attribute).is_none());
        let document = NodeTest::Kind(NodeKind::Document);
        assert!(scan(&root, Axis::DescendantOrSelf, &document).is_none());
    }
}
