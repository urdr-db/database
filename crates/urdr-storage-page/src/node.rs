//! The B+tree node page format: a slotted page with fence keys and a shared
//! key prefix stored once.
//!
//! A node page covers the keys `lower < key <= upper`, where `lower` and
//! `upper` are its *fence keys* (an empty fence means unbounded). Every key
//! on the page starts with the common prefix of the two fences, so only the
//! rest of each key (its *suffix*) is stored. Node IDs in one subtree share
//! long prefixes, so this saves much of the space a key would take.
//!
//! Payload layout (offsets from the start of the page payload):
//!
//! | Offset | Size | Field |
//! | --- | --- | --- |
//! | 0 | 2 | slot count |
//! | 2 | 2 | start of the data heap |
//! | 4 | 2 | bytes of dead space in the heap |
//! | 6 | 2 | prefix length |
//! | 8 | 1 | level: 0 for a leaf |
//! | 9 | 7 | reserved, zero |
//! | 16 | 8 | link: right sibling of a leaf, rightmost child of an inner page (0 = none) |
//! | 24 | 2+2 | lower fence: heap offset and length |
//! | 28 | 2+2 | upper fence: heap offset and length |
//! | 32 | 12 × n | slots, sorted by key |
//! | … | | free space |
//! | heap | | fences, key suffixes and values, growing down from the end |
//!
//! A slot is: heap offset (2), suffix length (2), value length (2),
//! reserved (2), and the first four suffix bytes big-endian (the *head*),
//! so most comparisons during a search never touch the heap.
//!
//! In an inner page, each value is the 8-byte page ID of the child holding
//! keys up to and including that slot's key; the link is the child for keys
//! above the last slot.
//!
//! # Checking a page
//!
//! [`NodeRef::from_bytes`] and [`Node::open_bytes`] check the whole page
//! before they hand out a view: the header, both fences and every slot. A
//! damaged page is reported as [`NodeError::Corrupt`] instead of being
//! trusted. The check reads every slot, so it costs as much as the page has
//! entries, and a page's bytes need it only once: whoever keeps a page in
//! memory may remember that its current bytes passed and view them again
//! with [`NodeRef::from_checked_bytes`] or [`Node::open_checked_bytes`],
//! which check nothing (decision `page-check-once`). The buffer manager
//! keeps that mark per page version.
//!
//! A read-only view never reads outside the page and never panics, whatever
//! the bytes are: an offset or length that points outside the page gives an
//! empty key, fence or value. On a page that passed the check this never
//! happens. It is a second net under the mark, so a view of bytes that
//! were not checked after all gives a wrong answer and not a crash.

use std::cmp::Ordering;

use urdr_storage_api::{PAGE_HEADER_SIZE, PAGE_PAYLOAD_SIZE, PAGE_SIZE, PageBuf, PageId, PageType};

const HEADER: usize = 32;
const SLOT: usize = 12;

/// Bytes a slot takes, besides its entry's suffix and value.
pub const SLOT_SIZE: usize = SLOT;
const PAYLOAD: usize = PAGE_PAYLOAD_SIZE;

/// The largest key plus value a node accepts, so that any page can hold at
/// least four entries next to two maximal fences. Larger values belong in
/// overflow pages.
pub const MAX_ENTRY: usize = (PAYLOAD - HEADER) / 8 - SLOT;

/// Why a node operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeError {
    /// The entry does not fit in the free space; split the page.
    Full,
    /// The key is outside the page's fences.
    OutOfRange,
    /// The key and value together exceed [`MAX_ENTRY`], or a fence is longer
    /// than [`MAX_ENTRY`].
    TooLarge,
    /// The page's contents are inconsistent.
    Corrupt(&'static str),
}

fn u16_at(b: &[u8], off: usize) -> usize {
    u16::from_le_bytes([b[off], b[off + 1]]) as usize
}

fn put_u16(b: &mut [u8], off: usize, v: usize) {
    b[off..off + 2].copy_from_slice(&(v as u16).to_le_bytes());
}

fn head_of(suffix: &[u8]) -> u32 {
    let mut h = [0u8; 4];
    let n = suffix.len().min(4);
    h[..n].copy_from_slice(&suffix[..n]);
    u32::from_be_bytes(h)
}

/// A view of a B+tree node page.
#[derive(Debug)]
pub struct Node<'a> {
    page: &'a mut [u8; PAGE_SIZE],
}

const LSN_AT: usize = 16;
const TYPE_AT: usize = 6;

fn payload(page: &[u8; PAGE_SIZE]) -> &[u8] {
    &page[PAGE_HEADER_SIZE..]
}

fn payload_mut(page: &mut [u8; PAGE_SIZE]) -> &mut [u8] {
    &mut page[PAGE_HEADER_SIZE..]
}

/// A zeroed page that keeps `lsn` (the page LSN is not part of the node).
fn fresh_page(lsn: &[u8]) -> Box<[u8; PAGE_SIZE]> {
    let mut p = Box::new([0u8; PAGE_SIZE]);
    p[LSN_AT..LSN_AT + 8].copy_from_slice(lsn);
    p
}

