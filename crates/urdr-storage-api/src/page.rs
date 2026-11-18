//! Page buffers, page types and the page header.
//!
//! Every page starts with a 32-byte header (all fields little-endian):
//!
//! | Offset | Size | Field |
//! | --- | --- | --- |
//! | 0 | 4 | checksum of bytes 4 to the end of the page |
//! | 4 | 2 | format major version |
//! | 6 | 1 | page type |
//! | 7 | 1 | flags (must be zero in format version 1) |
//! | 8 | 8 | page ID of this page |
//! | 16 | 8 | page LSN |
//! | 24 | 8 | reserved (must be zero in format version 1) |

use std::fmt;

use crate::error::{Result, StorageError};
use crate::format::{ChecksumAlgorithm, FORMAT_MAJOR_VERSION, PAGE_HEADER_SIZE, PAGE_SIZE};
use crate::{Lsn, PageId};

const OFF_CHECKSUM: usize = 0;
const OFF_VERSION: usize = 4;
const OFF_TYPE: usize = 6;
const OFF_FLAGS: usize = 7;
const OFF_PAGE_ID: usize = 8;
const OFF_LSN: usize = 16;
const OFF_RESERVED: usize = 24;

/// What a page holds. Stored as one byte in the page header.
///
/// Adding a page type is a format change: it needs a feature flag so older
/// builds refuse files that contain it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum PageType {
    /// The file header (always page 0).
    FileHeader = 1,
    /// A free page kept on the free list.
    Free = 2,
    /// A page of the free-space map.
    FreeList = 3,
    /// An inner (non-leaf) B+tree page.
    BTreeInner = 4,
    /// A leaf B+tree page.
    BTreeLeaf = 5,
    /// A page holding part of a value too large to store inline.
    Overflow = 6,
    /// A page of an undo segment: older versions of records (MVCC).
    /// Needs [`Features::INCOMPAT_MVCC_UNDO`](crate::Features::INCOMPAT_MVCC_UNDO).
    Undo = 7,
    /// A page of the transaction status array: commit times by
    /// transaction ID. Needs
    /// [`Features::INCOMPAT_MVCC_UNDO`](crate::Features::INCOMPAT_MVCC_UNDO).
    TxnStatus = 8,
}

impl PageType {
    /// Decodes a page type byte.
    pub fn from_u8(value: u8) -> Result<Self> {
        Ok(match value {
            1 => Self::FileHeader,
            2 => Self::Free,
            3 => Self::FreeList,
            4 => Self::BTreeInner,
            5 => Self::BTreeLeaf,
            6 => Self::Overflow,
            7 => Self::Undo,
            8 => Self::TxnStatus,
            other => return Err(StorageError::UnknownPageType(other)),
        })
    }
}

/// The decoded header of a page that passed verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageHeader {
    /// What the page holds.
    pub page_type: PageType,
    /// The page's own ID.
    pub page_id: PageId,
    /// LSN of the last WAL record that changed the page.
    pub lsn: Lsn,
}

#[repr(C, align(4096))]
struct AlignedPage([u8; PAGE_SIZE]);

// The buffer must satisfy direct I/O alignment.
const _: () = assert!(std::mem::align_of::<AlignedPage>() == crate::format::PAGE_ALIGN);
const _: () = assert!(std::mem::size_of::<AlignedPage>() == PAGE_SIZE);

/// One page in memory: `PAGE_SIZE` bytes aligned to `PAGE_ALIGN`, suitable
/// for direct I/O.
///
/// The header is written by [`PageBuf::seal`] (which backends call on write)
/// and checked by [`PageBuf::verify`] (which backends call on read). Owners
/// of a page set its type and LSN and use [`PageBuf::payload_mut`] for the
/// rest.
pub struct PageBuf {
    inner: Box<AlignedPage>,
}

impl PageBuf {
    /// A page of zero bytes. It is not valid until a type is set and it is sealed.
    pub fn zeroed() -> Self {
        Self {
            inner: Box::new(AlignedPage([0; PAGE_SIZE])),
        }
    }

    /// A zeroed page with the given type set.
    pub fn new(page_type: PageType) -> Self {
        let mut page = Self::zeroed();
        page.set_page_type(page_type);
        page
    }

    /// The whole page, header included.
    pub fn as_bytes(&self) -> &[u8; PAGE_SIZE] {
        &self.inner.0
    }

    /// The whole page, header included, for I/O backends to read into.
    pub fn as_bytes_mut(&mut self) -> &mut [u8; PAGE_SIZE] {
        &mut self.inner.0
    }

    /// The bytes after the header.
    pub fn payload(&self) -> &[u8] {
        &self.inner.0[PAGE_HEADER_SIZE..]
    }

