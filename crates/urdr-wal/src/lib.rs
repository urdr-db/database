//! Write-ahead log: record format, group commit, checkpoints and recovery.
//!
//! One log per database (decision P0-16 #1). The log is redo-only: MVCC
//! versions carry their transaction ID, so recovery replays redo records
//! and treats transactions without a commit record as aborted (decision
//! P0-16 #2). A commit waits for the flush by default; callers that opt into
//! relaxed durability append the commit and let a background task call
//! [`Wal::flush_all`] on a bounded interval (decision P0-16 #3). A damaged
//! record that later durable records prove is not a torn tail stops
//! recovery with [`WalError::MidLogCorruption`] (decision P0-16 #4).
//!
//! See `docs/storage/wal.md` for the format and the recovery rules.
//!
//! Layer: 3. See `ARCHITECTURE.md` for what this crate may depend on.
#![forbid(unsafe_code)]

mod error;
pub mod format;
mod wal;

pub use error::{Result, WalError};
pub use format::{Record, RecordKind};
pub use wal::{Failure, Recovered, Wal, WalConfig};