/// A read-only view of a B+tree node page.
#[derive(Debug)]
pub struct NodeRef<'a> {
    p: &'a [u8],
}

impl<'a> NodeRef<'a> {
    /// Views `page`, checking that its header is consistent.
    pub fn new(page: &'a PageBuf) -> Result<Self, NodeError> {
        Self::from_bytes(page.as_bytes())
    }

    /// Views the raw bytes of a whole page (as the buffer manager holds
    /// them), checking that its header, fences and slots are consistent.
    ///
    /// The check reads every slot. A caller that views the same bytes again
    /// and again remembers that they passed and uses
    /// [`from_checked_bytes`](Self::from_checked_bytes) from then on.
    pub fn from_bytes(page: &'a [u8; PAGE_SIZE]) -> Result<Self, NodeError> {
        let r = Self { p: payload(page) };
        r.check()?;
        Ok(r)
    }

    /// Views the raw bytes of a whole page that passed
    /// [`from_bytes`](Self::from_bytes) and did not change since, without
    /// checking them again.
    ///
    /// On bytes that would not pass, the view still never panics or reads
    /// outside the page, but what it returns is meaningless.
    pub fn from_checked_bytes(page: &'a [u8; PAGE_SIZE]) -> Self {
        Self { p: payload(page) }
    }

    /// The `len` payload bytes from `at` on, or none if they would not lie
    /// inside the page. On a page that passed the check they always do.
    fn span(&self, at: usize, len: usize) -> &[u8] {
        self.p.get(at..at + len).unwrap_or(&[])
    }

    fn check(&self) -> Result<(), NodeError> {
        let n = self.len();
        let heap = u16_at(self.p, 2);
        if HEADER + n * SLOT > heap || heap > PAYLOAD {
            return Err(NodeError::Corrupt("slots overlap the heap"));
        }
        if self.p[9..16].iter().any(|&b| b != 0) {
            return Err(NodeError::Corrupt("reserved bytes set"));
        }
        for (off_at, len_at) in [(24, 26), (28, 30)] {
            let (o, l) = (u16_at(self.p, off_at), u16_at(self.p, len_at));
            if l > 0 && (o < heap || o + l > PAYLOAD) {
                return Err(NodeError::Corrupt("fence outside the heap"));
            }
        }
        if self.prefix_len() > self.lower().len().min(self.upper().len())
            && !(self.lower().is_empty() || self.upper().is_empty())
        {
            return Err(NodeError::Corrupt("prefix longer than a fence"));
        }
        for i in 0..n {
            let s = HEADER + i * SLOT;
            let (o, kl, vl) = (
                u16_at(self.p, s),
                u16_at(self.p, s + 2),
                u16_at(self.p, s + 4),
            );
            if o < heap || o + kl + vl > PAYLOAD {
                return Err(NodeError::Corrupt("entry outside the heap"));
            }
        }
        Ok(())
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        u16_at(self.p, 0)
    }

    /// Whether the page holds no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 0 for a leaf, higher for inner pages.
    pub fn level(&self) -> u8 {
        self.p[8]
    }

    /// The right sibling (leaf) or rightmost child (inner page).
    pub fn link(&self) -> Option<PageId> {
        let v = u64::from_le_bytes(self.p[16..24].try_into().unwrap_or([0; 8]));
        (v != 0).then_some(PageId(v))
    }

    /// The lower fence (exclusive); empty means unbounded.
    pub fn lower(&self) -> &[u8] {
        self.span(u16_at(self.p, 24), u16_at(self.p, 26))
    }

    /// The upper fence (inclusive); empty means unbounded.
    pub fn upper(&self) -> &[u8] {
        self.span(u16_at(self.p, 28), u16_at(self.p, 30))
    }

    /// The prefix every key on the page shares.
    pub fn prefix(&self) -> &[u8] {
        &self.lower()[..self.prefix_len().min(self.lower().len())]
    }

    fn prefix_len(&self) -> usize {
        u16_at(self.p, 6)
    }

    /// Slot `i`: heap offset, suffix length, value length and head. A slot
    /// outside the page (which a checked page has none of) reads as an
    /// empty entry.
    fn slot(&self, i: usize) -> (usize, usize, usize, u32) {
        let s = HEADER + i * SLOT;
        let Some(b) = self.p.get(s..s + SLOT) else {
            return (0, 0, 0, 0);
        };
        let head = u32::from_le_bytes(b[8..12].try_into().unwrap_or([0; 4]));
        (u16_at(b, 0), u16_at(b, 2), u16_at(b, 4), head)
    }

    /// The stored suffix of entry `i`.
    pub fn suffix(&self, i: usize) -> &[u8] {
        let (o, kl, _, _) = self.slot(i);
        self.span(o, kl)
    }

