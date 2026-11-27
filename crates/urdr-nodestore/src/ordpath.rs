//! ORDPATH node labels (P1-11, U-03).
//!
//! A label names one node for the node's whole life (invariant 6). It is the
//! path of ordinals from the document node down to the node: the document
//! node is the empty label, its children are `1`, `3`, `5`, ..., their
//! children `1.1`, `1.3`, and so on. Ordinals given at load time are odd;
//! the even numbers between them are kept free for *careting*, which lets a
//! later insert land between two siblings without renaming either.
//!
//! # Carets
//!
//! A label is a list of *steps*, one per level: each step is zero or more
//! even ordinals (carets) followed by one odd ordinal. A load-time step is a
//! single odd ordinal. A node inserted between siblings `1` and `3` gets a
//! step such as `2.7`: the caret `2` sorts between the neighbours, and
//! the odd ordinal after it closes the step, so `2.7` is one level, not
//! two. The parent of `5.2.7` is `5`, and its depth is 2.
//!
//! [`OrdPath::between`] makes such steps. The odd ordinal that closes an
//! inserted step is `2 * stamp + 1`, where the stamp names the document
//! version that made it, so a later version never makes a label that an
//! earlier version used, even for a node deleted since (U-03).
//!
//! An element's attributes take the first ordinals of its child list, before
//! its children, so attributes come before children in document order as
//! XDM requires.
//!
//! # Byte encoding
//!
//! Each ordinal is a signed 64-bit integer written as a self-delimiting,
//! byte-aligned code whose byte order is numeric order. Because each code
//! says how long it is (prefix-free), comparing two labels byte by byte
//! compares them ordinal by ordinal, and a label sorts before every label
//! that extends it. So byte order of the encoded labels is document order,
//! and a parent's label is a prefix of its children's.
//!
//! | First byte | Length | Values |
//! | --- | --- | --- |
//! | `0x38..=0x3F` | 2 to 9 bytes | below -64 (more bytes, more negative) |
//! | `0x40..=0x7F` | 1 byte | -64 to -1 |
//! | `0x80..=0xBF` | 1 byte | 0 to 63 |
//! | `0xC0..=0xC7` | 2 to 9 bytes | 64 and above |
//!
//! A first byte with `k` following bytes covers a contiguous range right
//! after (or before) the range of `k - 1` following bytes, and the following
//! bytes are big-endian, so codes of different lengths still compare
//! correctly. Bytes `0x00..=0x37` and `0xC8..=0xFF` never start a code;
//! [`OrdPath::from_bytes`] rejects them, and keys may use `0xFF` as an
//! "after every label" sentinel.

use std::cmp::Ordering;
use std::fmt;

/// The first byte that starts no ordinal code and sorts after every label.
pub const AFTER_ALL: u8 = 0xFF;

/// Why bytes are not a valid label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrdPathError {
    /// A byte that starts no ordinal code.
    BadTag(u8),
    /// The bytes end inside an ordinal code.
    Truncated,
    /// A code that is not the shortest for its value, or out of range.
    NotCanonical,
}

impl fmt::Display for OrdPathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadTag(b) => write!(f, "byte {b:#04x} starts no ORDPATH ordinal"),
            Self::Truncated => f.write_str("ORDPATH label ends inside an ordinal"),
            Self::NotCanonical => f.write_str("ORDPATH ordinal is not canonically encoded"),
        }
    }
}

impl std::error::Error for OrdPathError {}

/// `S_k`: how many values the codes with 1..=k following bytes cover
/// together, past the one-byte range.
fn span_before(k: u32) -> i128 {
    (1..k).map(|j| 1i128 << (8 * j)).sum()
}

/// The most bytes one ordinal's code takes: a tag and eight bytes.
const MAX_CODE: usize = 9;

/// Appends the code for `v` to `out`.
pub fn encode_ordinal(v: i64, out: &mut Vec<u8>) {
    let mut code = [0u8; MAX_CODE];
    let n = encode_into(v, &mut code);
    out.extend_from_slice(&code[..n]);
}

