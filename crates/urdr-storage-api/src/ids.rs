//! Page identifiers and log sequence numbers.

use std::fmt;

/// Identifies a page within one database file.
///
/// Page IDs are 64-bit so a database has no practical size limit. Page 0 is
/// the file header, owned by the backend; [`PageId::FIRST_DATA`] is the first
/// page a caller can allocate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PageId(pub u64);

impl PageId {
    /// The file header page.
    pub const FILE_HEADER: PageId = PageId(0);
    /// The first page available to callers.
    pub const FIRST_DATA: PageId = PageId(1);

    /// Byte offset of this page in a file of `PAGE_SIZE` pages, or `None` on overflow.
    pub fn file_offset(self) -> Option<u64> {
        self.0.checked_mul(crate::PAGE_SIZE as u64)
    }
}

impl fmt::Display for PageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "page {}", self.0)
    }
}

/// Log sequence number: a position in the write-ahead log.
///
/// Each page header records the LSN of the last WAL record that changed the
/// page, which makes redo during recovery idempotent. [`Lsn::ZERO`] means the
/// page has never been changed through the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Lsn(pub u64);

impl Lsn {
    /// The LSN before any log record.
    pub const ZERO: Lsn = Lsn(0);
}

impl fmt::Display for Lsn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "lsn {}", self.0)
    }
}