    /// The full key of entry `i`.
    pub fn key(&self, i: usize) -> Vec<u8> {
        let (prefix, suffix) = (self.prefix(), self.suffix(i));
        let mut k = Vec::with_capacity(prefix.len() + suffix.len());
        k.extend_from_slice(prefix);
        k.extend_from_slice(suffix);
        k
    }

    /// The value of entry `i`.
    pub fn value(&self, i: usize) -> &[u8] {
        let (o, kl, vl, _) = self.slot(i);
        self.span(o + kl, vl)
    }

    /// Whether `key` lies within the fences.
    pub fn covers(&self, key: &[u8]) -> bool {
        let (lo, hi) = (self.lower(), self.upper());
        (lo.is_empty() || key > lo) && (hi.is_empty() || key <= hi)
    }

    /// Binary search for `key`: `Ok(i)` if entry `i` holds it, else
    /// `Err(i)` where it would be inserted. `key` must be covered.
    pub fn search(&self, key: &[u8]) -> Result<usize, usize> {
        let suffix = &key[self.prefix_len().min(key.len())..];
        let head = head_of(suffix);
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            let (_, _, _, h) = self.slot(mid);
            let ord = match h.cmp(&head) {
                Ordering::Equal => self.suffix(mid).cmp(suffix),
                o => o,
            };
            match ord {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => return Ok(mid),
            }
        }
        Err(lo)
    }

    /// The value stored under `key`, if any.
    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        if !self.covers(key) {
            return None;
        }
        self.search(key).ok().map(|i| self.value(i))
    }

    /// For an inner page: the child that holds `key`.
    pub fn child_for(&self, key: &[u8]) -> Option<PageId> {
        let i = match self.search(key) {
            Ok(i) | Err(i) => i,
        };
        if i < self.len() {
            let v = self.value(i);
            Some(PageId(u64::from_le_bytes(v.try_into().ok()?)))
        } else {
            self.link()
        }
    }

    /// Whether [`Node::insert`] of `key` and `value` would succeed, without
    /// changing anything. Returns the error the insert would return.
    pub fn fits(&self, key: &[u8], value: &[u8]) -> Result<(), NodeError> {
        if key.len() + value.len() > MAX_ENTRY {
            return Err(NodeError::TooLarge);
        }
        if !self.covers(key) {
            return Err(NodeError::OutOfRange);
        }
        let suffix = key.len() - self.prefix_len().min(key.len());
        let (need, reclaim) = match self.search(key) {
            Ok(i) => (
                suffix + value.len(),
                self.suffix(i).len() + self.value(i).len(),
            ),
            Err(_) => (suffix + value.len() + SLOT, 0),
        };
        if need > self.free_space() + reclaim {
            return Err(NodeError::Full);
        }
        Ok(())
    }

    /// Free bytes, counting dead space a compaction would reclaim.
    pub fn free_space(&self) -> usize {
        (u16_at(self.p, 2) + u16_at(self.p, 4)).saturating_sub(HEADER + self.len() * SLOT)
    }

    /// Bytes the entries, fences and slots take.
    pub fn used_space(&self) -> usize {
        (PAYLOAD - HEADER).saturating_sub(self.free_space())
    }
}

/// The separator between two neighbouring leaves whose keys end with `last`
/// and start with `next` (`last < next`): the left leaf keeps keys up to
/// and including it, the right one gets the keys above it.
///
/// Suffix truncation: the shortest prefix of `next` that is still greater
/// than `last`, if it is strictly below `next` (the right page's lower fence
/// is exclusive). Otherwise `last` itself.
pub fn leaf_separator(last: &[u8], next: &[u8]) -> Vec<u8> {
    let short = &next[..(common_prefix(last, next) + 1).min(next.len())];
    if short > last && short < next {
        short.to_vec()
    } else {
        last.to_vec()
    }
}

fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

impl<'a> Node<'a> {
    /// Formats `page` as an empty node.
    pub fn init(
        page: &'a mut PageBuf,
        level: u8,
        lower: &[u8],
        upper: &[u8],
        link: Option<PageId>,
    ) -> Result<Self, NodeError> {
        Self::init_bytes(page.as_bytes_mut(), level, lower, upper, link)
    }

    /// Like [`init`](Self::init), on the raw bytes of a whole page.
    pub fn init_bytes(
        page: &'a mut [u8; PAGE_SIZE],
        level: u8,
        lower: &[u8],
        upper: &[u8],
        link: Option<PageId>,
    ) -> Result<Self, NodeError> {
        if lower.len() > MAX_ENTRY || upper.len() > MAX_ENTRY {
            return Err(NodeError::TooLarge);
        }
        if !lower.is_empty() && !upper.is_empty() && lower >= upper {
            return Err(NodeError::OutOfRange);
        }
        page[TYPE_AT] = if level == 0 {
            PageType::BTreeLeaf
        } else {
            PageType::BTreeInner
        } as u8;
        let p = payload_mut(page);
        p.fill(0);
        let mut heap = PAYLOAD;
        heap -= upper.len();
        p[heap..heap + upper.len()].copy_from_slice(upper);
        put_u16(p, 28, heap);
        put_u16(p, 30, upper.len());
        heap -= lower.len();
        p[heap..heap + lower.len()].copy_from_slice(lower);
        put_u16(p, 24, heap);
        put_u16(p, 26, lower.len());
        put_u16(p, 2, heap);
        let prefix = if lower.is_empty() || upper.is_empty() {
            0
        } else {
            common_prefix(lower, upper)
        };
        put_u16(p, 6, prefix);
        p[8] = level;
        p[16..24].copy_from_slice(&link.map_or(0, |l| l.0).to_le_bytes());
        Ok(Self { page })
    }

