//! The file header (page 0) and format feature flags.
//!
//! Page 0 of every database file is a [`PageType::FileHeader`] page. It is
//! always checksummed with CRC-32C, whatever algorithm the rest of the file
//! uses, so a reader can verify it before knowing the file's settings.
//!
//! Its payload (offsets from the end of the 32-byte page header, little-endian):
//!
//! | Offset | Size | Field |
//! | --- | --- | --- |
//! | 0 | 8 | magic `URDRDB\r\n` |
//! | 8 | 2 | format major version |
//! | 10 | 2 | reserved, zero |
//! | 12 | 4 | page size in bytes |
//! | 16 | 1 | checksum algorithm id |
//! | 17 | 7 | reserved, zero |
//! | 24 | 8 | compatible feature bits |
//! | 32 | 8 | read-only-compatible feature bits |
//! | 40 | 8 | incompatible feature bits |
//! | 48 | 16 | database ID |
//! | 64 | rest | backend metadata, defined by the backend's own format |

use crate::error::{Result, StorageError};
use crate::format::{ChecksumAlgorithm, FILE_MAGIC, FORMAT_MAJOR_VERSION, PAGE_SIZE};
use crate::{PageBuf, PageId, PageType};

/// Size of the fixed part of the file header payload. Bytes after this
/// belong to the backend.
pub const FILE_HEADER_FIXED_SIZE: usize = 64;

/// Format feature flags, in the style of ext4.
///
/// - A *compatible* feature can be ignored by code that does not know it.
/// - A *read-only-compatible* feature lets older code read the file but not
///   write it.
/// - An *incompatible* feature means older code must refuse to open the file.
///
/// Format version 1 defines one feature, [`Features::INCOMPAT_MVCC_UNDO`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Features {
    /// Compatible feature bits.
    pub compat: u64,
    /// Read-only-compatible feature bits.
    pub ro_compat: u64,
    /// Incompatible feature bits.
    pub incompat: u64,
}

impl Features {
    /// Compatible features this build knows.
    pub const KNOWN_COMPAT: u64 = 0;
    /// Read-only-compatible features this build knows.
    pub const KNOWN_RO_COMPAT: u64 = 0;
    /// Incompatible feature: the file holds undo pages and transaction
    /// status pages ([`PageType::Undo`], [`PageType::TxnStatus`]) written
    /// by `urdr-txn`.
    pub const INCOMPAT_MVCC_UNDO: u64 = 1 << 0;
    /// Incompatible features this build knows.
    pub const KNOWN_INCOMPAT: u64 = Self::INCOMPAT_MVCC_UNDO;

    /// Checks whether this build may open a file with these features.
    ///
    /// Unknown incompatible features always refuse. Unknown
    /// read-only-compatible features refuse only when `for_write` is true.
    /// Unknown compatible features are ignored.
    pub fn check_open(&self, for_write: bool) -> Result<()> {
        let unknown_incompat = self.incompat & !Self::KNOWN_INCOMPAT;
        if unknown_incompat != 0 {
            return Err(StorageError::IncompatibleFeatures(unknown_incompat));
        }
        let unknown_ro = self.ro_compat & !Self::KNOWN_RO_COMPAT;
        if for_write && unknown_ro != 0 {
            return Err(StorageError::ReadOnlyFeatures(unknown_ro));
        }
        Ok(())
    }
}

/// The decoded fixed part of the file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHeader {
    /// Page size of the file in bytes.
    pub page_size: u32,
    /// Checksum algorithm for every page except page 0.
    pub checksum: ChecksumAlgorithm,
    /// Feature flags in use.
    pub features: Features,
    /// Identifier of the database, chosen when it is created. The caller
    /// supplies it so creation stays deterministic under simulation.
    pub database_id: [u8; 16],
}

impl FileHeader {
    /// A header for a new file with this build's defaults.
    pub fn new(database_id: [u8; 16]) -> Self {
        Self {
            page_size: PAGE_SIZE as u32,
            checksum: crate::format::DEFAULT_CHECKSUM,
            features: Features::default(),
            database_id,
        }
    }

    /// Writes the header into `page`, sets its type and seals it as page 0.
    /// Backend metadata after [`FILE_HEADER_FIXED_SIZE`] is left untouched.
    pub fn encode_into(&self, page: &mut PageBuf) {
        page.set_page_type(PageType::FileHeader);
        let p = page.payload_mut();
        p[0..8].copy_from_slice(&FILE_MAGIC);
        p[8..10].copy_from_slice(&FORMAT_MAJOR_VERSION.to_le_bytes());
        p[10..12].fill(0);
        p[12..16].copy_from_slice(&self.page_size.to_le_bytes());
        p[16] = self.checksum as u8;
        p[17..24].fill(0);
        p[24..32].copy_from_slice(&self.features.compat.to_le_bytes());
        p[32..40].copy_from_slice(&self.features.ro_compat.to_le_bytes());
        p[40..48].copy_from_slice(&self.features.incompat.to_le_bytes());
        p[48..64].copy_from_slice(&self.database_id);
        page.seal(PageId::FILE_HEADER, ChecksumAlgorithm::Crc32c);
    }

    /// Verifies page 0 and decodes the header.
    ///
    /// This checks the page itself, the magic bytes, the format version, the
    /// page size and the checksum algorithm. It does not check features;
    /// call [`Features::check_open`] for that.
    pub fn decode(page: &PageBuf) -> Result<Self> {
        let p = page.payload();
        if p[0..8] != FILE_MAGIC {
            return Err(StorageError::BadMagic);
        }
        let header = page.verify(PageId::FILE_HEADER, ChecksumAlgorithm::Crc32c)?;
        if header.page_type != PageType::FileHeader {
            return Err(StorageError::WrongPageType {
                page: PageId::FILE_HEADER,
                expected: PageType::FileHeader,
                found: header.page_type,
            });
        }
        let version = u16::from_le_bytes([p[8], p[9]]);
        if version != FORMAT_MAJOR_VERSION {
            return Err(StorageError::UnsupportedFormatVersion {
                found: version,
                supported: FORMAT_MAJOR_VERSION,
            });
        }
        if p[10..12].iter().chain(&p[17..24]).any(|&b| b != 0) {
            return Err(StorageError::ReservedBitsSet(PageId::FILE_HEADER));
        }
        let page_size = u32::from_le_bytes([p[12], p[13], p[14], p[15]]);
        if page_size as usize != PAGE_SIZE {
            return Err(StorageError::UnsupportedPageSize(page_size));
        }
        let checksum =
            ChecksumAlgorithm::from_id(p[16]).ok_or(StorageError::UnsupportedChecksum(p[16]))?;
        let u64_at = |off: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&p[off..off + 8]);
            u64::from_le_bytes(b)
        };
        let mut database_id = [0u8; 16];
        database_id.copy_from_slice(&p[48..64]);
        Ok(Self {
            page_size,
            checksum,
            features: Features {
                compat: u64_at(24),
                ro_compat: u64_at(32),
                incompat: u64_at(40),
            },
            database_id,
        })
    }
}