/// Writes the code for `v` to the start of `out`; returns its length.
fn encode_into(v: i64, out: &mut [u8; MAX_CODE]) -> usize {
    let v = i128::from(v);
    if (-64..64).contains(&v) {
        out[0] = (0x80 + v) as u8;
        return 1;
    }
    // Class k holds k bytes after the tag. Every i64 fits in class 8.
    let mut k = 1u32;
    loop {
        let width = 1i128 << (8 * k);
        let before = span_before(k);
        let (tag, payload) = if v >= 64 {
            let p = v - 64 - before;
            if p >= width && k < 8 {
                k += 1;
                continue;
            }
            (0xC0 + (k as u8 - 1), p)
        } else {
            // Class k covers [-(64 + before + width), -(64 + before)).
            let low = -(64 + before + width);
            if v < low && k < 8 {
                k += 1;
                continue;
            }
            (0x40 - k as u8, v - low)
        };
        let k = k as usize;
        out[0] = tag;
        let bytes = (payload as u64).to_be_bytes();
        out[1..=k].copy_from_slice(&bytes[8 - k..]);
        return 1 + k;
    }
}

/// Decodes one ordinal at the start of `bytes`; returns it and its length.
pub fn decode_ordinal(bytes: &[u8]) -> Result<(i64, usize), OrdPathError> {
    let &tag = bytes.first().ok_or(OrdPathError::Truncated)?;
    let (k, negative) = match tag {
        0x80..=0xBF => return Ok((i64::from(tag) - 0x80, 1)),
        0x40..=0x7F => return Ok((i64::from(tag) - 0x80, 1)),
        0xC0..=0xC7 => (u32::from(tag - 0xC0) + 1, false),
        0x38..=0x3F => (u32::from(0x40 - tag), true),
        _ => return Err(OrdPathError::BadTag(tag)),
    };
    let len = 1 + k as usize;
    let body = bytes.get(1..len).ok_or(OrdPathError::Truncated)?;
    let mut payload: i128 = 0;
    for &b in body {
        payload = (payload << 8) | i128::from(b);
    }
    let before = span_before(k);
    let v = if negative {
        -(64 + before + (1i128 << (8 * k))) + payload
    } else {
        64 + before + payload
    };
    let v = i64::try_from(v).map_err(|_| OrdPathError::NotCanonical)?;
    // Every payload of a class lies in that class's range, so the code is
    // the shortest one; only the i64 bound above can fail.
    Ok((v, len))
}

/// The length of the ordinal code at the start of `bytes`, checked as
/// [`decode_ordinal`] checks it but without working out the value: the
/// first byte alone gives the length, and only the longest codes can be
/// out of range, so only those are decoded.
pub(crate) fn ordinal_len(bytes: &[u8]) -> Result<usize, OrdPathError> {
    let &tag = bytes.first().ok_or(OrdPathError::Truncated)?;
    let len = match tag {
        0x40..=0xBF => return Ok(1),
        0xC0..=0xC6 => usize::from(tag - 0xC0) + 2,
        0x39..=0x3F => usize::from(0x40 - tag) + 1,
        // Eight following bytes: the only codes whose value can be
        // outside i64.
        0xC7 | 0x38 => return decode_ordinal(bytes).map(|(_, len)| len),
        _ => return Err(OrdPathError::BadTag(tag)),
    };
    if bytes.len() < len {
        return Err(OrdPathError::Truncated);
    }
    Ok(len)
}

/// Checks that `bytes` are a whole label.
pub(crate) fn check(bytes: &[u8]) -> Result<(), OrdPathError> {
    let mut at = 0;
    while at < bytes.len() {
        at += ordinal_len(&bytes[at..])?;
    }
    Ok(())
}

/// The start of each step of the checked label `bytes`, in order. A step
/// ends after an odd ordinal; trailing even ordinals, which no node label
/// has, count as one more, unfinished step. An ordinal is odd exactly when
/// the last byte of its code is: every code range starts at an even value
/// and the following bytes are big-endian.
fn steps(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        let start = at;
        while let Ok(len) = ordinal_len(&bytes[at..]) {
            at += len;
            if bytes[at - 1] & 1 == 1 {
                return Some(start);
            }
        }
        (at > start).then_some(start)
    })
}

