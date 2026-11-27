//! Values in the form that crosses from one thread to another.
//!
//! A query that runs on several threads must not have them write the
//! same reference counts: every take and drop of a node, a sequence or a
//! map then waits for the other threads, and four threads are slower
//! than one (decision `values-per-thread`). So a value belongs to the
//! thread that works with it ([`Item`], [`Sequence`], [`NodeHandle`],
//! [`XdmMap`], [`XdmArray`]), and takes one of the forms here wherever it
//! is handed to another thread or kept where several threads read it: a
//! table of the run, a compiled stylesheet, a cache.
//!
//! [`Sequence::to_sent`] makes the form, once, on the thread that has
//! the value; [`SentSequence::to_local`] makes a value of the reading
//! thread from it. Both walk the whole value, so a value is sent where
//! it is kept, not each time it is read: the reader keeps what
//! `to_local` gave for as long as it needs it.
//!
//! What stays the same on the way: the identity and order of nodes (a
//! node is its tree and its key in it, and the tree itself is not
//! copied), the order of a map's entries, and every atomic value. What
//! does not: the storage of a sequence ([`Sequence::identity`]), which a
//! reader's copy has to itself.

use std::sync::Arc;

use crate::array::XdmArray;
use crate::atomic::AtomicValue;
use crate::function::FunctionItem;
use crate::item::Item;
use crate::map::XdmMap;
use crate::node::{NodeHandle, NodeKey, TreeSource};
use crate::sequence::Sequence;

/// A node, as it crosses threads: its tree and its key in it.
#[derive(Clone, Debug)]
pub struct SentNode {
    tree: Arc<dyn TreeSource>,
    key: NodeKey,
}

impl SentNode {
    /// The node `key` of `tree`.
    pub fn new(tree: Arc<dyn TreeSource>, key: NodeKey) -> Self {
        SentNode { tree, key }
    }

    /// The tree the node belongs to.
    pub fn tree(&self) -> &Arc<dyn TreeSource> {
        &self.tree
    }

    /// The node's key within its tree.
    pub fn key(&self) -> NodeKey {
        self.key
    }

    /// The node, for the thread that calls this.
    pub fn to_local(&self) -> NodeHandle {
        NodeHandle::new(Arc::clone(&self.tree), self.key)
    }
}

impl NodeHandle {
    /// The node in the form that crosses threads.
    pub fn to_sent(&self) -> SentNode {
        SentNode {
            tree: Arc::clone(self.tree()),
            key: self.key(),
        }
    }
}

/// An item, as it crosses threads.
#[derive(Clone, Debug)]
pub enum SentItem {
    /// An atomic value.
    Atomic(AtomicValue),
    /// A node.
    Node(SentNode),
    /// A function item other than a map or an array.
    Function(FunctionItem),
    /// A map.
    Map(SentMap),
    /// An array.
    Array(SentArray),
}

impl SentItem {
    /// The item, for the thread that calls this.
    pub fn to_local(&self) -> Item {
        match self {
            SentItem::Atomic(a) => Item::Atomic(a.clone()),
            SentItem::Node(n) => Item::Node(n.to_local()),
            SentItem::Function(f) => Item::Function(f.clone()),
            SentItem::Map(m) => Item::Map(m.to_local()),
            SentItem::Array(a) => Item::Array(a.to_local()),
        }
    }
}

impl Item {
    /// The item in the form that crosses threads.
    pub fn to_sent(&self) -> SentItem {
        match self {
            Item::Atomic(a) => SentItem::Atomic(a.clone()),
            Item::Node(n) => SentItem::Node(n.to_sent()),
            Item::Function(f) => SentItem::Function(f.clone()),
            Item::Map(m) => SentItem::Map(m.to_sent()),
            Item::Array(a) => SentItem::Array(a.to_sent()),
        }
    }
}

/// A sequence, as it crosses threads. Cloning shares the items.
#[derive(Clone, Debug, Default)]
pub struct SentSequence(Option<Arc<[SentItem]>>);

impl SentSequence {
    /// The empty sequence.
    pub fn empty() -> Self {
        SentSequence(None)
    }

