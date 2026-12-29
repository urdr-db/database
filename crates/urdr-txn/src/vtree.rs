//! Versioned B+trees: every record carries the transaction that wrote it
//! and a pointer to the undo record of its older version.

use urdr_bufmgr::btree::BTree;
use urdr_io::Fs;
use urdr_storage_page::node::MAX_ENTRY;

use crate::db::Database;
use crate::error::{Result, TxnError, corrupt};
use crate::pages::{STATUS_ABORTED, STATUS_NONE, u64_at};
use crate::txn::{Snapshot, Txn};
use crate::undo::{FLAG_ABSENT, FLAG_TOMBSTONE, UndoRecord};

/// Fewest keys a [`VTree::prefetch`] reads ahead for: below this, reading
/// the pages as the writes need them costs about as much.
const PREFETCH_MIN_KEYS: usize = 8;

/// Most records a [`VTree::put_sorted`] reads, logs undo for and writes
/// at a time, so that the copies it holds and the log it keeps in memory
/// stay small.
const SORTED_CHUNK: usize = 1024;

/// Bytes of version header in front of a stored value, at most. A settled
/// record has a 1-byte header instead (decision 78).
pub const VERSION_HEADER: usize = 17;

/// The writer of a *settled* record: one every snapshot sees and no
/// snapshot needs an older version of. Transaction IDs start at 16, so no
/// transaction has this ID; its commit timestamp is
/// [`SETTLED_TS`](crate::db::SETTLED_TS), before every snapshot.
pub(crate) const SETTLED: u64 = 0;

/// Header flag of a settled record: the header is this one byte, and the
/// value follows.
pub(crate) const FLAG_SETTLED: u8 = 0x80;

/// The newest version of a record, as stored in place: flags (1), writer
/// (8), undo pointer (8), value; or, for a settled record (writer
/// [`SETTLED`], no older version, not a deletion), the flag byte
/// [`FLAG_SETTLED`] and the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    pub(crate) tombstone: bool,
    pub(crate) writer: u64,
    pub(crate) undo: u64,
    pub(crate) value: Vec<u8>,
}

impl Version {
    pub(crate) fn encode(&self) -> Vec<u8> {
        if self.writer == SETTLED && self.undo == 0 && !self.tombstone {
            let mut out = Vec::with_capacity(1 + self.value.len());
            out.push(FLAG_SETTLED);
            out.extend_from_slice(&self.value);
            return out;
        }
        let mut out = Vec::with_capacity(VERSION_HEADER + self.value.len());
        out.push(if self.tombstone { FLAG_TOMBSTONE } else { 0 });
        out.extend_from_slice(&self.writer.to_le_bytes());
        out.extend_from_slice(&self.undo.to_le_bytes());
        out.extend_from_slice(&self.value);
        out
    }

    /// [`decode`](Self::decode), reusing `b` for the value.
    pub(crate) fn decode_owned(mut b: Vec<u8>) -> Result<Self> {
        let header = if b.first() == Some(&FLAG_SETTLED) {
            1
        } else {
            VERSION_HEADER
        };
        let head = Self::decode(&b[..header.min(b.len())])?;
        b.drain(..header);
        Ok(Self { value: b, ..head })
    }

    /// The writer of the stored record `b`, or `None` for a settled one.
    pub(crate) fn writer_of(b: &[u8]) -> Result<Option<u64>> {
        if b.first() == Some(&FLAG_SETTLED) {
            return Ok(None);
        }
        Self::decode(&b[..VERSION_HEADER.min(b.len())]).map(|v| Some(v.writer))
    }

    /// The stored record `b`, which is not settled yet, as a settled one:
    /// the same value without its history. `None` if it is a deletion.
    pub(crate) fn settle(mut b: Vec<u8>) -> Option<Vec<u8>> {
        if b.first().is_none_or(|f| f & FLAG_TOMBSTONE != 0) {
            return None;
        }
        b.drain(..VERSION_HEADER - 1);
        b[0] = FLAG_SETTLED;
        Some(b)
    }

    pub(crate) fn decode(b: &[u8]) -> Result<Self> {
        if b.first() == Some(&FLAG_SETTLED) {
            return Ok(Self {
                tombstone: false,
                writer: SETTLED,
                undo: 0,
                value: b[1..].to_vec(),
            });
        }
        if b.len() < VERSION_HEADER || b[0] & !FLAG_TOMBSTONE != 0 {
            return Err(corrupt("record has no valid version header"));
        }
        Ok(Self {
            tombstone: b[0] & FLAG_TOMBSTONE != 0,
            writer: u64_at(b, 1),
            undo: u64_at(b, 9),
            value: b[VERSION_HEADER..].to_vec(),
        })
    }
}