/// The length of the parent's part of the label `bytes`, or `None` for
/// the document node's: see [`OrdPath::parent_len`]. `bytes` must be a
/// checked label.
pub(crate) fn parent_len(bytes: &[u8]) -> Option<usize> {
    steps(bytes).last()
}

/// Whether the checked label `bytes` ends at the end of a step: the
/// document node's label, or one whose last ordinal is odd.
fn whole(bytes: &[u8]) -> bool {
    bytes.last().is_none_or(|b| b & 1 == 1)
}

/// The carets of a new step between the steps `left` and `right` of two
/// siblings (`None` for no sibling on that side), as ordinal lists. Any
/// odd ordinal after the carets gives a step strictly between the two,
/// sorting after everything under `left` and before everything under
/// `right`: the carets differ from each neighbour within both their
/// lengths, in the right direction. `None` when the ordinals run out of
/// room, which needs ordinals near the ends of `i64`.
fn carets(left: Option<&[i64]>, right: Option<&[i64]>) -> Option<Vec<i64>> {
    fn tail(s: Option<&[i64]>) -> Option<&[i64]> {
        s.map(|s| &s[1..])
    }
    let even_after = |a: i64| a.checked_add(if a & 1 == 0 { 2 } else { 1 });
    let even_before = |b: i64| b.checked_sub(if b & 1 == 0 { 2 } else { 1 });
    let mut out = Vec::new();
    let (mut left, mut right) = (left, right);
    loop {
        let a = left.and_then(|l| l.first().copied());
        let b = right.and_then(|r| r.first().copied());
        match (a, b) {
            (None, None) => {
                out.push(2);
                return Some(out);
            }
            (Some(a), None) => match even_after(a) {
                Some(e) => {
                    out.push(e);
                    return Some(out);
                }
                // `a` is i64::MAX - 1 (even) or i64::MAX (odd, no room).
                None if a & 1 == 0 => {
                    out.push(a);
                    left = tail(left);
                }
                None => return None,
            },
            (None, Some(b)) => match even_before(b) {
                Some(e) => {
                    out.push(e);
                    return Some(out);
                }
                // `b` is i64::MIN, which is even.
                None => {
                    out.push(b);
                    right = tail(right);
                }
            },
            (Some(a), Some(b)) => {
                if let Some(e) = even_after(a).filter(|&e| e < b) {
                    out.push(e);
                    return Some(out);
                }
                if a == b {
                    // A shared caret: both go on below it.
                    out.push(a);
                    left = tail(left);
                    right = tail(right);
                } else if a > b {
                    return None;
                } else if a & 1 == 0 {
                    // b = a + 1 closes the right step: go on after
                    // the left one, under the caret `a`.
                    out.push(a);
                    left = tail(left);
                    right = None;
                } else {
                    // b = a + 1 is a caret of the right step: go on before
                    // the rest of it.
                    out.push(b);
                    left = None;
                    right = tail(right);
                }
            }
        }
        // A caret was taken from a side whose step had ended: the sides
        // were not two steps in order.
        if left.is_some_and(<[i64]>::is_empty) || right.is_some_and(<[i64]>::is_empty) {
            return None;
        }
    }
}

/// A node label: the ordinals from the document node down to the node,
/// stored in the byte encoding described in the module documentation.
///
/// [`Ord`] on labels is document order.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct OrdPath(Bytes);

/// Labels up to this many bytes are kept inline, without an allocation.
/// Most labels are a few one-byte ordinals, and reading a document makes
/// one label per node, so this saves an allocation and a free per node.
const INLINE: usize = 22;

/// The bytes of a label: inline when short, on the heap otherwise. Equal
/// bytes compare, order and hash the same whichever way they are kept.
#[derive(Clone)]
enum Bytes {
    Inline { len: u8, buf: [u8; INLINE] },
    Heap(Box<[u8]>),
}

