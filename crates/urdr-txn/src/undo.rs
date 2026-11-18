//! Undo records: the older version of a record, kept behind the newest.

use urdr_storage_api::PageId;

use crate::error::{Result, corrupt};

/// The older version was a deletion marker.
pub(crate) const FLAG_TOMBSTONE: u8 = 1;
/// There was no older version: the change inserted the key.
pub(crate) const FLAG_ABSENT: u8 = 2;

/// A pointer to an undo record: page ID in the high 48 bits, byte offset in
/// the low 16. Zero means "none" (page 0 is the file header).
pub(crate) fn ptr_of(page: PageId, offset: usize) -> u64 {
    (page.0 << 16) | offset as u64
}

pub(crate) fn split_ptr(ptr: u64) -> (PageId, usize) {
    (PageId(ptr >> 16), (ptr & 0xFFFF) as usize)
}

/// One undo record.
///
/// Layout: `by_txn` (8), `old_writer` (8), `prev` (8), flags (1), tree root
/// page (8), key length (2), key, value. All little-endian.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UndoRecord {
    /// The transaction whose change this record undoes.
    pub(crate) by_txn: u64,
    /// The transaction that wrote the older version.
    pub(crate) old_writer: u64,
    /// The undo record of the version before the older one, or 0.
    pub(crate) prev: u64,
    pub(crate) flags: u8,
    /// Root page of the B+tree that holds the record.
    pub(crate) tree: u64,
    pub(crate) key: Vec<u8>,
    /// The older version's value.
    pub(crate) value: Vec<u8>,
}

const FIXED: usize = 8 + 8 + 8 + 1 + 8 + 2;

impl UndoRecord {
    pub(crate) fn absent(&self) -> bool {
        self.flags & FLAG_ABSENT != 0
    }

    pub(crate) fn tombstone(&self) -> bool {
        self.flags & FLAG_TOMBSTONE != 0
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(FIXED + self.key.len() + self.value.len());
        out.extend_from_slice(&self.by_txn.to_le_bytes());
        out.extend_from_slice(&self.old_writer.to_le_bytes());
        out.extend_from_slice(&self.prev.to_le_bytes());
        out.push(self.flags);
        out.extend_from_slice(&self.tree.to_le_bytes());
        out.extend_from_slice(&(self.key.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.key);
        out.extend_from_slice(&self.value);
        out
    }

    pub(crate) fn decode(b: &[u8]) -> Result<Self> {
        if b.len() < FIXED {
            return Err(corrupt("short undo record"));
        }
        let u = |at: usize| crate::pages::u64_at(b, at);
        let key_len = usize::from(crate::pages::u16_at(b, 33));
        let key = b
            .get(FIXED..FIXED + key_len)
            .ok_or_else(|| corrupt("undo record key runs past its end"))?
            .to_vec();
        Ok(Self {
            by_txn: u(0),
            old_writer: u(8),
            prev: u(16),
            flags: b[24],
            tree: u(25),
            key,
            value: b[FIXED + key_len..].to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn records_round_trip() {
        let r = UndoRecord {
            by_txn: 40,
            old_writer: 17,
            prev: ptr_of(PageId(9), 48),
            flags: FLAG_TOMBSTONE,
            tree: 5,
            key: b"key".to_vec(),
            value: b"value".to_vec(),
        };
        assert_eq!(UndoRecord::decode(&r.encode()).unwrap(), r);
        assert_eq!(split_ptr(ptr_of(PageId(9), 48)), (PageId(9), 48));
        assert!(UndoRecord::decode(&[0; 10]).is_err());
    }
}