/// A B+tree whose records are versioned for MVCC.
///
/// Reads take a [`Snapshot`] and see the newest version committed before
/// it (plus the reader's own changes). Writes take a [`Txn`]; the older
/// version moves to an undo record and the new one replaces it in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VTree {
    tree: BTree,
}

impl VTree {
    /// The versioned tree over `tree`.
    pub fn new(tree: BTree) -> Self {
        Self { tree }
    }

    /// The versioned tree stored under `name`, created on first use.
    pub async fn named<F: Fs + Clone>(db: &Database<F>, name: &str) -> Result<Self> {
        let tree = db.named_tree(name).await?;
        db.mark_versioned(name).await?;
        Ok(Self::new(tree))
    }

    /// The underlying B+tree.
    pub fn tree(&self) -> BTree {
        self.tree
    }

    /// The largest value that fits with a key of `key_len` bytes.
    pub fn max_value(key_len: usize) -> usize {
        MAX_ENTRY.saturating_sub(key_len + VERSION_HEADER)
    }

    /// Reads into memory, a few pages at once, the pages that writing or
    /// reading `keys` next would wait for one after another
    /// (`BTree::prefetch`). Worth it before many writes to keys spread
    /// over a large tree, such as a document's index entries; only a hint,
    /// which changes nothing and takes no lock.
    pub async fn prefetch<F: Fs + Clone>(&self, db: &Database<F>, keys: &[&[u8]]) -> Result<()> {
        if keys.len() < PREFETCH_MIN_KEYS {
            return Ok(());
        }
        self.tree.prefetch(db.trees(), keys).await?;
        Ok(())
    }

    /// The value of `key` as `snapshot` sees it.
    pub async fn get<F: Fs + Clone>(
        &self,
        db: &Database<F>,
        snapshot: &Snapshot,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        let Some(raw) = self.tree.get(db.trees(), key).await? else {
            return Ok(None);
        };
        resolve(db, snapshot, Version::decode(&raw)?).await
    }

    /// Every record with a key in `from..to` (to the end when `to` is
    /// `None`) as `snapshot` sees it, in key order.
    pub async fn range<F: Fs + Clone>(
        &self,
        db: &Database<F>,
        snapshot: &Snapshot,
        from: &[u8],
        to: Option<&[u8]>,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut raw = Vec::new();
        let mut bad = None;
        self.tree
            .scan_owned(db.trees(), from, to, |k, v| {
                match Version::decode_owned(v) {
                    Ok(v) => {
                        raw.push((k, v));
                        true
                    }
                    Err(e) => {
                        bad = Some(e);
                        false
                    }
                }
            })
            .await?;
        if let Some(e) = bad {
            return Err(e);
        }
        let mut out = Vec::with_capacity(raw.len());
        for (k, v) in raw {
            if let Some(v) = resolve(db, snapshot, v).await? {
                out.push((k, v));
            }
        }
        Ok(out)
    }

    /// The first `limit` records with a key in `from..to` (to the end when
    /// `to` is `None`) as `snapshot` sees them, in key order. Reads only as
    /// far as it needs to.
    pub async fn range_limit<F: Fs + Clone>(
        &self,
        db: &Database<F>,
        snapshot: &Snapshot,
        from: &[u8],
        to: Option<&[u8]>,
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut out = Vec::new();
        let mut start = from.to_vec();
        while out.len() < limit {
            // Read a batch, then resolve it; invisible records make the
            // next batch necessary.
            let batch = ((limit - out.len()) * 2).clamp(16, 1024);
            let mut raw = Vec::new();
            self.tree
                .scan_owned(db.trees(), &start, to, |k, v| {
                    raw.push((k, v));
                    raw.len() < batch
                })
                .await?;
            let done = raw.len() < batch;
            for (k, v) in raw {
                start.clear();
                start.extend_from_slice(&k);
                start.push(0);
                if let Some(v) = resolve(db, snapshot, Version::decode_owned(v)?).await? {
                    out.push((k, v));
                    if out.len() == limit {
                        break;
                    }
                }
            }
            if done {
                break;
            }
        }
        Ok(out)
    }