impl Bytes {
    fn new(b: &[u8]) -> Self {
        if b.len() <= INLINE {
            let mut buf = [0u8; INLINE];
            buf[..b.len()].copy_from_slice(b);
            // `b.len()` is at most INLINE, so it fits in a byte.
            Self::Inline {
                len: b.len() as u8,
                buf,
            }
        } else {
            Self::Heap(b.into())
        }
    }

    /// `a` followed by `b`.
    fn joined(a: &[u8], b: &[u8]) -> Self {
        let len = a.len() + b.len();
        if len <= INLINE {
            let mut buf = [0u8; INLINE];
            buf[..a.len()].copy_from_slice(a);
            buf[a.len()..len].copy_from_slice(b);
            // `len` is at most INLINE, so it fits in a byte.
            Self::Inline {
                len: len as u8,
                buf,
            }
        } else {
            let mut v = Vec::with_capacity(len);
            v.extend_from_slice(a);
            v.extend_from_slice(b);
            Self::Heap(v.into_boxed_slice())
        }
    }

    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Inline { len, buf } => &buf[..usize::from(*len)],
            Self::Heap(b) => b,
        }
    }

    fn len(&self) -> usize {
        self.as_slice().len()
    }
}

impl Default for Bytes {
    fn default() -> Self {
        Self::new(&[])
    }
}

impl PartialEq for Bytes {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for Bytes {}

impl PartialOrd for Bytes {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Bytes {
    fn cmp(&self, other: &Self) -> Ordering {
        self.as_slice().cmp(other.as_slice())
    }
}

impl std::hash::Hash for Bytes {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}

impl std::ops::Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl OrdPath {
    /// The label of the document node: no ordinals.
    #[must_use]
    pub fn root() -> Self {
        Self(Bytes::default())
    }

    /// The label made of `ordinals`.
    #[must_use]
    pub fn from_ordinals(ordinals: &[i64]) -> Self {
        let mut out = Vec::with_capacity(ordinals.len());
        for &o in ordinals {
            encode_ordinal(o, &mut out);
        }
        Self(Bytes::new(&out))
    }

    /// Checks and wraps encoded bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, OrdPathError> {
        check(bytes)?;
        Ok(Self::from_checked(bytes))
    }

    /// Wraps bytes that [`check`] has passed.
    pub(crate) fn from_checked(bytes: &[u8]) -> Self {
        Self(Bytes::new(bytes))
    }

    /// The encoded bytes; their byte order is document order.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The ordinals, from the document node down.
    #[must_use]
    pub fn ordinals(&self) -> Vec<i64> {
        let mut out = Vec::new();
        let mut at = 0;
        // The bytes were checked when the label was made.
        while let Ok((v, len)) = decode_ordinal(&self.0[at..]) {
            out.push(v);
            at += len;
        }
        out
    }

    /// The number of steps, which is the node's depth: 0 for the document
    /// node, 1 for its children.
    #[must_use]
    pub fn depth(&self) -> usize {
        steps(&self.0).count()
    }

    /// The label with `ordinal` appended: the child with that ordinal when
    /// it is odd, a caret otherwise.
    #[must_use]
    pub fn child(&self, ordinal: i64) -> Self {
        // Built in place, without a temporary vector: loading a document
        // makes one label per node.
        let mut code = [0u8; MAX_CODE];
        let n = encode_into(ordinal, &mut code);
        Self(Bytes::joined(&self.0, &code[..n]))
    }

    /// The parent's label, or `None` for the document node.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        self.parent_len()
            .map(|start| Self(Bytes::new(&self.0[..start])))
    }

    /// The length in bytes of the parent's label, or `None` for the
    /// document node: the parent's label is `self.as_bytes()[..n]`.
    #[must_use]
    pub fn parent_len(&self) -> Option<usize> {
        parent_len(&self.0)
    }

    /// Whether `self` is a proper ancestor of `other`. For node labels,
    /// which end at the end of a step, that is a byte prefix.
    #[must_use]
    pub fn is_ancestor_of(&self, other: &Self) -> bool {
        other.0.len() > self.0.len() && other.0.starts_with(&self.0[..]) && whole(&self.0)
    }

    /// Whether `self` is the parent of `other`.
    #[must_use]
    pub fn is_parent_of(&self, other: &Self) -> bool {
        self.is_ancestor_of(other) && other.parent_len() == Some(self.0.len())
    }

