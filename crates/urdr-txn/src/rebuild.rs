//! Rebuilding a versioned tree in place: its new contents are written page
//! by page into a fresh tree, without logging, then swapped in under the
//! old root in one logged step (decision `bulk-import`).
//!
//! An index whose entries can all be computed again from the data, such as
//! the value index, is cheaper to build this way than to fill entry by
//! entry: each entry would be a tree walk, a log note and an undo record,
//! and the pages would fill in random order.
//!
//! The new records are settled: every snapshot sees them. So a rebuild
//! takes no transactions while it runs and starts only when no snapshot is
//! older than the newest commit, and the caller reads what it writes from
//! [`Rebuild::snapshot`], which nothing can change until the swap.

use urdr_bufmgr::btree::{BTree, BulkLoad};
use urdr_io::Fs;

use crate::db::Database;
use crate::error::{Result, TxnError};
use crate::vtree::{SETTLED, VERSION_HEADER, VTree, Version};
use crate::{Snapshot, error::corrupt};
use urdr_storage_page::node::MAX_ENTRY;

/// A rebuild of one [`VTree`] in progress. Records go in with
/// [`push`](Self::push), in strictly increasing key order;
/// [`finish`](Self::finish) swaps them in. Transactions are held off
/// until it is dropped. Dropping it unfinished leaves the tree as it was;
/// the pages written so far stay allocated until the next compaction.
#[derive(Debug)]
pub struct Rebuild<F: Fs + Clone> {
    db: Database<F>,
    target: VTree,
    built: BTree,
    load: Option<BulkLoad>,
    snapshot: Snapshot,
}

impl VTree {
    /// Starts replacing everything in this tree by records pushed into
    /// the returned [`Rebuild`].
    ///
    /// # Errors
    /// [`TxnError::Busy`] while a transaction runs, another rebuild or a
    /// backup is under way, or a snapshot older than the newest commit is
    /// in use; [`TxnError::Retired`] after a compaction.
    pub async fn rebuild<F: Fs + Clone>(&self, db: &Database<F>) -> Result<Rebuild<F>> {
        db.reap().await?;
        let horizon = db.horizon();
        {
            let mut s = db.inner.state.borrow_mut();
            if s.retired {
                return Err(TxnError::Retired);
            }
            if !s.active.is_empty() {
                return Err(TxnError::Busy(format!(
                    "{} transactions are running",
                    s.active.len()
                )));
            }
            if s.copying > 0 {
                return Err(TxnError::Busy("a backup is copying the database".into()));
            }
            if s.rebuilding {
                return Err(TxnError::Busy("a tree is being rebuilt".into()));
            }
            if horizon < s.visible {
                return Err(TxnError::Busy(
                    "a reader uses a snapshot older than the newest commit".into(),
                ));
            }
            s.rebuilding = true;
        }
        let started = async {
            let built = BTree::create(db.trees()).await?;
            let load = BulkLoad::new(db.trees(), built).await?;
            Ok::<_, TxnError>((built, load))
        }
        .await;
        match started {
            Ok((built, load)) => Ok(Rebuild {
                db: db.clone(),
                target: *self,
                built,
                load: Some(load),
                snapshot: db.snapshot(),
            }),
            Err(e) => {
                db.inner.state.borrow_mut().rebuilding = false;
                Err(e)
            }
        }
    }
}

impl<F: Fs + Clone> Database<F> {
    /// Checks that nothing else uses the database: no transaction runs, no
    /// rebuild or backup is under way, and no snapshot is in use. It
    /// changes nothing and holds nothing off.
    ///
    /// For a build that first commits transactions of its own and then
    /// rebuilds trees ([`VTree::rebuild`]), such as the index build after
    /// a bulk import (decision `bulk-import`): a snapshot taken before
    /// those commits is older than the newest commit once they are made,
    /// so the rebuild at the end would be refused, and a transaction left
    /// open would refuse it too. Asking first saves the work in between.
    /// The rebuild itself still checks when it starts.
    ///
    /// # Errors
    /// [`TxnError::Busy`] while a transaction runs, a rebuild or a backup
    /// is under way, or any snapshot is in use; [`TxnError::Retired`]
    /// after a compaction.
    pub async fn check_idle(&self) -> Result<()> {
        self.reap().await?;
        let s = self.inner.state.borrow();
        if s.retired {
            return Err(TxnError::Retired);
        }
        if !s.active.is_empty() {
            return Err(TxnError::Busy(format!(
                "{} transactions are running",
                s.active.len()
            )));
        }
        if s.copying > 0 {
            return Err(TxnError::Busy("a backup is copying the database".into()));
        }
        if s.rebuilding {
            return Err(TxnError::Busy("a tree is being rebuilt".into()));
        }
        if !self.inner.readers.borrow().is_empty() {
            return Err(TxnError::Busy("a reader uses a snapshot".into()));
        }
        Ok(())
    }
}

impl<F: Fs + Clone> Rebuild<F> {
    /// The snapshot to read the new records' sources from. No transaction
    /// commits until the rebuild ends, so it stays the newest.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Adds `key` with `value`. Keys must arrive in strictly increasing
    /// order.
    ///
    /// # Errors
    /// The record is too large for a page, a key out of order, or storage.
    pub async fn push(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        if key.len() + VERSION_HEADER + value.len() > MAX_ENTRY {
            return Err(TxnError::TooLarge {
                len: key.len() + value.len(),
                max: MAX_ENTRY - VERSION_HEADER,
            });
        }
        let stored = Version {
            tombstone: false,
            writer: SETTLED,
            undo: 0,
            value: value.to_vec(),
        }
        .encode();
        let load = self
            .load
            .as_mut()
            .ok_or_else(|| corrupt("rebuild already finished"))?;
        Ok(load.push(self.db.trees(), key, &stored).await?)
    }

    /// Swaps the pushed records in: writes the last pages, checkpoints so
    /// that every page is on disk, and replaces the tree's contents in one
    /// logged step, made durable before this returns.
    ///
    /// Transactions stay held off until the `Rebuild` is dropped, so the
    /// caller can first record in plain trees what the new records make
    /// true; a record logged after the swap is never durable without it.
    ///
    /// # Errors
    /// Storage errors, or a second call. The tree keeps its old contents
    /// unless the swap itself was logged.
    pub async fn finish(&mut self) -> Result<()> {
        let load = self
            .load
            .take()
            .ok_or_else(|| corrupt("rebuild already finished"))?;
        let trees = self.db.trees();
        load.finish(trees).await?;
        // The built pages were not logged: they must be on disk before the
        // record that makes them part of the tree.
        self.db.checkpoint().await?;
        self.target.tree().replace_with(trees, self.built).await?;
        trees.flush_log().await?;
        Ok(())
    }
}

impl<F: Fs + Clone> Drop for Rebuild<F> {
    fn drop(&mut self) {
        self.db.inner.state.borrow_mut().rebuilding = false;
    }
}
