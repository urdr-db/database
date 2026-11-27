//! XDM arrays.

use std::fmt;
use std::sync::Arc;

use crate::sequence::Sequence;

/// An XDM array: an ordered list of members, each of which is a sequence.
///
/// Cloning is a reference-count increment; modifying a shared array copies it
/// first. Member positions in this API are zero-based; XPath's one-based
/// positions are translated by the function library.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct XdmArray(Arc<Vec<Sequence>>);

impl XdmArray {
    /// Where the members are kept, if another array holds the same
    /// storage.
    pub(crate) fn shared_storage(&self) -> Option<usize> {
        (Arc::strong_count(&self.0) > 1).then(|| Arc::as_ptr(&self.0).addr())
    }

    /// The empty array.
    pub fn new() -> Self {
        Self::default()
    }

    /// The number of members.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the array has no members.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The member at a zero-based position.
    pub fn get(&self, index: usize) -> Option<&Sequence> {
        self.0.get(index)
    }

    /// Appends a member.
    pub fn push(&mut self, member: Sequence) {
        Arc::make_mut(&mut self.0).push(member);
    }

    /// Replaces the member at a zero-based position, returning `false` if the
    /// position is out of bounds.
    pub fn set(&mut self, index: usize, member: Sequence) -> bool {
        if index >= self.0.len() {
            return false;
        }
        if let Some(slot) = Arc::make_mut(&mut self.0).get_mut(index) {
            *slot = member;
        }
        true
    }

    /// The members in order.
    pub fn members(&self) -> &[Sequence] {
        &self.0
    }
}

impl From<Vec<Sequence>> for XdmArray {
    fn from(members: Vec<Sequence>) -> Self {
        Self(Arc::new(members))
    }
}

impl FromIterator<Sequence> for XdmArray {
    fn from_iter<I: IntoIterator<Item = Sequence>>(iter: I) -> Self {
        Self(Arc::new(iter.into_iter().collect()))
    }
}

impl fmt::Debug for XdmArray {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.0.iter()).finish()
    }
}
