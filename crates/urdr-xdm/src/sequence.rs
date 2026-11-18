//! Sequences of items.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use crate::item::Item;

/// An immutable, ordered sequence of items.
///
/// The empty sequence and single items are stored inline; longer sequences
/// share one reference-counted buffer, so cloning and taking subsequences never
/// copy items. XDM does not nest sequences: concatenation flattens.
///
/// Positions in this API are zero-based.
#[derive(Clone, Default)]
pub struct Sequence(Repr);

#[derive(Clone, Default)]
enum Repr {
    #[default]
    Empty,
    One(Item),
    // Invariant: `range` lies within `items` and holds at least two items.
    Many {
        items: Arc<[Item]>,
        range: Range<usize>,
    },
}

impl Sequence {
    /// The empty sequence.
    pub fn empty() -> Self {
        Sequence(Repr::Empty)
    }

    /// A sequence of one item.
    pub fn one(item: impl Into<Item>) -> Self {
        Sequence(Repr::One(item.into()))
    }

    fn from_shared(items: Arc<[Item]>, range: Range<usize>) -> Self {
        match range.len() {
            0 => Sequence::empty(),
            1 => match items.get(range.start) {
                Some(item) => Sequence(Repr::One(item.clone())),
                None => Sequence::empty(),
            },
            _ => Sequence(Repr::Many { items, range }),
        }
    }

    /// The items as a slice.
    pub fn as_slice(&self) -> &[Item] {
        match &self.0 {
            Repr::Empty => &[],
            Repr::One(item) => std::slice::from_ref(item),
            Repr::Many { items, range } => items.get(range.clone()).unwrap_or(&[]),
        }
    }

    /// The number of items.
    pub fn len(&self) -> usize {
        match &self.0 {
            Repr::Empty => 0,
            Repr::One(_) => 1,
            Repr::Many { range, .. } => range.len(),
        }
    }

    /// Returns `true` for the empty sequence.
    pub fn is_empty(&self) -> bool {
        matches!(self.0, Repr::Empty)
    }

    /// The item at a zero-based position.
    pub fn get(&self, index: usize) -> Option<&Item> {
        self.as_slice().get(index)
    }

    /// The only item, if the sequence has exactly one.
    pub fn as_singleton(&self) -> Option<&Item> {
        match &self.0 {
            Repr::One(item) => Some(item),
            _ => None,
        }
    }

    /// Iterates over the items.
    pub fn iter(&self) -> std::slice::Iter<'_, Item> {
        self.as_slice().iter()
    }

    /// The items from zero-based position `start`, at most `len` of them. Out of
    /// range bounds are clamped, as in `fn:subsequence`. Shares storage with `self`.
    pub fn subsequence(&self, start: usize, len: usize) -> Sequence {
        let n = self.len();
        let start = start.min(n);
        let end = start.saturating_add(len).min(n);
        match &self.0 {
            Repr::Many { items, range } => {
                Sequence::from_shared(Arc::clone(items), range.start + start..range.start + end)
            }
            _ if start < end => self.clone(),
            _ => Sequence::empty(),
        }
    }

    /// The concatenation of two sequences.
    pub fn concat(&self, other: &Sequence) -> Sequence {
        if self.is_empty() {
            return other.clone();
        }
        if other.is_empty() {
            return self.clone();
        }
        let mut builder = SequenceBuilder::with_capacity(self.len() + other.len());
        builder.extend_from(self);
        builder.extend_from(other);
        builder.build()
    }
}

impl From<Item> for Sequence {
    fn from(item: Item) -> Self {
        Sequence(Repr::One(item))
    }
}

impl From<crate::atomic::AtomicValue> for Sequence {
    fn from(value: crate::atomic::AtomicValue) -> Self {
        Sequence::one(value)
    }
}

impl From<Vec<Item>> for Sequence {
    fn from(mut items: Vec<Item>) -> Self {
        match items.len() {
            0 => Sequence::empty(),
            1 => match items.pop() {
                Some(item) => Sequence(Repr::One(item)),
                None => Sequence::empty(),
            },
            n => Sequence(Repr::Many {
                items: Arc::from(items),
                range: 0..n,
            }),
        }
    }
}

impl FromIterator<Item> for Sequence {
    fn from_iter<I: IntoIterator<Item = Item>>(iter: I) -> Self {
        Sequence::from(iter.into_iter().collect::<Vec<_>>())
    }
}

impl<'a> IntoIterator for &'a Sequence {
    type Item = &'a Item;
    type IntoIter = std::slice::Iter<'a, Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl PartialEq for Sequence {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for Sequence {}

impl fmt::Debug for Sequence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// Builds a sequence item by item.
#[derive(Debug, Default)]
pub struct SequenceBuilder {
    items: Vec<Item>,
}

impl SequenceBuilder {
    /// An empty builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty builder with room for `capacity` items.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            items: Vec::with_capacity(capacity),
        }
    }

    /// Appends one item.
    pub fn push(&mut self, item: impl Into<Item>) {
        self.items.push(item.into());
    }

    /// Appends every item of a sequence.
    pub fn extend_from(&mut self, sequence: &Sequence) {
        self.items.extend_from_slice(sequence.as_slice());
    }

    /// The number of items so far.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Returns `true` if no items have been added.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Finishes the sequence.
    pub fn build(self) -> Sequence {
        Sequence::from(self.items)
    }
}