    /// Views an existing node page for changes.
    pub fn open(page: &'a mut PageBuf) -> Result<Self, NodeError> {
        Self::open_bytes(page.as_bytes_mut())
    }

    /// Like [`open`](Self::open), on the raw bytes of a whole page.
    pub fn open_bytes(page: &'a mut [u8; PAGE_SIZE]) -> Result<Self, NodeError> {
        NodeRef::from_bytes(page)?;
        Ok(Self { page })
    }

    /// Like [`open_bytes`](Self::open_bytes), for a page whose bytes passed
    /// the check ([`NodeRef::from_bytes`]) and did not change since: it
    /// checks nothing.
    ///
    /// Unlike a read-only view, changing a page relies on the check: on
    /// bytes that would not pass, an insert or a removal may panic. Use it
    /// only where the check and this call are under the same exclusive hold
    /// of the page.
    pub fn open_checked_bytes(page: &'a mut [u8; PAGE_SIZE]) -> Self {
        Self { page }
    }

    /// A read-only view.
    pub fn as_ref(&self) -> NodeRef<'_> {
        NodeRef {
            p: payload(self.page),
        }
    }

    /// Sets the link (right sibling or rightmost child).
    pub fn set_link(&mut self, link: Option<PageId>) {
        payload_mut(self.page)[16..24].copy_from_slice(&link.map_or(0, |l| l.0).to_le_bytes());
    }

    /// Inserts `key` with `value`, replacing an existing value.
    pub fn insert(&mut self, key: &[u8], value: &[u8]) -> Result<(), NodeError> {
        if key.len() + value.len() > MAX_ENTRY {
            return Err(NodeError::TooLarge);
        }
        let r = self.as_ref();
        if !r.covers(key) {
            return Err(NodeError::OutOfRange);
        }
        let prefix = r.prefix_len();
        let suffix = &key[prefix..];
        let (index, replace) = match r.search(key) {
            Ok(i) => (i, true),
            Err(i) => (i, false),
        };
        let need = suffix.len() + value.len() + if replace { 0 } else { SLOT };
        let reclaim = if replace {
            r.suffix(index).len() + r.value(index).len()
        } else {
            0
        };
        if need > r.free_space() + reclaim {
            return Err(NodeError::Full);
        }
        let n = r.len();
        if replace {
            self.remove_at(index);
            return self.insert(key, value);
        }
        let contiguous = u16_at(payload(self.page), 2) - HEADER - n * SLOT;
        if contiguous < need {
            self.compact();
        }
        let p = payload_mut(self.page);
        let heap = u16_at(p, 2) - suffix.len() - value.len();
        p[heap..heap + suffix.len()].copy_from_slice(suffix);
        p[heap + suffix.len()..heap + suffix.len() + value.len()].copy_from_slice(value);
        put_u16(p, 2, heap);
        let at = HEADER + index * SLOT;
        p.copy_within(at..HEADER + n * SLOT, at + SLOT);
        put_u16(p, at, heap);
        put_u16(p, at + 2, suffix.len());
        put_u16(p, at + 4, value.len());
        put_u16(p, at + 6, 0);
        p[at + 8..at + 12].copy_from_slice(&head_of(suffix).to_le_bytes());
        put_u16(p, 0, n + 1);
        Ok(())
    }

    /// Inserts `key` with `value` after every key there, writing the same
    /// bytes as [`insert`](Self::insert) without searching for the place.
    /// Falls back to `insert` when `key` is not above the last key or the
    /// free space is not in one piece.
    fn push_last(&mut self, key: &[u8], value: &[u8]) -> Result<(), NodeError> {
        let r = self.as_ref();
        let n = r.len();
        let prefix = r.prefix_len();
        let above = n == 0 || {
            let (lp, ls) = (r.prefix(), r.suffix(n - 1));
            key.len() >= lp.len() && key[..lp.len()] == *lp && key[lp.len()..] > *ls
        };
        if !above || key.len() + value.len() > MAX_ENTRY || !r.covers(key) || key.len() < prefix {
            return self.insert(key, value);
        }
        let suffix = &key[prefix..];
        let need = suffix.len() + value.len() + SLOT;
        let p = payload(self.page);
        let contiguous = u16_at(p, 2) - HEADER - n * SLOT;
        if contiguous < need {
            return self.insert(key, value);
        }
        let p = payload_mut(self.page);
        let heap = u16_at(p, 2) - suffix.len() - value.len();
        p[heap..heap + suffix.len()].copy_from_slice(suffix);
        p[heap + suffix.len()..heap + suffix.len() + value.len()].copy_from_slice(value);
        put_u16(p, 2, heap);
        let at = HEADER + n * SLOT;
        put_u16(p, at, heap);
        put_u16(p, at + 2, suffix.len());
        put_u16(p, at + 4, value.len());
        put_u16(p, at + 6, 0);
        p[at + 8..at + 12].copy_from_slice(&head_of(suffix).to_le_bytes());
        put_u16(p, 0, n + 1);
        Ok(())
    }

    /// Removes `key`; returns whether it was present.
    pub fn remove(&mut self, key: &[u8]) -> bool {
        let r = self.as_ref();
        if !r.covers(key) {
            return false;
        }
        match r.search(key) {
            Ok(i) => {
                self.remove_at(i);
                true
            }
            Err(_) => false,
        }
    }

    fn remove_at(&mut self, i: usize) {
        let (_, kl, vl, _) = self.as_ref().slot(i);
        let p = payload_mut(self.page);
        let n = u16_at(p, 0);
        let at = HEADER + i * SLOT;
        p.copy_within(at + SLOT..HEADER + n * SLOT, at);
        p[HEADER + (n - 1) * SLOT..HEADER + n * SLOT].fill(0);
        put_u16(p, 0, n - 1);
        let dead = u16_at(p, 4) + kl + vl;
        put_u16(p, 4, dead);
    }

    /// Rewrites the heap without dead space.
    pub fn compact(&mut self) {
        let r = self.as_ref();
        let (level, link) = (r.level(), r.link());
        let (lower, upper) = (r.lower().to_vec(), r.upper().to_vec());
        let entries: Vec<(Vec<u8>, Vec<u8>)> = (0..r.len())
            .map(|i| (r.key(i), r.value(i).to_vec()))
            .collect();
        let mut fresh = fresh_page(&self.page[LSN_AT..LSN_AT + 8]);
        // Re-inserting entries that fit before always fits again.
        if let Ok(mut node) = Node::init_bytes(&mut fresh, level, &lower, &upper, link) {
            for (k, v) in &entries {
                let _ = node.insert(k, v);
            }
        }
        self.page.copy_from_slice(&fresh[..]);
    }

    /// Splits the page: entries from `at` on move into `right`, which is
    /// formatted with the separator as its lower fence. The separator is the
    /// last key that stays here, which becomes this page's upper fence. For
    /// a leaf, `right` takes over this page's right sibling and this page
    /// links to `right_id`. Returns the separator.
    ///
    /// The separator is shortened to the shortest key that still separates
    /// the two halves (suffix truncation), which keeps inner pages small.
    ///
    /// Both halves are written by appending the entries in key order, and
    /// come out byte for byte as inserting each entry into a fresh page
    /// would make them, so recovery cuts a logged split the same way.
    pub fn split(
        &mut self,
        right: &mut PageBuf,
        right_id: PageId,
        at: usize,
    ) -> Result<Vec<u8>, NodeError> {
        self.split_bytes(right.as_bytes_mut(), right_id, at)
    }

    /// Like [`split`](Self::split), into the raw bytes of a whole page.
    pub fn split_bytes(
        &mut self,
        right: &mut [u8; PAGE_SIZE],
        right_id: PageId,
        at: usize,
    ) -> Result<Vec<u8>, NodeError> {
        let r = self.as_ref();
        let n = r.len();
        if at == 0 || at >= n {
            return Err(NodeError::OutOfRange);
        }
        let level = r.level();
        let (lower, upper, link) = (r.lower().to_vec(), r.upper().to_vec(), r.link());
        // Left keeps keys <= separator, right gets keys > separator.
        let separator = if level == 0 {
            leaf_separator(&r.key(at - 1), &r.key(at))
        } else {
            r.key(at - 1)
        };
        let (right_link, left_link) = if level == 0 {
            (link, Some(right_id))
        } else {
            // The child of the last entry that stays becomes the left page's
            // rightmost child; its key becomes the separator.
            let child =
                PageId(u64::from_le_bytes(r.value(at - 1).try_into().map_err(
                    |_| NodeError::Corrupt("inner value is not a page ID"),
                )?));
            (link, Some(child))
        };
        let left_end = if level == 0 { at } else { at - 1 };
        let mut key = Vec::new();
        {
            let mut rn = Node::init_bytes(right, level, &separator, &upper, right_link)?;
            for i in at..n {
                key.clear();
                key.extend_from_slice(r.prefix());
                key.extend_from_slice(r.suffix(i));
                rn.push_last(&key, r.value(i))?;
            }
        }
        let mut fresh = fresh_page(&self.page[LSN_AT..LSN_AT + 8]);
        {
            let mut ln = Node::init_bytes(&mut fresh, level, &lower, &separator, left_link)?;
            for i in 0..left_end {
                key.clear();
                key.extend_from_slice(r.prefix());
                key.extend_from_slice(r.suffix(i));
                ln.push_last(&key, r.value(i))?;
            }
        }
        self.page.copy_from_slice(&fresh[..]);
        Ok(separator)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use std::collections::BTreeMap;

    use proptest::prelude::*;

    use super::*;

    fn key(path: &[u32]) -> Vec<u8> {
        path.iter().flat_map(|n| n.to_be_bytes()).collect()
    }

    #[test]
    fn insert_get_remove() {
        let mut page = PageBuf::zeroed();
        let mut n = Node::init(&mut page, 0, &[], &[], None).unwrap();
        n.insert(b"b", b"2").unwrap();
        n.insert(b"a", b"1").unwrap();
        n.insert(b"c", b"3").unwrap();
        n.insert(b"b", b"two").unwrap();
        let r = n.as_ref();
        assert_eq!(r.len(), 3);
        assert_eq!(r.get(b"b"), Some(&b"two"[..]));
        assert_eq!(r.key(0), b"a");
        assert!(n.remove(b"a"));
        assert!(!n.remove(b"a"));
        assert_eq!(n.as_ref().get(b"a"), None);
    }

    #[test]
    fn shared_prefix_is_stored_once() {
        let lower = key(&[1, 3, 7]);
        let upper = key(&[1, 3, 9]);
        let mut page = PageBuf::zeroed();
        let mut n = Node::init(&mut page, 0, &lower, &upper, None).unwrap();
        assert_eq!(n.as_ref().prefix(), &lower[..11]);
        let k = key(&[1, 3, 8, 2]);
        n.insert(&k, b"v").unwrap();
        assert_eq!(n.as_ref().suffix(0).len(), k.len() - 11);
        assert_eq!(n.as_ref().key(0), k);
        assert_eq!(n.insert(&key(&[1, 4]), b"x"), Err(NodeError::OutOfRange));
        assert_eq!(n.insert(&lower, b"x"), Err(NodeError::OutOfRange));
        n.insert(&upper, b"x").unwrap();
    }

    #[test]
    fn page_fills_then_reports_full() {
        let mut page = PageBuf::zeroed();
        let mut n = Node::init(&mut page, 0, &[], &[], None).unwrap();
        let mut count = 0u32;
        loop {
            match n.insert(&key(&[1, 2, count]), &[7; 20]) {
                Ok(()) => count += 1,
                Err(NodeError::Full) => break,
                Err(e) => panic!("{e:?}"),
            }
        }
        // 12-byte key + 20-byte value + 12-byte slot = 44 bytes each.
        assert_eq!(count as usize, (PAYLOAD - HEADER) / 44);
        assert!(n.as_ref().free_space() < 44);
    }

    #[test]
    fn largest_entry_fits_four_times_with_large_fences() {
        let lower = vec![1u8; MAX_ENTRY];
        let mut upper = vec![1u8; MAX_ENTRY];
        upper[0] = 2;
        let mut page = PageBuf::zeroed();
        let mut n = Node::init(&mut page, 0, &lower, &upper, None).unwrap();
        for i in 0..4u8 {
            let mut k = vec![1u8; 9];
            k.push(2 + i);
            let v = vec![0u8; MAX_ENTRY - k.len()];
            n.insert(&k, &v).unwrap();
        }
        assert_eq!(
            n.insert(&[1, 1, 1, 1, 1, 1, 1, 1, 1, 9], &vec![0; MAX_ENTRY + 1]),
            Err(NodeError::TooLarge)
        );
    }

    #[test]
    fn inner_page_routes_to_children() {
        let mut page = PageBuf::zeroed();
        let mut n = Node::init(&mut page, 1, &[], &[], Some(PageId(99))).unwrap();
        n.insert(b"g", &10u64.to_le_bytes()).unwrap();
        n.insert(b"p", &20u64.to_le_bytes()).unwrap();
        let r = n.as_ref();
        assert_eq!(r.child_for(b"a"), Some(PageId(10)));
        assert_eq!(r.child_for(b"g"), Some(PageId(10)));
        assert_eq!(r.child_for(b"h"), Some(PageId(20)));
        assert_eq!(r.child_for(b"z"), Some(PageId(99)));
    }

    #[test]
    fn corrupt_header_is_rejected() {
        let mut page = PageBuf::zeroed();
        Node::init(&mut page, 0, &[], &[], None).unwrap();
        page.payload_mut()[0] = 0xff;
        assert!(matches!(NodeRef::new(&page), Err(NodeError::Corrupt(_))));
    }

    /// Calls everything a read-only view offers.
    fn read_everything(n: &NodeRef<'_>, key: &[u8]) {
        let len = n.len();
        let _ = (n.is_empty(), n.level(), n.link(), n.lower(), n.upper());
        let _ = (n.prefix(), n.free_space(), n.used_space(), n.covers(key));
        let _ = (n.search(key), n.get(key), n.child_for(key));
        let _ = n.fits(key, b"value");
        for i in [
            0,
            1,
            len / 2,
            len.saturating_sub(1),
            len,
            len + 1,
            usize::from(u16::MAX),
        ] {
            let _ = (n.suffix(i), n.key(i), n.value(i));
        }
    }

    #[test]
    fn checked_view_skips_the_check() {
        let mut page = PageBuf::zeroed();
        let mut n = Node::init(&mut page, 0, b"a", b"z", Some(PageId(9))).unwrap();
        n.insert(b"key", b"value").unwrap();
        let checked = NodeRef::from_checked_bytes(page.as_bytes());
        assert_eq!(checked.get(b"key"), Some(&b"value"[..]));
        assert_eq!((checked.lower(), checked.upper()), (&b"a"[..], &b"z"[..]));
        assert_eq!(checked.link(), Some(PageId(9)));
        let mut m = Node::open_checked_bytes(page.as_bytes_mut());
        m.insert(b"other", b"2").unwrap();
        assert_eq!(NodeRef::new(&page).unwrap().len(), 2);
        // A damaged page: the full check reports it; the unchecked view
        // gives nonsense, but gives it without reading outside the page.
        page.payload_mut()[0] = 0xff;
        page.payload_mut()[1] = 0xff;
        assert!(matches!(NodeRef::new(&page), Err(NodeError::Corrupt(_))));
        let wrong = NodeRef::from_checked_bytes(page.as_bytes());
        assert_eq!(wrong.len(), usize::from(u16::MAX));
        assert_eq!(wrong.suffix(40_000), b"");
        assert_eq!(wrong.value(40_000), b"");
        read_everything(&wrong, b"key");
    }

    /// The split as it was built before `push_last`: every entry copied
    /// out, then inserted one by one into fresh pages.
    fn split_by_insert(
        page: &[u8; PAGE_SIZE],
        right: &mut [u8; PAGE_SIZE],
        right_id: PageId,
        at: usize,
    ) -> (Box<[u8; PAGE_SIZE]>, Vec<u8>) {
        let r = NodeRef::from_bytes(page).unwrap();
        let (n, level) = (r.len(), r.level());
        let entries: Vec<(Vec<u8>, Vec<u8>)> =
            (0..n).map(|i| (r.key(i), r.value(i).to_vec())).collect();
        let separator = if level == 0 {
            leaf_separator(&entries[at - 1].0, &entries[at].0)
        } else {
            entries[at - 1].0.clone()
        };
        let (right_link, left_link) = if level == 0 {
            (r.link(), Some(right_id))
        } else {
            let child = PageId(u64::from_le_bytes(
                entries[at - 1].1.as_slice().try_into().unwrap(),
            ));
            (r.link(), Some(child))
        };
        let left_end = if level == 0 { at } else { at - 1 };
        let mut rn = Node::init_bytes(right, level, &separator, r.upper(), right_link).unwrap();
        for (k, v) in &entries[at..] {
            rn.insert(k, v).unwrap();
        }
        let mut left = fresh_page(&page[LSN_AT..LSN_AT + 8]);
        let mut ln = Node::init_bytes(&mut left, level, r.lower(), &separator, left_link).unwrap();
        for (k, v) in &entries[..left_end] {
            ln.insert(k, v).unwrap();
        }
        (left, separator)
    }

    proptest! {
        /// A split builds the very bytes that inserting every entry into
        /// fresh pages built, for leaf and inner pages, with and without
        /// fences, dead space and a link, at every split point.
        #[test]
        fn split_builds_the_pages_inserts_would(
            ops in proptest::collection::vec(
                (0u8..5, proptest::collection::vec(0u32..8, 1..4), 0usize..60),
                2..400,
            ),
            leaf in any::<bool>(),
            fenced in any::<bool>(),
            linked in any::<bool>(),
            at_frac in 0.0f64..1.0,
        ) {
            let level = if leaf { 0 } else { 1 };
            let (lower, upper, base) = if fenced {
                (key(&[1, 3, 0]), key(&[1, 3, 9]), vec![1, 3])
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            let link = linked.then_some(PageId(99));
            let mut page = PageBuf::zeroed();
            let mut node = Node::init(&mut page, level, &lower, &upper, link).unwrap();
            for (op, path, vlen) in ops {
                let mut full = base.clone();
                full.extend(path.iter().map(|p| p + 1));
                let k = key(&full);
                if op == 0 {
                    node.remove(&k);
                } else {
                    let v = if leaf { vec![op; vlen] } else { (vlen as u64 + 2).to_le_bytes().to_vec() };
                    let _ = node.insert(&k, &v);
                }
            }
            let n = node.as_ref().len();
            prop_assume!(n >= 2 && (leaf || n >= 3));
            let lo = if leaf { 1 } else { 2 };
            let at = lo + ((n - lo) as f64 * at_frac) as usize;
            let at = at.min(n - 1);
            let mut want_right = Box::new([0u8; PAGE_SIZE]);
            let (want_left, want_sep) =
                split_by_insert(page.as_bytes(), &mut want_right, PageId(7), at);
            let mut right = Box::new([0u8; PAGE_SIZE]);
            let sep = Node::open_bytes(page.as_bytes_mut())
                .unwrap()
                .split_bytes(&mut right, PageId(7), at)
                .unwrap();
            prop_assert_eq!(sep, want_sep);
            prop_assert!(page.as_bytes()[..] == want_left[..], "left pages differ");
            prop_assert!(right[..] == want_right[..], "right pages differ");
        }

        /// A read-only view of bytes that never passed the check (random
        /// ones, and a real page with bytes overwritten) answers every
        /// question without a panic.
        #[test]
        fn unchecked_view_never_panics(
            random in proptest::collection::vec(any::<u8>(), HEADER + 40 * SLOT),
            damage in proptest::collection::vec((0usize..PAYLOAD, any::<u8>()), 0..12),
            in_header in proptest::collection::vec((0usize..HEADER + 4 * SLOT, any::<u8>()), 0..6),
            key in proptest::collection::vec(any::<u8>(), 0..24),
            real in any::<bool>(),
        ) {
            let mut page = PageBuf::zeroed();
            if real {
                let mut n = Node::init(&mut page, 0, b"a", b"zzzz", None).unwrap();
                for i in 0..60u32 {
                    n.insert(format!("k{i:03}").as_bytes(), &[i as u8; 30]).unwrap();
                }
            } else {
                page.payload_mut()[..random.len()].copy_from_slice(&random);
            }
            for (at, byte) in damage.into_iter().chain(in_header) {
                page.payload_mut()[at] = byte;
            }
            read_everything(&NodeRef::from_checked_bytes(page.as_bytes()), &key);
            // The full check never panics either, and a view it lets
            // through reads the same bytes.
            if let Ok(n) = NodeRef::new(&page) {
                read_everything(&n, &key);
            }
        }

        /// Random inserts and removes match a BTreeMap, survive compaction,
        /// and a split keeps every entry on the right side of the separator.
        #[test]
        fn behaves_like_a_sorted_map(
            ops in proptest::collection::vec(
                (any::<bool>(), proptest::collection::vec(0u32..6, 1..4), 0usize..40),
                1..300,
            ),
            leaf in any::<bool>(),
            fenced in any::<bool>(),
        ) {
            let level = if leaf { 0 } else { 1 };
            // With fences, every key lies under the node ID 1.3, so the page
            // stores that prefix once.
            let (lower, upper, base) = if fenced {
                (key(&[1, 3, 0]), key(&[1, 3, 9]), vec![1, 3])
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            let mut page = PageBuf::zeroed();
            let mut node = Node::init(&mut page, level, &lower, &upper, None).unwrap();
            let mut model: BTreeMap<Vec<u8>, Vec<u8>> = BTreeMap::new();
            for (insert, path, vlen) in ops {
                let mut full = base.clone();
                full.extend(path.iter().map(|p| p + 1));
                let k = key(&full);
                let v = if leaf { vec![path.len() as u8; vlen] } else { (vlen as u64 + 1).to_le_bytes().to_vec() };
                if insert {
                    match node.insert(&k, &v) {
                        Ok(()) => { model.insert(k, v); }
                        Err(NodeError::Full) => {}
                        Err(e) => prop_assert!(false, "{:?}", e),
                    }
                } else {
                    prop_assert_eq!(node.remove(&k), model.remove(&k).is_some());
                }
            }
            node.compact();
            let r = node.as_ref();
            prop_assert_eq!(r.len(), model.len());
            for (i, (k, v)) in model.iter().enumerate() {
                prop_assert_eq!(&r.key(i), k);
                prop_assert_eq!(r.value(i), v.as_slice());
                prop_assert_eq!(r.get(k), Some(v.as_slice()));
            }
            if model.len() >= 2 {
                let at = model.len() / 2;
                let mut right = PageBuf::zeroed();
                let sep = node.split(&mut right, PageId(7), at).unwrap();
                let l = NodeRef::new(&page).unwrap();
                let rr = NodeRef::new(&right).unwrap();
                for (k, v) in &model {
                    if k.as_slice() <= sep.as_slice() {
                        if leaf {
                            prop_assert_eq!(l.get(k), Some(v.as_slice()));
                        }
                        prop_assert!(rr.get(k).is_none());
                    } else {
                        prop_assert_eq!(rr.get(k), Some(v.as_slice()));
                        prop_assert!(l.get(k).is_none());
                    }
                }
                if leaf {
                    prop_assert_eq!(l.len() + rr.len(), model.len());
                    prop_assert_eq!(l.link(), Some(PageId(7)));
                }
            }
        }
    }
}