    /// Labels for `count` new children of `self`, in order, between the
    /// children `left` and `right` (`None` for no child on that side): each
    /// sorts after `left` and everything under it, and before `right`.
    /// Each label's last step is carets closed by the odd ordinal
    /// `2 * stamp + 1`, so labels made with different stamps never meet.
    ///
    /// `None` when `left` or `right` is not a child of `self`, `left` is
    /// not before `right`, or the ordinals run out of room.
    #[must_use]
    pub fn between(
        &self,
        left: Option<&Self>,
        right: Option<&Self>,
        stamp: u64,
        count: usize,
    ) -> Option<Vec<Self>> {
        let local = |l: Option<&Self>| -> Option<Option<Vec<i64>>> {
            match l {
                None => Some(None),
                Some(l) if self.is_parent_of(l) => {
                    let mut ords = Vec::new();
                    let mut at = self.0.len();
                    while let Ok((v, len)) = decode_ordinal(&l.0[at..]) {
                        ords.push(v);
                        at += len;
                    }
                    Some(Some(ords))
                }
                Some(_) => None,
            }
        };
        let (left, right) = (local(left)?, local(right)?);
        if let (Some(l), Some(r)) = (&left, &right)
            && l >= r
        {
            return None;
        }
        let last = i64::try_from(stamp).ok()?.checked_mul(2)?.checked_add(1)?;
        let carets = carets(left.as_deref(), right.as_deref())?;
        let mut prefix = self.0.to_vec();
        for c in carets {
            encode_ordinal(c, &mut prefix);
        }
        if count == 1 {
            encode_ordinal(last, &mut prefix);
            return Some(vec![Self(Bytes::new(&prefix))]);
        }
        // Several new siblings share the carets and take one more caret
        // each, 2, 4, 6, ..., so they stay in order.
        (1..=count)
            .map(|i| {
                let mut out = prefix.clone();
                encode_ordinal(i64::try_from(i).ok()?.checked_mul(2)?, &mut out);
                encode_ordinal(last, &mut out);
                Some(Self(Bytes::new(&out)))
            })
            .collect()
    }

    /// Compares in document order (the same as [`Ord`]).
    #[must_use]
    pub fn document_order(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl fmt::Debug for OrdPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OrdPath({self})")
    }
}