    /// The record with the greatest key before `key` and at or after
    /// `from`, as `snapshot` sees it, if there is one.
    pub async fn before<F: Fs + Clone>(
        &self,
        db: &Database<F>,
        snapshot: &Snapshot,
        from: &[u8],
        key: &[u8],
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        let mut at = key.to_vec();
        while let Some((k, v)) = self.tree.before(db.trees(), &at).await? {
            if k.as_slice() < from {
                break;
            }
            if let Some(v) = resolve(db, snapshot, Version::decode_owned(v)?).await? {
                return Ok(Some((k, v)));
            }
            at = k;
        }
        Ok(None)
    }

    /// Every record whose key starts with `prefix`, in key order.
    pub async fn prefix<F: Fs + Clone>(
        &self,
        db: &Database<F>,
        snapshot: &Snapshot,
        prefix: &[u8],
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let end = prefix_end(prefix);
        self.range(db, snapshot, prefix, end.as_deref()).await
    }

    /// Stores `value` under `key` in `txn`.
    pub async fn put<F: Fs + Clone>(&self, txn: &Txn<F>, key: &[u8], value: &[u8]) -> Result<()> {
        if key.len() + VERSION_HEADER + value.len() > MAX_ENTRY {
            return Err(TxnError::TooLarge {
                len: key.len() + value.len(),
                max: MAX_ENTRY - VERSION_HEADER,
            });
        }
        self.write(txn, key, Some(value)).await.map(|_| ())
    }

    /// Stores each value under its key in `txn`, as [`put`](Self::put)
    /// does for each in turn. The keys must be in ascending order and
    /// distinct. The older versions are read one leaf at a time, the undo
    /// records appended a page at a time, all before any record changes,
    /// and the new versions written one leaf at a time
    /// ([`BTree::put_sorted`]).
    ///
    /// On an error, some of the records may have been written, as when one
    /// of a run of `put`s fails.
    pub async fn put_sorted<F: Fs + Clone>(
        &self,
        txn: &Txn<F>,
        items: &[(&[u8], &[u8])],
    ) -> Result<()> {
        for (i, (key, value)) in items.iter().enumerate() {
            if key.len() + VERSION_HEADER + value.len() > MAX_ENTRY {
                return Err(TxnError::TooLarge {
                    len: key.len() + value.len(),
                    max: MAX_ENTRY - VERSION_HEADER,
                });
            }
            if i > 0 && items[i - 1].0 >= *key {
                return Err(corrupt("keys of a sorted put are out of order"));
            }
        }
        for chunk in items.chunks(SORTED_CHUNK) {
            self.put_chunk(txn, chunk).await?;
        }
        Ok(())
    }

    /// [`put_sorted`](Self::put_sorted) of up to [`SORTED_CHUNK`] checked
    /// items.
    async fn put_chunk<F: Fs + Clone>(&self, txn: &Txn<F>, items: &[(&[u8], &[u8])]) -> Result<()> {
        let db = txn.database();
        let me = txn.id();
        let tree = self.tree.root().0;
        for (key, _) in items {
            txn.lock(tree, key)?;
        }
        let trees = db.trees();
        let keys: Vec<&[u8]> = items.iter().map(|(k, _)| *k).collect();
        let current = self.tree.get_sorted(trees, &keys).await?;
        // The undo pointer of each record's new version: one of this
        // transaction's own (`Ok`), or one to append (`Err`, an index into
        // `recs`).
        let mut undo: Vec<std::result::Result<u64, usize>> = Vec::with_capacity(items.len());
        let mut recs = Vec::new();
        for ((key, _), raw) in items.iter().zip(current) {
            let rec = match raw {
                None => UndoRecord {
                    by_txn: me,
                    old_writer: 0,
                    prev: 0,
                    flags: FLAG_ABSENT,
                    tree,
                    key: key.to_vec(),
                    value: Vec::new(),
                },
                Some(raw) => {
                    let v = Version::decode(&raw)?;
                    if v.writer == me {
                        undo.push(Ok(v.undo));
                        continue;
                    }
                    let o = db.outcome(v.writer).await?;
                    if o == STATUS_NONE || o == STATUS_ABORTED || o > txn.snapshot().ts() {
                        return Err(TxnError::WriteConflict);
                    }
                    UndoRecord {
                        by_txn: me,
                        old_writer: v.writer,
                        prev: v.undo,
                        flags: if v.tombstone { FLAG_TOMBSTONE } else { 0 },
                        tree,
                        key: key.to_vec(),
                        value: v.value,
                    }
                }
            };
            undo.push(Err(recs.len()));
            recs.push(rec);
        }
        let ptrs = db.append_undos(&recs).await?;
        for &ptr in &ptrs {
            txn.record_undo(ptr);
        }
        db.bound_log().await?;
        let encoded: Vec<Vec<u8>> = items
            .iter()
            .zip(&undo)
            .map(|((_, value), u)| {
                Version {
                    tombstone: false,
                    writer: me,
                    undo: match *u {
                        Ok(p) => p,
                        Err(i) => ptrs[i],
                    },
                    value: value.to_vec(),
                }
                .encode()
            })
            .collect();
        let puts: Vec<(&[u8], &[u8])> = items
            .iter()
            .zip(&encoded)
            .map(|((k, _), v)| (*k, v.as_slice()))
            .collect();
        self.tree.put_sorted(trees, &puts).await?;
        db.bound_log().await?;
        Ok(())
    }

