//! Buffer manager (LeanStore/vmcache style) caching pages in memory.
//!
//! [`BufferManager`] keeps up to a fixed number of pages of a
//! `StorageBackend` in memory. Following vmcache, page `n` always lives at
//! slot `n` of a reserved virtual memory region, so finding a cached page
//! needs no lookup table. Eviction uses the clock algorithm; dirty pages
//! are written back only after the log is durable up to their LSN. See
//! `docs/storage/buffer-manager.md`.
//!
//! Layer: 3. See `ARCHITECTURE.md` for what this crate may depend on.
#![deny(unsafe_op_in_unsafe_fn)]
// This crate is on the unsafe allowlist in `layers.txt`. Every `unsafe` block
// needs a `// SAFETY:` comment and must be covered by fuzz or simulation tests.

pub mod btree;
mod bulk;
mod manager;
mod vm;

pub use manager::{
    BufferConfig, BufferManager, BufferStats, LogFlush, NoLog, PREFETCH_DEPTH, PagePin, PageRead,
    PageWrite, held_latches,
};