impl fmt::Display for OrdPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ords = self.ordinals();
        if ords.is_empty() {
            return f.write_str("/");
        }
        for (i, o) in ords.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            write!(f, "{o}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use proptest::prelude::*;

    fn code(v: i64) -> Vec<u8> {
        let mut out = Vec::new();
        encode_ordinal(v, &mut out);
        out
    }

    #[test]
    fn long_and_short_labels_compare_by_bytes() {
        // Labels on both sides of the inline limit order, compare and
        // hash by their bytes alone.
        let short = OrdPath::from_ordinals(&[1; INLINE]);
        let long = OrdPath::from_ordinals(&[1; INLINE + 1]);
        assert!(matches!(short.0, Bytes::Inline { .. }));
        assert!(matches!(long.0, Bytes::Heap(_)));
        assert!(short < long && short.is_parent_of(&long));
        assert_eq!(long.parent(), Some(short.clone()));
        assert_eq!(long.parent_len(), Some(short.as_bytes().len()));
        assert_eq!(OrdPath::root().parent_len(), None);
        let again = OrdPath::from_bytes(long.as_bytes()).unwrap();
        assert_eq!(again, long);
        let hash = |l: &OrdPath| {
            use std::hash::{BuildHasher, BuildHasherDefault};
            BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(l)
        };
        assert_eq!(hash(&again), hash(&long));
        let big = OrdPath::from_ordinals(&[1_000_000_001; 5]);
        assert_eq!(big.child(3).parent(), Some(big.clone()));
    }

    #[test]
    fn small_ordinals_take_one_byte() {
        for v in -64..64 {
            assert_eq!(code(v).len(), 1, "{v}");
        }
        assert_eq!(code(64), vec![0xC0, 0]);
        assert_eq!(code(64 + 255), vec![0xC0, 0xFF]);
        assert_eq!(code(64 + 256), vec![0xC1, 0, 0]);
        assert_eq!(code(-65), vec![0x3F, 0xFF]);
    }

    #[test]
    fn extremes_round_trip() {
        for v in [i64::MIN, i64::MIN + 1, -1, 0, i64::MAX - 1, i64::MAX] {
            let c = code(v);
            assert_eq!(decode_ordinal(&c).unwrap(), (v, c.len()));
        }
    }

    #[test]
    fn labels_print_and_relate() {
        let a = OrdPath::from_ordinals(&[1, 3]);
        let b = a.child(5);
        assert_eq!(b.to_string(), "1.3.5");
        assert_eq!(b.parent(), Some(a.clone()));
        assert!(a.is_parent_of(&b));
        assert!(OrdPath::root().is_ancestor_of(&b));
        assert!(!OrdPath::root().is_parent_of(&b));
        assert_eq!(OrdPath::root().parent(), None);
        assert!(a < b);
        assert!(b < OrdPath::from_ordinals(&[1, 5]));
    }

    #[test]
    fn bad_bytes_are_rejected() {
        assert_eq!(
            OrdPath::from_bytes(&[0xFF]),
            Err(OrdPathError::BadTag(0xFF))
        );
        assert_eq!(
            OrdPath::from_bytes(&[0xC1, 0]),
            Err(OrdPathError::Truncated)
        );
        assert!(OrdPath::from_bytes(&[0x81, 0x3F, 0xFF]).is_ok());
    }

    #[test]
    fn ordinal_lengths_agree_with_decoding_for_every_first_byte() {
        for tag in 0..=255u8 {
            for fill in [0x00, 0x7F, 0x80, 0xFF] {
                let mut b = vec![tag];
                b.extend([fill; 8]);
                for cut in 0..=b.len() {
                    let b = &b[..cut];
                    let decoded = decode_ordinal(b).map(|(_, len)| len);
                    assert_eq!(ordinal_len(b), decoded, "{b:02x?}");
                }
            }
        }
    }

    proptest! {
        #[test]
        fn child_appends_the_ordinal(
            path in proptest::collection::vec(any::<i64>(), 0..12),
            o: i64,
        ) {
            let parent = OrdPath::from_ordinals(&path);
            let mut all = path.clone();
            all.push(o);
            let child = parent.child(o);
            let expected = OrdPath::from_ordinals(&all);
            prop_assert_eq!(child.as_bytes(), expected.as_bytes());
            prop_assert_eq!(child.ordinals(), all);
        }

        #[test]
        fn ordinal_order_is_byte_order(a: i64, b: i64) {
            prop_assert_eq!(a.cmp(&b), code(a).cmp(&code(b)));
            prop_assert_eq!(decode_ordinal(&code(a)).unwrap().0, a);
        }

        #[test]
        fn label_order_is_ordinal_order(
            a in proptest::collection::vec(any::<i64>(), 0..6),
            b in proptest::collection::vec(any::<i64>(), 0..6),
        ) {
            let la = OrdPath::from_ordinals(&a);
            let lb = OrdPath::from_ordinals(&b);
            prop_assert_eq!(a.cmp(&b), la.cmp(&lb));
            prop_assert_eq!(la.ordinals(), a);
        }

        #[test]
        fn ordinal_lengths_agree_with_decoding(bytes in proptest::collection::vec(any::<u8>(), 0..12)) {
            prop_assert_eq!(ordinal_len(&bytes), decode_ordinal(&bytes).map(|(_, len)| len));
        }

        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..32)) {
            if let Ok(l) = OrdPath::from_bytes(&bytes) {
                let ords = l.ordinals();
                prop_assert_eq!(&OrdPath::from_ordinals(&ords), &l);
                let steps = steps_of(&ords);
                prop_assert_eq!(l.depth(), steps.len());
                let parent = steps
                    .split_last()
                    .map(|(_, p)| OrdPath::from_ordinals(&p.concat()));
                prop_assert_eq!(l.parent(), parent.clone());
                prop_assert_eq!(parent.is_some_and(|p| p.is_parent_of(&l)), !ords.is_empty());
            }
        }

        #[test]
        fn inserted_labels_stay_in_order(
            start in 0usize..4,
            inserts in proptest::collection::vec((any::<usize>(), 1usize..4), 0..40),
        ) {
            let parent = OrdPath::from_ordinals(&[3]);
            let mut kids: Vec<OrdPath> = (0..start).map(|i| parent.child(2 * i as i64 + 1)).collect();
            let mut seen: std::collections::HashSet<OrdPath> = kids.iter().cloned().collect();
            // Each insert is a new version, with a stamp of its own.
            for (stamp, (at, count)) in inserts.into_iter().enumerate() {
                let stamp = stamp as u64 * 37;
                let at = at % (kids.len() + 1);
                let left = at.checked_sub(1).map(|i| &kids[i]);
                let new = parent.between(left, kids.get(at), stamp, count).unwrap();
                prop_assert_eq!(new.len(), count);
                for n in &new {
                    prop_assert!(parent.is_parent_of(n), "{} under {}", n, parent);
                    prop_assert_eq!(n.depth(), 2);
                    prop_assert_eq!(n.ordinals().last().copied(), Some(2 * stamp as i64 + 1));
                    // A grandchild of the new node stays below the next sibling.
                    let deep = n.child(1).child(1);
                    if let Some(r) = kids.get(at) {
                        prop_assert!(&deep < r);
                    }
                    if let Some(l) = left {
                        prop_assert!(n > &l.child(1).child(1));
                    }
                }
                kids.splice(at..at, new);
                for w in kids.windows(2) {
                    prop_assert!(w[0] < w[1], "{} !< {}", w[0], w[1]);
                }
                // Labels with distinct stamps never meet; within one batch
                // they differ. Deleted labels are kept in `seen`.
                for n in &kids[at..at + count] {
                    prop_assert!(seen.insert(n.clone()), "{} reused", n);
                }
                if kids.len() > 6 {
                    kids.remove(at % kids.len());
                }
            }
        }
    }

    /// The steps of an ordinal list: each up to and including an odd one,
    /// plus any trailing even ordinals as a last step.
    fn steps_of(ords: &[i64]) -> Vec<Vec<i64>> {
        let mut out = Vec::new();
        let mut cur = Vec::new();
        for &o in ords {
            cur.push(o);
            if o & 1 == 1 {
                out.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    #[test]
    fn carets_make_one_step() {
        let p = OrdPath::from_ordinals(&[5]);
        let (a, b) = (p.child(1), p.child(3));
        let n = p.between(Some(&a), Some(&b), 3, 1).unwrap().remove(0);
        assert_eq!(n.to_string(), "5.2.7");
        assert_eq!(n.parent(), Some(p.clone()));
        assert_eq!(n.depth(), 2);
        assert!(p.is_parent_of(&n) && a < n && n < b);
        // Before the first child, after the last, and into no children.
        let first = p.between(None, Some(&a), 3, 1).unwrap().remove(0);
        assert_eq!(first.to_string(), "5.0.7");
        let last = p.between(Some(&b), None, 3, 1).unwrap().remove(0);
        assert_eq!(last.to_string(), "5.4.7");
        let only = p.between(None, None, 0, 2).unwrap();
        assert_eq!(only[0].to_string(), "5.2.2.1");
        assert_eq!(only[1].to_string(), "5.2.4.1");
        // Between a node and a careted neighbour right after it.
        let squeezed = p.between(Some(&a), Some(&n), 4, 1).unwrap().remove(0);
        assert!(a < squeezed && squeezed < n && p.is_parent_of(&squeezed));
        // A caret alone is not a node label: it has no children.
        assert!(!p.child(2).is_parent_of(&p.child(2).child(7)));
        // Wrong order or a non-child neighbour.
        assert_eq!(p.between(Some(&b), Some(&a), 1, 1), None);
        assert_eq!(p.between(Some(&n.child(1)), None, 1, 1), None);
        assert_eq!(p.between(None, None, u64::MAX, 1), None);
    }
}