    /// Deletes `key` in `txn`; returns whether the transaction saw it.
    pub async fn delete<F: Fs + Clone>(&self, txn: &Txn<F>, key: &[u8]) -> Result<bool> {
        self.write(txn, key, None).await
    }

    async fn write<F: Fs + Clone>(
        &self,
        txn: &Txn<F>,
        key: &[u8],
        value: Option<&[u8]>,
    ) -> Result<bool> {
        let db = txn.database();
        let me = txn.id();
        txn.lock(self.tree.root().0, key)?;
        let trees = db.trees();
        let current = match self.tree.get(trees, key).await? {
            Some(raw) => Some(Version::decode(&raw)?),
            None => None,
        };
        let existed = match &current {
            Some(v) if v.writer == me => !v.tombstone,
            Some(v) => {
                let o = db.outcome(v.writer).await?;
                if o == STATUS_NONE || o == STATUS_ABORTED || o > txn.snapshot().ts() {
                    // Running elsewhere, left by a failed rollback, or
                    // committed after this transaction's snapshot.
                    return Err(TxnError::WriteConflict);
                }
                !v.tombstone
            }
            None => false,
        };
        if value.is_none() && !existed {
            return Ok(false);
        }
        let undo = match &current {
            Some(v) if v.writer == me => v.undo,
            Some(v) => {
                let rec = UndoRecord {
                    by_txn: me,
                    old_writer: v.writer,
                    prev: v.undo,
                    flags: if v.tombstone { FLAG_TOMBSTONE } else { 0 },
                    tree: self.tree.root().0,
                    key: key.to_vec(),
                    value: v.value.clone(),
                };
                let ptr = db.append_undo(&rec).await?;
                txn.record_undo(ptr);
                ptr
            }
            None => {
                let rec = UndoRecord {
                    by_txn: me,
                    old_writer: 0,
                    prev: 0,
                    flags: FLAG_ABSENT,
                    tree: self.tree.root().0,
                    key: key.to_vec(),
                    value: Vec::new(),
                };
                let ptr = db.append_undo(&rec).await?;
                txn.record_undo(ptr);
                ptr
            }
        };
        let next = Version {
            tombstone: value.is_none(),
            writer: me,
            undo,
            value: value.unwrap_or_default().to_vec(),
        };
        self.tree.put(trees, key, &next.encode()).await?;
        db.bound_log().await?;
        Ok(existed)
    }
}

/// The first key after every key that starts with `prefix`, or `None` if
/// there is none.
pub fn prefix_end(prefix: &[u8]) -> Option<Vec<u8>> {
    let mut end = prefix.to_vec();
    while let Some(last) = end.pop() {
        if last < 0xFF {
            end.push(last + 1);
            return Some(end);
        }
    }
    None
}

/// Follows the version chain from `v` to the version `snapshot` sees.
pub(crate) async fn resolve<F: Fs + Clone>(
    db: &Database<F>,
    snapshot: &Snapshot,
    mut v: Version,
) -> Result<Option<Vec<u8>>> {
    loop {
        if snapshot.sees(db, v.writer).await? {
            return Ok((!v.tombstone).then_some(v.value));
        }
        if v.undo == 0 {
            return Ok(None);
        }
        let rec = db.read_undo(v.undo).await?;
        // The record a version points to was written by that version's
        // writer. Anything else means the record was reclaimed, which
        // garbage collection never does while a snapshot needs it.
        if rec.by_txn != v.writer {
            return Err(corrupt(format!(
                "undo record {:#x} belongs to transaction {}, not {}",
                v.undo, rec.by_txn, v.writer
            )));
        }
        if rec.absent() {
            return Ok(None);
        }
        v = Version {
            tombstone: rec.tombstone(),
            writer: rec.old_writer,
            undo: rec.prev,
            value: rec.value,
        };
    }
}
