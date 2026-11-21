//! Transactions and snapshots.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;

use urdr_io::Fs;

use crate::db::{Database, Orphan};
use crate::error::{Result, TxnError};
use crate::pages::STATUS_ABORTED;

/// Snapshots in use: timestamp -> number of registrations. Garbage
/// collection keeps every old version the oldest of them may need.
pub(crate) type Readers = Rc<RefCell<BTreeMap<u64, usize>>>;

/// One registration in [`Readers`]; dropping the last clone of a snapshot
/// drops it.
struct Registration {
    ts: u64,
    readers: Readers,
}

impl Registration {
    fn new(readers: &Readers, ts: u64) -> Rc<Self> {
        *readers.borrow_mut().entry(ts).or_insert(0) += 1;
        Rc::new(Self {
            ts,
            readers: Rc::clone(readers),
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut r = self.readers.borrow_mut();
        if let Some(n) = r.get_mut(&self.ts) {
            *n -= 1;
            if *n == 0 {
                r.remove(&self.ts);
            }
        }
    }
}

/// A point in commit order: a reader with a snapshot sees exactly the
/// commits with a timestamp at or below it, plus its own changes.
///
/// A snapshot is registered with its database for as long as it (or a
/// clone) lives, so garbage collection keeps the old versions it reads
/// (decision 52). Drop it when the read is done: a snapshot kept forever
/// stops the database from reclaiming space.
#[derive(Clone)]
pub struct Snapshot {
    ts: u64,
    own: Option<u64>,
    _reg: Rc<Registration>,
}

impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Snapshot")
            .field("ts", &self.ts)
            .field("own", &self.own)
            .finish()
    }
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.ts == other.ts && self.own == other.own
    }
}

impl Eq for Snapshot {}

impl Snapshot {
    /// The newest commit timestamp the snapshot sees.
    pub fn ts(&self) -> u64 {
        self.ts
    }

    /// Whether a version written by `writer` is visible.
    pub(crate) async fn sees<F: Fs + Clone>(&self, db: &Database<F>, writer: u64) -> Result<bool> {
        if self.own == Some(writer) {
            return Ok(true);
        }
        let o = db.outcome(writer).await?;
        Ok(o > STATUS_ABORTED && o <= self.ts)
    }
}

impl<F: Fs + Clone> Database<F> {
    /// A snapshot of every commit made durable so far. Taking one never
    /// waits and never blocks a writer.
    pub fn snapshot(&self) -> Snapshot {
        let ts = self.inner.state.borrow().visible;
        Snapshot {
            ts,
            own: None,
            _reg: Registration::new(&self.inner.readers, ts),
        }
    }

    /// Starts a read-write transaction under snapshot isolation.
    pub async fn begin(&self) -> Result<Txn<F>> {
        {
            let s = self.inner.state.borrow();
            if s.retired {
                return Err(TxnError::Retired);
            }
            if s.copying {
                return Err(TxnError::Busy("a backup is copying the database".into()));
            }
            if s.rebuilding {
                return Err(TxnError::Busy("a tree is being rebuilt".into()));
            }
        }
        self.reap().await?;
        let id = self.tick().await?;
        let ts = {
            let mut s = self.inner.state.borrow_mut();
            s.active.insert(id);
            s.visible
        };
        Ok(Txn {
            db: self.clone(),
            id,
            snapshot: Snapshot {
                ts,
                own: Some(id),
                _reg: Registration::new(&self.inner.readers, ts),
            },
            undo: RefCell::new(Vec::new()),
            locks: RefCell::new(Vec::new()),
            done: Cell::new(false),
        })
    }

    /// Rolls back transactions that were dropped without finishing.
    pub(crate) async fn reap(&self) -> Result<()> {
        loop {
            let orphan = self.inner.state.borrow_mut().orphans.pop();
            let Some(o) = orphan else {
                return Ok(());
            };
            self.roll_back(o.id, &o.undo).await?;
            self.release(o.id, &o.locks);
        }
    }

