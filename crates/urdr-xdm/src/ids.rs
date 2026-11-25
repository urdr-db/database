//! A table from ID values to the elements they identify, so that `fn:id`
//! and `fn:element-with-id` look values up instead of reading the whole
//! tree on every call.
//!
//! A tree that never changes can build its table once, the first time it
//! is asked ([`TreeSource::id_index`]). The table holds exactly what a walk
//! of the tree in document order finds, so lookups give the walk's answer.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::node::{NodeKey, NodeKind, TreeSource};

/// For each ID value of a tree, the first element in document order that
/// `fn:id` and `fn:element-with-id` give for it.
#[derive(Debug, Default)]
pub struct IdIndex {
    id: HashMap<Box<str>, NodeKey>,
    element_with_id: HashMap<Box<str>, NodeKey>,
}

impl IdIndex {
    /// Reads every element below `root` of `tree`, in document order: an
    /// ID attribute identifies its element for both functions; an element
    /// that is itself an ID identifies itself for `fn:id` and its parent
    /// element for `fn:element-with-id`. Values are trimmed of XML
    /// whitespace, as the functions compare them.
    #[must_use]
    pub fn build(tree: &dyn TreeSource, root: NodeKey) -> Self {
        let mut index = Self::default();
        let mut stack = Vec::new();
        push_children(tree, root, &mut stack);
        while let Some(e) = stack.pop() {
            if tree.kind(e) != NodeKind::Element {
                continue;
            }
            push_children(tree, e, &mut stack);
            let mut attr = tree.first_attribute(e);
            while let Some(a) = attr {
                if tree.is_id(a) {
                    let value = tree.string_value(a);
                    let value = trim(&value);
                    offer(tree, &mut index.id, value, e);
                    offer(tree, &mut index.element_with_id, value, e);
                }
                attr = tree.next_attribute(a);
            }
            if tree.is_id(e) {
                let value = tree.string_value(e);
                let value = trim(&value);
                offer(tree, &mut index.id, value, e);
                if let Some(p) = tree.parent(e)
                    && tree.kind(p) == NodeKind::Element
                {
                    offer(tree, &mut index.element_with_id, value, p);
                }
            }
        }
        index
    }

    /// The element `fn:id` gives for `value`.
    #[must_use]
    pub fn id(&self, value: &str) -> Option<NodeKey> {
        self.id.get(value).copied()
    }

    /// The element `fn:element-with-id` gives for `value`.
    #[must_use]
    pub fn element_with_id(&self, value: &str) -> Option<NodeKey> {
        self.element_with_id.get(value).copied()
    }
}

/// Pushes the children of `node` so that the first child is popped first.
fn push_children(tree: &dyn TreeSource, node: NodeKey, stack: &mut Vec<NodeKey>) {
    let start = stack.len();
    let mut child = tree.first_child(node);
    while let Some(c) = child {
        stack.push(c);
        child = tree.next_sibling(c);
    }
    stack[start..].reverse();
}

fn trim(s: &str) -> &str {
    s.trim_matches([' ', '\t', '\n', '\r'])
}

/// Files `target` under `value`, keeping the earlier of two targets in
/// document order.
fn offer(
    tree: &dyn TreeSource,
    map: &mut HashMap<Box<str>, NodeKey>,
    value: &str,
    target: NodeKey,
) {
    match map.get_mut(value) {
        Some(t) => {
            if tree.compare(target, *t) == Ordering::Less {
                *t = target;
            }
        }
        None => {
            map.insert(value.into(), target);
        }
    }
}