    /// The number of items.
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |items| items.len())
    }

    /// Returns `true` for the empty sequence.
    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// The items.
    pub fn as_slice(&self) -> &[SentItem] {
        self.0.as_deref().unwrap_or(&[])
    }

    /// The sequence, for the thread that calls this.
    pub fn to_local(&self) -> Sequence {
        self.as_slice().iter().map(SentItem::to_local).collect()
    }
}

impl FromIterator<SentItem> for SentSequence {
    fn from_iter<I: IntoIterator<Item = SentItem>>(iter: I) -> Self {
        let items: Arc<[SentItem]> = iter.into_iter().collect();
        SentSequence((!items.is_empty()).then_some(items))
    }
}

impl Sequence {
    /// The sequence in the form that crosses threads.
    pub fn to_sent(&self) -> SentSequence {
        self.iter().map(Item::to_sent).collect()
    }
}

/// A map, as it crosses threads: its entries in their order.
#[derive(Clone, Debug, Default)]
pub struct SentMap(Arc<[(AtomicValue, SentSequence)]>);

impl SentMap {
    /// The number of entries.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the map has no entries.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The map, for the thread that calls this.
    pub fn to_local(&self) -> XdmMap {
        self.0
            .iter()
            .map(|(key, value)| (key.clone(), value.to_local()))
            .collect()
    }
}

impl XdmMap {
    /// The map in the form that crosses threads.
    pub fn to_sent(&self) -> SentMap {
        SentMap(
            self.iter()
                .map(|(key, value)| (key.clone(), value.to_sent()))
                .collect(),
        )
    }
}

/// An array, as it crosses threads: its members in their order.
#[derive(Clone, Debug, Default)]
pub struct SentArray(Arc<[SentSequence]>);

impl SentArray {
    /// The number of members.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the array has no members.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The array, for the thread that calls this.
    pub fn to_local(&self) -> XdmArray {
        self.0.iter().map(SentSequence::to_local).collect()
    }
}

impl XdmArray {
    /// The array in the form that crosses threads.
    pub fn to_sent(&self) -> SentArray {
        SentArray(self.members().iter().map(Sequence::to_sent).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The forms here are what may cross threads, whatever a value of
    /// one thread holds.
    #[test]
    fn the_sent_forms_cross_threads() {
        fn crosses<T: Send + Sync>() {}
        crosses::<SentNode>();
        crosses::<SentItem>();
        crosses::<SentSequence>();
        crosses::<SentMap>();
        crosses::<SentArray>();
    }

    #[test]
    fn atomic_values_maps_and_arrays_come_back_as_they_were() {
        let text = |s: &str| Sequence::one(AtomicValue::string(s));
        let numbers: Sequence = (1..=3)
            .map(|n| Item::Atomic(AtomicValue::integer(n)))
            .collect();
        let mut map = XdmMap::new();
        map.insert(AtomicValue::string("b"), numbers.clone());
        map.insert(AtomicValue::string("a"), text("x"));
        map.insert(AtomicValue::integer(7), Sequence::empty());
        let array = XdmArray::from(vec![numbers.clone(), Sequence::empty(), text("y")]);
        let all: Sequence = [
            Item::Map(map.clone()),
            Item::Array(array.clone()),
            Item::Atomic(AtomicValue::boolean(true)),
        ]
        .into_iter()
        .collect();

        let sent = all.to_sent();
        assert_eq!(sent.len(), 3);
        let back = std::thread::scope(|threads| {
            // Read on another thread, and sent back from it.
            threads
                .spawn(|| sent.to_local().to_sent())
                .join()
                .map(|sent| sent.to_local())
        })
        .expect("the reading thread ends");
        assert_eq!(back, all);
        let Some(Item::Map(back_map)) = back.get(0) else {
            panic!("a map comes back as a map");
        };
        // The entries keep their order.
        let keys: Vec<_> = back_map.keys().cloned().collect();
        let before: Vec<_> = map.keys().cloned().collect();
        assert_eq!(keys, before);

        assert!(Sequence::empty().to_sent().is_empty());
        assert!(SentSequence::empty().to_local().is_empty());
        assert_eq!(text("z").to_sent().to_local(), text("z"));
    }
}
