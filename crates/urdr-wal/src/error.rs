//! Errors from the write-ahead log.

use std::fmt;
use std::io;

use urdr_storage_api::Lsn;

/// Result type for log operations.
pub type Result<T> = std::result::Result<T, WalError>;

/// An error from the write-ahead log.
#[derive(Debug)]
#[non_exhaustive]
pub enum WalError {
    /// An I/O error.
    Io(io::Error),
    /// A segment or control file is not a valid Urdr log file.
    BadSegment {
        /// The file.
        name: String,
        /// What is wrong with it.
        reason: String,
    },
    /// The log belongs to another database.
    WrongDatabase,
    /// A record is damaged but later records were written after it was
    /// durable, so the damage is not a torn tail. Recovery stops rather
    /// than silently dropping committed records.
    MidLogCorruption {
        /// Position of the damaged record.
        at: Lsn,
        /// Position of a later valid record that proves the damage.
        later: Lsn,
    },
    /// A record is larger than a segment can hold.
    RecordTooLarge {
        /// Size of the encoded record.
        size: usize,
        /// Largest record a segment holds.
        max: usize,
    },
    /// A flush failed earlier; the log refuses further writes. Reopen it to
    /// recover.
    Poisoned,
    /// The log configuration is invalid.
    InvalidConfig(String),
}

impl fmt::Display for WalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "WAL I/O error: {e}"),
            Self::BadSegment { name, reason } => write!(f, "bad WAL file {name}: {reason}"),
            Self::WrongDatabase => write!(f, "WAL belongs to another database"),
            Self::MidLogCorruption { at, later } => write!(
                f,
                "WAL damaged at {at} with valid records after it (at {later}); restore from backup or repair explicitly"
            ),
            Self::RecordTooLarge { size, max } => {
                write!(f, "WAL record of {size} bytes exceeds the maximum of {max}")
            }
            Self::Poisoned => write!(
                f,
                "the write-ahead log takes no more writes, because an earlier one failed or \
                 found the disk full; the server's log says more"
            ),
            Self::InvalidConfig(m) => write!(f, "invalid WAL configuration: {m}"),
        }
    }
}

impl std::error::Error for WalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for WalError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
