//! Errors returned by storage backends.

use std::fmt;

use crate::{PageId, PageType};

/// Result type for storage operations.
pub type Result<T> = std::result::Result<T, StorageError>;

/// An error from a storage backend or from decoding the on-disk format.
///
/// Backends never return a page that failed its checks as valid data
/// (invariant 2); they return one of these errors instead.
#[derive(Debug)]
#[non_exhaustive]
pub enum StorageError {
    /// An I/O error from the operating system or the simulated disk.
    Io(std::io::Error),
    /// The stored checksum does not match the page contents.
    ChecksumMismatch {
        /// The page that was read.
        page: PageId,
        /// Checksum stored in the page header.
        stored: u32,
        /// Checksum computed from the page contents.
        computed: u32,
    },
    /// The page header names a different page than the one requested,
    /// which indicates a misdirected or lost write.
    MisdirectedPage {
        /// The page that was requested.
        expected: PageId,
        /// The page ID found in the header.
        found: PageId,
    },
    /// The page or file uses a format major version this build cannot read.
    UnsupportedFormatVersion {
        /// Version found on disk.
        found: u16,
        /// Version this build supports.
        supported: u16,
    },
    /// The page header holds an unknown page type.
    UnknownPageType(u8),
    /// The page header has reserved bits or bytes that are not zero.
    ReservedBitsSet(PageId),
    /// The page has a different type than the caller required.
    WrongPageType {
        /// The page that was read.
        page: PageId,
        /// Type the caller expected.
        expected: PageType,
        /// Type found in the header.
        found: PageType,
    },
    /// The file does not start with the Urdr magic bytes.
    BadMagic,
    /// The file uses a page size this build does not support.
    UnsupportedPageSize(u32),
    /// The file uses a checksum algorithm this build does not know.
    UnsupportedChecksum(u8),
    /// The file needs incompatible features this build does not know.
    /// The value holds the unknown feature bits.
    IncompatibleFeatures(u64),
    /// The file has read-only-compatible features this build does not know,
    /// so it may be opened only for reading.
    ReadOnlyFeatures(u64),
    /// The page lies beyond the end of the database.
    PageOutOfRange(PageId),
    /// The page is not allocated (never allocated, or freed).
    PageNotAllocated(PageId),
    /// The page is allocated but has never been written.
    PageNotWritten(PageId),
    /// The page is reserved for the backend (for example the file header).
    ReservedPage(PageId),
    /// The backend was opened read-only and a write was attempted.
    ReadOnly,
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::ChecksumMismatch {
                page,
                stored,
                computed,
            } => write!(
                f,
                "checksum mismatch on {page}: stored {stored:#010x}, computed {computed:#010x}"
            ),
            Self::MisdirectedPage { expected, found } => {
                write!(
                    f,
                    "misdirected page: expected {expected}, header says {found}"
                )
            }
            Self::UnsupportedFormatVersion { found, supported } => write!(
                f,
                "unsupported on-disk format version {found} (this build supports {supported})"
            ),
            Self::UnknownPageType(t) => write!(f, "unknown page type {t}"),
            Self::ReservedBitsSet(p) => write!(f, "reserved header bits set on {p}"),
            Self::WrongPageType {
                page,
                expected,
                found,
            } => write!(f, "{page} has type {found:?}, expected {expected:?}"),
            Self::BadMagic => write!(f, "not an Urdr database file (bad magic)"),
            Self::UnsupportedPageSize(s) => write!(f, "unsupported page size {s}"),
            Self::UnsupportedChecksum(a) => write!(f, "unsupported checksum algorithm {a}"),
            Self::IncompatibleFeatures(bits) => {
                write!(f, "file needs unknown incompatible features {bits:#x}")
            }
            Self::ReadOnlyFeatures(bits) => write!(
                f,
                "file has unknown read-only-compatible features {bits:#x}; open it read-only"
            ),
            Self::PageOutOfRange(p) => write!(f, "{p} is beyond the end of the database"),
            Self::PageNotAllocated(p) => write!(f, "{p} is not allocated"),
            Self::PageNotWritten(p) => write!(f, "{p} has been allocated but never written"),
            Self::ReservedPage(p) => write!(f, "{p} is reserved for the storage backend"),
            Self::ReadOnly => write!(f, "storage is read-only"),
        }
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for StorageError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