    fn release(&self, id: u64, locks: &[(u64, Vec<u8>)]) {
        let mut s = self.inner.state.borrow_mut();
        for l in locks {
            if s.locks.get(l) == Some(&id) {
                s.locks.remove(l);
            }
        }
        s.active.remove(&id);
    }
}

/// A read-write transaction.
///
/// Finish it with [`commit`](Self::commit) or [`abort`](Self::abort). A
/// transaction dropped without either is rolled back by the database at
/// its next [`begin`](Database::begin).
pub struct Txn<F: Fs + Clone> {
    db: Database<F>,
    id: u64,
    snapshot: Snapshot,
    /// Undo records written, in order.
    undo: RefCell<Vec<u64>>,
    /// Records this transaction holds: (tree root, key).
    locks: RefCell<Vec<(u64, Vec<u8>)>>,
    done: Cell<bool>,
}

impl<F: Fs + Clone> std::fmt::Debug for Txn<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Txn")
            .field("id", &self.id)
            .field("snapshot", &self.snapshot)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> Txn<F> {
    /// The transaction ID.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The snapshot the transaction reads from; it includes the
    /// transaction's own changes.
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// The database.
    pub fn database(&self) -> &Database<F> {
        &self.db
    }

    /// Claims the record `key` of tree `tree` for this transaction. Another
    /// unfinished transaction holding it is a conflict: no waiting.
    pub(crate) fn lock(&self, tree: u64, key: &[u8]) -> Result<()> {
        if self.done.get() {
            return Err(TxnError::Finished);
        }
        let mut s = self.db.inner.state.borrow_mut();
        match s.locks.entry((tree, key.to_vec())) {
            Entry::Occupied(e) if *e.get() == self.id => Ok(()),
            Entry::Occupied(_) => Err(TxnError::WriteConflict),
            Entry::Vacant(e) => {
                e.insert(self.id);
                self.locks.borrow_mut().push((tree, key.to_vec()));
                Ok(())
            }
        }
    }

    pub(crate) fn record_undo(&self, ptr: u64) {
        self.undo.borrow_mut().push(ptr);
    }

    /// Commits: records the commit timestamp and waits until it is durable.
    /// Commits that arrive together share one log sync.
    pub async fn commit(self) -> Result<()> {
        if self.done.replace(true) {
            return Err(TxnError::Finished);
        }
        let locks = self.locks.take();
        if self.undo.borrow().is_empty() {
            self.db.release(self.id, &locks);
            return Ok(());
        }
        let cts = self.db.tick().await?;
        self.db.commit_pending(cts);
        // The status record is logged after every change of the
        // transaction, so once it is durable, all of them are.
        self.db.set_outcome(self.id, cts).await?;
        self.db.trees().flush_log().await?;
        self.db.commit_done(cts);
        self.db.release(self.id, &locks);
        Ok(())
    }

    /// Aborts: undoes every change of the transaction.
    pub async fn abort(self) -> Result<()> {
        if self.done.replace(true) {
            return Err(TxnError::Finished);
        }
        let undo = self.undo.take();
        let locks = self.locks.take();
        let r = self.db.roll_back(self.id, &undo).await;
        if r.is_err() {
            // Try again at the next begin.
            self.db.inner.state.borrow_mut().orphans.push(Orphan {
                id: self.id,
                undo,
                locks,
            });
            return r;
        }
        self.db.release(self.id, &locks);
        Ok(())
    }
}

impl<F: Fs + Clone> Drop for Txn<F> {
    fn drop(&mut self) {
        if self.done.get() {
            return;
        }
        let undo = self.undo.take();
        let locks = self.locks.take();
        if undo.is_empty() {
            self.db.release(self.id, &locks);
            return;
        }
        self.db.inner.state.borrow_mut().orphans.push(Orphan {
            id: self.id,
            undo,
            locks,
        });
    }
}
