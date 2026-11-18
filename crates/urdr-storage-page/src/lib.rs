//! Custom page store: page layout, checksums, free-space management, on-disk format versioning.
//!
//! [`PageStore`] keeps a database in one data file of 8 KiB pages, using the
//! format in `urdr-storage-api` (`docs/storage/format.md`). A page map with
//! two bits per page tracks free, allocated and written pages
//! (`docs/storage/page-store.md`). All I/O goes through `urdr-io`, so the
//! store runs unchanged on the simulated disk.
//!
//! Layer: 3. See `ARCHITECTURE.md` for what this crate may depend on.
#![deny(unsafe_op_in_unsafe_fn)]
// This crate is on the unsafe allowlist in `layers.txt`. Every `unsafe` block
// needs a `// SAFETY:` comment and must be covered by fuzz or simulation tests.

pub mod map;
pub mod node;
mod store;

pub use store::PageStore;
