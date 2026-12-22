//! Transactions that stay open between requests (U-05, decision U-D1).
//!
//! A [`urdr_txn::Txn`] lives on its database's thread, like the database
//! itself, so the thread keeps the open ones in [`OpenTxns`], by ID. Each
//! step of a transaction is a job on that thread that finds the
//! transaction by its ID and works in it, so every step sees the
//! transaction's earlier steps, and nothing else does until the commit.
//!
//! A step that fails before it changed anything leaves the transaction
//! open; one that fails while writing rolls the whole transaction back,
//! because the transaction cannot undo half a step. A transaction nobody
//! touched for its idle timeout is rolled back by the thread, so a client
//! that went away cannot hold back garbage collection, compaction or
//! backups for ever. The idle time counts from the end of the
//! transaction's last step, and a step that has reached the thread runs
//! before the thread looks for idle transactions again.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use urdr_io::PoolFs;
use urdr_txn::Txn;

use crate::error::{EngineError, ErrorCode};
use crate::resources::txn_error;
use crate::worker::Ctx;

/// How long an open transaction may go untouched before its database's
/// thread rolls it back, unless the engine is told otherwise.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

/// Where a step runs: in a transaction of its own, committed when it
/// ends, or in an open transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// A transaction of its own.
    Auto,
    /// The open transaction with this ID.
    Open(u64),
}

/// One open transaction.
struct OpenTxn {
    txn: Rc<Txn<PoolFs>>,
    /// The user who began it; only they may use it.
    user: String,
    idle: Duration,
    touched: Instant,
}

/// The open transactions of one database.
#[derive(Default)]
pub(crate) struct OpenTxns {
    open: RefCell<BTreeMap<u64, OpenTxn>>,
    /// Whether the step running now wrote to its transaction.
    wrote: Cell<bool>,
    /// The open transaction the running job used, touched again when the
    /// job ends ([`OpenTxns::touch_used`]).
    used: Cell<Option<u64>>,
}

fn gone(id: u64) -> EngineError {
    EngineError::new(
        ErrorCode::TXN0003,
        format!(
            "transaction {id} is not open: it was committed or rolled back, or it was idle \
             for too long"
        ),
    )
}

impl OpenTxns {
    /// Whether no transaction is open.
    pub(crate) fn is_empty(&self) -> bool {
        self.open.borrow().is_empty()
    }

    /// How long until the next open transaction times out, if one is open.
    pub(crate) fn next_timeout(&self) -> Option<Duration> {
        self.open
            .borrow()
            .values()
            .map(|t| t.idle.saturating_sub(t.touched.elapsed()))
            .min()
    }

    /// Marks that the running step is about to write: if it fails now,
    /// its transaction is rolled back.
    pub(crate) fn writing(&self) {
        self.wrote.set(true);
    }

    /// The open transaction `id` of `user`, touched now.
    fn get(&self, id: u64, user: &str) -> Result<Rc<Txn<PoolFs>>, EngineError> {
        let mut open = self.open.borrow_mut();
        let t = open
            .get_mut(&id)
            .filter(|t| t.user == user)
            .ok_or_else(|| gone(id))?;
        t.touched = Instant::now();
        self.used.set(Some(id));
        Ok(Rc::clone(&t.txn))
    }

    /// Touches the open transaction the job that just ended used, if it is
    /// still open: a transaction is idle from the end of its last step,
    /// not from its start, so a slow step does not count against it.
    pub(crate) fn touch_used(&self) {
        if let Some(id) = self.used.take()
            && let Some(t) = self.open.borrow_mut().get_mut(&id)
        {
            t.touched = Instant::now();
        }
    }

    fn take(&self, id: u64, user: &str) -> Result<Rc<Txn<PoolFs>>, EngineError> {
        let mut open = self.open.borrow_mut();
        if open.get(&id).is_none_or(|t| t.user != user) {
            return Err(gone(id));
        }
        open.remove(&id).map(|t| t.txn).ok_or_else(|| gone(id))
    }
}

/// Begins a transaction for `user` that stays open; returns its ID.
pub(crate) async fn begin(ctx: &Ctx, user: &str, idle: Duration) -> Result<u64, EngineError> {
    let txn = ctx.db.begin().await.map_err(txn_error)?;
    // No other transaction in this process has the number: a session may
    // still hold one that ended when its database was opened again.
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    ctx.txns.open.borrow_mut().insert(
        id,
        OpenTxn {
            txn: Rc::new(txn),
            user: user.to_owned(),
            idle,
            touched: Instant::now(),
        },
    );
    Ok(id)
}

/// Commits (`commit`) or rolls back the open transaction `id`.
pub(crate) async fn finish(
    ctx: &Ctx,
    id: u64,
    user: &str,
    commit: bool,
) -> Result<(), EngineError> {
    let txn = ctx.txns.take(id, user)?;
    let txn = Rc::try_unwrap(txn).map_err(|_| gone(id))?;
    if commit {
        txn.commit().await.map_err(txn_error)
    } else {
        txn.abort().await.map_err(txn_error)
    }
}

/// Rolls back the transactions that were idle for too long.
pub(crate) async fn expire(ctx: &Ctx) {
    let expired: Vec<Rc<Txn<PoolFs>>> = {
        let mut open = ctx.txns.open.borrow_mut();
        let ids: Vec<u64> = open
            .iter()
            .filter(|(_, t)| t.touched.elapsed() >= t.idle)
            .map(|(id, _)| *id)
            .collect();
        ids.iter()
            .filter_map(|id| open.remove(id))
            .map(|t| t.txn)
            .collect()
    };
    for txn in expired {
        // A failed abort is retried at the next begin.
        if let Ok(txn) = Rc::try_unwrap(txn) {
            let _ = txn.abort().await;
        }
    }
}

/// The snapshot a read in `scope` sees: the transaction's own, with its
/// changes, or the database's latest.
pub(crate) fn snapshot(
    ctx: &Ctx,
    scope: Scope,
    user: &str,
) -> Result<urdr_txn::Snapshot, EngineError> {
    match scope {
        Scope::Auto => Ok(ctx.db.snapshot()),
        Scope::Open(id) => Ok(ctx.txns.get(id, user)?.snapshot().clone()),
    }
}

/// Runs `body` in `scope`: in a transaction of its own that commits if
/// `body` succeeds, or in the open transaction, which it rolls back if
/// `body` fails after it began writing.
pub(crate) async fn in_scope<'a, T>(
    ctx: &'a Ctx,
    scope: Scope,
    user: String,
    body: impl AsyncFnOnce(&Txn<PoolFs>) -> Result<T, EngineError>,
) -> Result<T, EngineError> {
    let id = match scope {
        Scope::Auto => return crate::resources::in_txn(ctx, body).await,
        Scope::Open(id) => id,
    };
    let txn = ctx.txns.get(id, &user)?;
    ctx.txns.wrote.set(false);
    let result = body(&txn).await;
    drop(txn);
    match result {
        Ok(v) => Ok(v),
        Err(mut e) if ctx.txns.wrote.get() => {
            let _ = finish(ctx, id, &user, false).await;
            e.message
                .push_str(" (the transaction was rolled back, as this step had begun to write)");
            Err(e)
        }
        Err(e) => Err(e),
    }
}
