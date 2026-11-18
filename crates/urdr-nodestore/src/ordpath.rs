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

/// A node label: the ordinals from the document node down to the node,
/// stored in the byte encoding described in the module documentation.
///
/// [`Ord`] on labels is document order.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct OrdPath(Vec<u8>);

impl OrdPath {
    /// The label of the document node: no ordinals.
    #[must_use]
    pub fn root() -> Self {
        Self(Vec::new())
    }

    /// The label made of `ordinals`.
    #[must_use]
    pub fn from_ordinals(ordinals: &[i64]) -> Self {
        let mut out = Vec::with_capacity(ordinals.len());
        for &o in ordinals {
            encode_ordinal(o, &mut out);
        }
        Self(out)
    }

    /// Checks and wraps encoded bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, OrdPathError> {
        let mut at = 0;
        while at < bytes.len() {
            let (_, len) = decode_ordinal(&bytes[at..])?;
            at += len;
        }
        Ok(Self(bytes.to_vec()))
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
        self.ordinals().len()
    }

    /// The label of the child with ordinal `ordinal`.
    #[must_use]
    pub fn child(&self, ordinal: i64) -> Self {
        let mut out = self.0.clone();
        encode_ordinal(ordinal, &mut out);
        Self(out)
    }

    /// The parent's label, or `None` for the document node.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        let mut at = 0;
        let mut last = None;
        while let Ok((_, len)) = decode_ordinal(&self.0[at..]) {
            last = Some(at);
            at += len;
        }
        last.map(|start| Self(self.0[..start].to_vec()))
    }

    /// Whether `self` is a proper ancestor of `other`.
    #[must_use]
    pub fn is_ancestor_of(&self, other: &Self) -> bool {
        other.0.len() > self.0.len() && other.0.starts_with(&self.0)
    }

    /// Whether `self` is the parent of `other`.
    #[must_use]
    pub fn is_parent_of(&self, other: &Self) -> bool {
        self.is_ancestor_of(other)
            && decode_ordinal(&other.0[self.0.len()..])
                .is_ok_and(|(_, l)| self.0.len() + l == other.0.len())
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
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..32)) {
            if let Ok(l) = OrdPath::from_bytes(&bytes) {
                prop_assert_eq!(OrdPath::from_ordinals(&l.ordinals()), l);
            }
        }
    }
}