    /// The bytes after the header, for the page's owner to fill.
    pub fn payload_mut(&mut self) -> &mut [u8] {
        &mut self.inner.0[PAGE_HEADER_SIZE..]
    }

    /// Sets the page type byte.
    pub fn set_page_type(&mut self, page_type: PageType) {
        self.inner.0[OFF_TYPE] = page_type as u8;
    }

    /// Sets the page LSN.
    pub fn set_lsn(&mut self, lsn: Lsn) {
        self.put_u64(OFF_LSN, lsn.0);
    }

    /// The page type byte as stored, without verification.
    pub fn raw_page_type(&self) -> u8 {
        self.inner.0[OFF_TYPE]
    }

    /// The page LSN as stored, without verification.
    pub fn raw_lsn(&self) -> Lsn {
        Lsn(self.get_u64(OFF_LSN))
    }

    /// The page ID as stored, without verification.
    pub fn raw_page_id(&self) -> PageId {
        PageId(self.get_u64(OFF_PAGE_ID))
    }

    /// Stamps the page ID and format version, clears the flags and reserved
    /// bytes, and writes the checksum. Call this just before the page is
    /// written; any later change invalidates the checksum.
    pub fn seal(&mut self, id: PageId, algorithm: ChecksumAlgorithm) {
        let bytes = &mut self.inner.0;
        bytes[OFF_VERSION..OFF_VERSION + 2].copy_from_slice(&FORMAT_MAJOR_VERSION.to_le_bytes());
        bytes[OFF_FLAGS] = 0;
        bytes[OFF_PAGE_ID..OFF_PAGE_ID + 8].copy_from_slice(&id.0.to_le_bytes());
        bytes[OFF_RESERVED..PAGE_HEADER_SIZE].fill(0);
        let sum = algorithm.checksum(&bytes[OFF_VERSION..]);
        bytes[OFF_CHECKSUM..OFF_CHECKSUM + 4].copy_from_slice(&sum.to_le_bytes());
    }

    /// Checks the page read from position `expected` and decodes its header.
    ///
    /// The checksum is checked first, so a torn or corrupted page is reported
    /// as [`StorageError::ChecksumMismatch`] before any other field is
    /// trusted. Then the format version, page ID, flags, reserved bytes and
    /// page type are checked.
    pub fn verify(&self, expected: PageId, algorithm: ChecksumAlgorithm) -> Result<PageHeader> {
        let bytes = &self.inner.0;
        let stored = self.get_u32(OFF_CHECKSUM);
        let computed = algorithm.checksum(&bytes[OFF_VERSION..]);
        if stored != computed {
            return Err(StorageError::ChecksumMismatch {
                page: expected,
                stored,
                computed,
            });
        }
        let version = u16::from_le_bytes([bytes[OFF_VERSION], bytes[OFF_VERSION + 1]]);
        if version != FORMAT_MAJOR_VERSION {
            return Err(StorageError::UnsupportedFormatVersion {
                found: version,
                supported: FORMAT_MAJOR_VERSION,
            });
        }
        let found = self.raw_page_id();
        if found != expected {
            return Err(StorageError::MisdirectedPage { expected, found });
        }
        if bytes[OFF_FLAGS] != 0
            || bytes[OFF_RESERVED..PAGE_HEADER_SIZE]
                .iter()
                .any(|&b| b != 0)
        {
            return Err(StorageError::ReservedBitsSet(expected));
        }
        Ok(PageHeader {
            page_type: PageType::from_u8(bytes[OFF_TYPE])?,
            page_id: found,
            lsn: self.raw_lsn(),
        })
    }

    /// Copies another page's bytes into this one.
    pub fn copy_from(&mut self, other: &PageBuf) {
        self.inner.0.copy_from_slice(&other.inner.0);
    }

    fn get_u32(&self, off: usize) -> u32 {
        let mut b = [0u8; 4];
        b.copy_from_slice(&self.inner.0[off..off + 4]);
        u32::from_le_bytes(b)
    }

    fn get_u64(&self, off: usize) -> u64 {
        let mut b = [0u8; 8];
        b.copy_from_slice(&self.inner.0[off..off + 8]);
        u64::from_le_bytes(b)
    }

    fn put_u64(&mut self, off: usize, v: u64) {
        self.inner.0[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }
}

impl Clone for PageBuf {
    fn clone(&self) -> Self {
        let mut page = Self::zeroed();
        page.copy_from(self);
        page
    }
}

impl Default for PageBuf {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl fmt::Debug for PageBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageBuf")
            .field("page_type", &self.raw_page_type())
            .field("page_id", &self.raw_page_id())
            .field("lsn", &self.raw_lsn())
            .finish_non_exhaustive()
    }
}
