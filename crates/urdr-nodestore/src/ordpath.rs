//! ORDPATH node labels (P1-11).
//!
//! A label names one node for the node's whole life (invariant 6). It is the
//! path of ordinals from the document node down to the node: the document
//! node is the empty label, its children are `1`, `3`, `5`, ..., their
//! children `1.1`, `1.3`, and so on. Ordinals given at load time are odd;
//! the even numbers between them are kept free for *careting*, which lets a
//! later insert land between two siblings without renaming either.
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

/// Appends the code for `v` to `out`.
pub fn encode_ordinal(v: i64, out: &mut Vec<u8>) {
    let v = i128::from(v);
    if (0..64).contains(&v) {
        out.push(0x80 + v as u8);
        return;
    }
    if (-64..0).contains(&v) {
        out.push((0x80 + v) as u8);
        return;
    }
    for k in 1..=8u32 {
        let width = 1i128 << (8 * k);
        let before = span_before(k);
        let payload = if v >= 64 {
            let p = v - 64 - before;
            if p >= width {
                continue;
            }
            out.push(0xC0 + (k as u8 - 1));
            p
        } else {
            // Class k covers [-(64 + before + width), -(64 + before)).
            let low = -(64 + before + width);
            if v < low {
                continue;
            }
            out.push(0x40 - k as u8);
            v - low
        };
        let bytes = (payload as u64).to_be_bytes();
        out.extend_from_slice(&bytes[8 - k as usize..]);
        return;
    }
    // Every i64 fits in eight following bytes, so the loop always returns.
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
fn ordinal_len(bytes: &[u8]) -> Result<usize, OrdPathError> {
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

/// The length of the parent's part of the label `bytes`, or `None` for
/// the document node's: see [`OrdPath::parent_len`]. `bytes` must be a
/// checked label.
pub(crate) fn parent_len(bytes: &[u8]) -> Option<usize> {
    let mut at = 0;
    let mut last = None;
    while let Ok(len) = ordinal_len(&bytes[at..]) {
        last = Some(at);
        at += len;
    }
    last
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

    /// The number of ordinals: 0 for the document node.
    #[must_use]
    pub fn depth(&self) -> usize {
        let mut at = 0;
        let mut n = 0;
        while let Ok(len) = ordinal_len(&self.0[at..]) {
            at += len;
            n += 1;
        }
        n
    }

    /// The label of the child with ordinal `ordinal`.
    #[must_use]
    pub fn child(&self, ordinal: i64) -> Self {
        let mut out = self.0.to_vec();
        encode_ordinal(ordinal, &mut out);
        Self(Bytes::new(&out))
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

    /// Whether `self` is a proper ancestor of `other`.
    #[must_use]
    pub fn is_ancestor_of(&self, other: &Self) -> bool {
        other.0.len() > self.0.len() && other.0.starts_with(&self.0[..])
    }

    /// Whether `self` is the parent of `other`.
    #[must_use]
    pub fn is_parent_of(&self, other: &Self) -> bool {
        self.is_ancestor_of(other)
            && ordinal_len(&other.0[self.0.len()..])
                .is_ok_and(|l| self.0.len() + l == other.0.len())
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
        let big = OrdPath::from_ordinals(&[1_000_000_000; 5]);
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
                prop_assert_eq!(l.depth(), ords.len());
                let parent = ords.split_last().map(|(_, p)| OrdPath::from_ordinals(p));
                prop_assert_eq!(l.parent(), parent.clone());
                prop_assert_eq!(parent.is_some_and(|p| p.is_parent_of(&l)), !ords.is_empty());
            }
        }
    }
}
