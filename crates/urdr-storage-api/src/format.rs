//! On-disk format constants shared by every storage backend.
//!
//! Every multi-byte field in the on-disk format is little-endian on every
//! platform. See `docs/storage/format.md` for the full layout.

/// Major version of the on-disk format, stored in every page header.
///
/// It changes only for layout changes that older code cannot read. Additive
/// changes use feature flags in the [file header](crate::FileHeader) instead.
pub const FORMAT_MAJOR_VERSION: u16 = 1;

/// Size of one page in bytes. Format version 1 accepts only this size; it is
/// also recorded in the file header so later versions can allow others.
pub const PAGE_SIZE: usize = 8192;

/// Alignment of page buffers in memory, chosen so direct I/O works on Linux
/// and Windows (whose sector-aligned I/O needs at most 4096 bytes).
pub const PAGE_ALIGN: usize = 4096;

/// Size of the header at the start of every page.
pub const PAGE_HEADER_SIZE: usize = 32;

/// Bytes available to the page's owner after the header.
pub const PAGE_PAYLOAD_SIZE: usize = PAGE_SIZE - PAGE_HEADER_SIZE;

/// Magic bytes at the start of the file header payload.
pub const FILE_MAGIC: [u8; 8] = *b"URDRDB\r\n";

/// Checksum algorithms. The file header records which one the file uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ChecksumAlgorithm {
    /// CRC-32C (Castagnoli), the only algorithm in format version 1.
    Crc32c = 1,
}

impl ChecksumAlgorithm {
    /// Decodes an algorithm id, returning `None` for unknown ids.
    pub fn from_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Self::Crc32c),
            _ => None,
        }
    }

    /// Computes the checksum of `data`.
    pub fn checksum(self, data: &[u8]) -> u32 {
        match self {
            Self::Crc32c => crc32c::crc32c(data),
        }
    }
}

/// The checksum algorithm used for new files.
pub const DEFAULT_CHECKSUM: ChecksumAlgorithm = ChecksumAlgorithm::Crc32c;

// Compile-time checks on the layout.
const _: () = assert!(PAGE_SIZE.is_power_of_two());
const _: () = assert!(PAGE_SIZE % PAGE_ALIGN == 0);
const _: () = assert!(PAGE_HEADER_SIZE % 8 == 0);
