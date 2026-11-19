//! Errors of the transaction layer.

use std::fmt;

use urdr_storage_api::StorageError;

/// What went wrong in a transaction.
#[derive(Debug)]
pub enum TxnError {
    /// The storage stack below failed.
    Storage(StorageError),
    /// Another transaction changed the record after this one's snapshot was
    /// taken, or is changing it now. The transaction must abort; retrying it
    /// from the start may succeed.
    WriteConflict,
    /// A key and value are too large for one record.
    TooLarge {
        /// Bytes asked for (key plus value).
        len: usize,
        /// The most a record holds.
        max: usize,
    },
    /// The transaction already committed or aborted.
    Finished,
    /// Data on disk does not have the expected shape.
    Corrupt(String),
    /// The operation needs the database to itself, and something is
    /// running: for example a compaction while transactions run.
    Busy(String),
    /// The database was compacted into a copy (`Database::compact_into`)
    /// and takes no new transactions; open it again to use the copy.
    Retired,
}

impl fmt::Display for TxnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(e) => write!(f, "storage: {e}"),
            Self::WriteConflict => {
                f.write_str("write conflict: another transaction changed the record")
            }
            Self::TooLarge { len, max } => {
                write!(f, "record of {len} bytes exceeds the limit of {max}")
            }
            Self::Finished => f.write_str("the transaction already finished"),
            Self::Corrupt(what) => write!(f, "corrupt transaction data: {what}"),
            Self::Busy(what) => write!(f, "database busy: {what}"),
            Self::Retired => f.write_str(
                "the database was compacted and takes no new transactions; open it again",
            ),
        }
    }
}

impl std::error::Error for TxnError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Storage(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StorageError> for TxnError {
    fn from(e: StorageError) -> Self {
        Self::Storage(e)
    }
}

impl From<urdr_wal::WalError> for TxnError {
    fn from(e: urdr_wal::WalError) -> Self {
        Self::Storage(StorageError::Io(std::io::Error::other(format!(
            "write-ahead log: {e}"
        ))))
    }
}

/// Results of the transaction layer.
pub type Result<T> = std::result::Result<T, TxnError>;

pub(crate) fn corrupt(what: impl Into<String>) -> TxnError {
    TxnError::Corrupt(what.into())
}
