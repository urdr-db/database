//! Garbage collection: frees undo pages no snapshot can need any more, and
//! removes deletion markers for good once every snapshot sees them.
//!
//! An undo record keeps the version that transaction `by_txn` replaced. A
//! snapshot needs it only if it does not see `by_txn`'s change, that is if
//! `by_txn` aborted before its rollback finished, is still running, or
//! committed after the snapshot. So once `by_txn` has an outcome and, if it
//! committed, did so at or before the *horizon* (the oldest snapshot in
//! use, or the visible point when there is none), no snapshot will read the
//! record again. Undo pages fill in order, so collection frees whole pages
//! from the oldest on and stops at the first page that still holds a
//! needed record (or at the page being written).
//!
//! A deletion marker (tombstone) left by a transaction committed at or
//! before the horizon hides the key from every snapshot in use and from
//! every later one, so the record itself is removed then.

use std::collections::VecDeque;

use urdr_bufmgr::btree::BTree;
use urdr_io::Fs;
use urdr_storage_api::PageId;

use crate::db::Database;
use crate::error::Result;
use crate::pages::{STATUS_ABORTED, STATUS_NONE};
use crate::vtree::Version;

/// Undo pages listed at a time.
const PAGES_LISTED: usize = 64;

/// The lock owner used while collection removes a record. No transaction
/// gets this ID: the clock would need 2^64 values.
const GC_LOCK_OWNER: u64 = u64::MAX;

/// What one run of [`Database::collect_garbage`] reclaimed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GcStats {
    /// Undo pages freed.
    pub undo_pages_freed: u64,
    /// Deleted records removed for good.
    pub tombstones_removed: u64,
    /// Undo pages still in use after the run.
    pub undo_pages_left: u64,
    /// Whether the run ended because the caller said that it was enough:
    /// another run may find more to reclaim at once.
    pub more: bool,
}

impl<F: Fs + Clone> Database<F> {
    /// The oldest commit timestamp a snapshot in use may still read from:
    /// the oldest registered snapshot, or what new snapshots see.
    pub fn horizon(&self) -> u64 {
        let visible = self.inner.state.borrow().visible;
        let oldest = self.inner.readers.borrow().keys().next().copied();
        oldest.map_or(visible, |o| o.min(visible))
    }

    /// Frees the undo pages no snapshot in use can need and removes deleted
    /// records that every snapshot sees as deleted. Runs at every
    /// [`checkpoint`](Self::checkpoint); a snapshot that is never dropped
    /// holds it back.
    pub async fn collect_garbage(&self) -> Result<GcStats> {
        let mut stats = self.collect_garbage_until(|_| false).await?;
        stats.undo_pages_left = self.undo_page_entries(usize::MAX).await?.len() as u64;
        Ok(stats)
    }

    /// Does part of [`collect_garbage`](Self::collect_garbage), from the
    /// oldest page on, until `enough` says so, which is asked after every
    /// page with the number of pages freed so far. A server runs it between
    /// requests: when a snapshot that was held for long is dropped, such as
    /// a backup's, there can be gigabytes to reclaim, and doing that at
    /// once would make every request wait. Does not count the pages left.
    pub async fn collect_garbage_until(&self, enough: impl FnMut(u64) -> bool) -> Result<GcStats> {
        {
            let mut s = self.inner.state.borrow_mut();
            if s.collecting {
                return Ok(GcStats::default());
            }
            s.collecting = true;
        }
        let r = self.collect(enough).await;
        self.inner.state.borrow_mut().collecting = false;
        r
    }

    async fn collect(&self, mut enough: impl FnMut(u64) -> bool) -> Result<GcStats> {
        let horizon = self.horizon();
        let mut stats = GcStats::default();
        let mut pages = VecDeque::new();
        loop {
            // Every page before the ones listed next is freed.
            if pages.is_empty() {
                pages.extend(self.undo_page_entries(PAGES_LISTED).await?);
            }
            let Some((key, page)) = pages.pop_front() else {
                break;
            };
            {
                let s = self.inner.state.borrow();
                // The page being appended to, or one that may be about to
                // be linked as the new tail.
                if s.undo_tail == Some(page) || s.undo_extending {
                    break;
                }
            }
            let records = self.undo_records(page).await?;
            let mut tombstone_candidates = Vec::new();
            let mut needed = false;
            for (_, r) in &records {
                let o = self.outcome(r.by_txn).await?;
                if o == STATUS_NONE || (o != STATUS_ABORTED && o > horizon) {
                    needed = true;
                    break;
                }
                if o != STATUS_ABORTED {
                    tombstone_candidates.push((r.tree, r.key.clone()));
                }
            }
            if needed {
                break;
            }
            for (tree, key) in tombstone_candidates {
                if self.remove_tombstone(tree, &key, horizon).await? {
                    stats.tombstones_removed += 1;
                }
            }
            // Unlist the page before freeing it: a crash in between leaks
            // one page instead of leaving a listed page that is gone.
            self.inner.meta.delete(&self.inner.trees, &key).await?;
            self.inner.trees.buffers().free(page).await?;
            stats.undo_pages_freed += 1;
            if enough(stats.undo_pages_freed) {
                stats.more = true;
                break;
            }
        }
        Ok(stats)
    }

    /// Removes the record `key` of tree `tree` if it is a deletion marker
    /// committed at or before `horizon` and no transaction is writing it.
    async fn remove_tombstone(&self, tree: u64, key: &[u8], horizon: u64) -> Result<bool> {
        let lock = self.inner.lock_id(tree, key);
        {
            let mut s = self.inner.state.borrow_mut();
            if s.locks.contains_key(&lock) {
                return Ok(false);
            }
            // Hold the record while reading and deleting it, so no writer
            // slips in between.
            s.locks.insert(lock, GC_LOCK_OWNER);
        }
        let r = self.remove_tombstone_locked(tree, key, horizon).await;
        self.inner.state.borrow_mut().locks.remove(&lock);
        r
    }

    async fn remove_tombstone_locked(&self, tree: u64, key: &[u8], horizon: u64) -> Result<bool> {
        let t = BTree::open(PageId(tree));
        let trees = &self.inner.trees;
        let Some(raw) = t.get(trees, key).await? else {
            return Ok(false);
        };
        let v = Version::decode(&raw)?;
        if !v.tombstone {
            return Ok(false);
        }
        let o = self.outcome(v.writer).await?;
        if o == STATUS_NONE || o == STATUS_ABORTED || o > horizon {
            return Ok(false);
        }
        t.delete(trees, key).await?;
        Ok(true)
    }
}
