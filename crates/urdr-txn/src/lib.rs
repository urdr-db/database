//! MVCC transactions: snapshots, snapshot isolation, serializable (SSI), version garbage collection.
//!
//! Layer: 4. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! A [`Database`] is one database directory: its page store, log, buffer
//! manager and B+trees, plus the transaction state. [`VTree`]s are
//! B+trees whose records are versioned: the newest version of each record
//! stays in place and the older versions sit in an undo chain behind it
//! (decision 26), stored in undo pages. A transaction status array, also in
//! its own pages, records each transaction's commit timestamp; a version is
//! visible to a [`Snapshot`] when its writer committed at or before the
//! snapshot. `docs/storage/mvcc.md` describes the design.
//!
//! Slice 1 scope (P1-10): snapshot isolation with first-writer-wins
//! conflicts, durable commits with group commit, rollback on abort and
//! after a crash. Serializable isolation and garbage collection of old
//! versions come when the package widens.
#![forbid(unsafe_code)]

mod compact;
mod copy;
mod db;
mod error;
mod gc;
pub mod pages;
mod rebuild;
mod txn;
mod undo;
mod vtree;

pub use compact::{COMPACT_MOVING, COMPACT_READY, CompactStats, RecordMap};
pub use copy::{CopyChanges, CopyFiles, CopyPiece, CopyReader, CopyWriter};
pub use db::{DATA_FILE, Database, DbConfig, META_ROOT, Store, yield_now};
pub use error::{Result, TxnError};
pub use gc::GcStats;
pub use rebuild::Rebuild;
pub use txn::{Snapshot, Txn};
pub use urdr_wal::Failure as LogFailure;
pub use vtree::{VERSION_HEADER, VTree, prefix_end};

/// A source of wall-clock time, so creation and change times are
/// deterministic under simulation.
pub trait WallClock {
    /// Microseconds since the Unix epoch.
    fn now_micros(&self) -> i64;
}

/// The system clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl WallClock for SystemClock {
    fn now_micros(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
    }
}
