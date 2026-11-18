//! The `StorageBackend` trait and the page, ID, format and error types shared
//! by every storage backend.
//!
//! This crate defines on-disk format version 1: the page size, the 32-byte
//! page header, checksums, the file header and its feature flags. See
//! `docs/storage/format.md` for the format as a whole and the decisions
//! behind it.
//!
//! Layer: 3. See `ARCHITECTURE.md` for what this crate may depend on.
#![forbid(unsafe_code)]

mod backend;
mod error;
mod file_header;
pub mod format;
mod ids;
mod page;

pub use backend::StorageBackend;
pub use error::{Result, StorageError};
pub use file_header::{FILE_HEADER_FIXED_SIZE, Features, FileHeader};
pub use format::{
    ChecksumAlgorithm, FORMAT_MAJOR_VERSION, PAGE_ALIGN, PAGE_HEADER_SIZE, PAGE_PAYLOAD_SIZE,
    PAGE_SIZE,
};
pub use ids::{Lsn, PageId};
pub use page::{PageBuf, PageHeader, PageType};
