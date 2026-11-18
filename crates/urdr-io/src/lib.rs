//! Platform I/O for the storage engine.
//!
//! All database file I/O goes through this crate (ARCHITECTURE.md
//! invariant 4). It defines the [`Fs`] and [`File`] traits, which the
//! write-ahead log and page store use and which `urdr-sim` implements with a
//! simulated disk, plus the portable thread-pool backend [`PoolFs`].
//!
//! Design (see `docs/storage/io.md`):
//! - Buffers are owned: an I/O call takes an [`IoBuf`] and returns it on
//!   completion, which stays sound when a future is dropped mid-operation.
//! - Offsets and lengths are multiples of [`IO_ALIGN`] so the same code works
//!   with direct I/O on every platform.
//! - A failed durable flush poisons the file; recovery replays the WAL.
//!
//! Layer: 3. See `ARCHITECTURE.md` for what this crate may depend on.
#![deny(unsafe_op_in_unsafe_fn)]
// This crate is on the unsafe allowlist in `layers.txt`. Every `unsafe` block
// needs a `// SAFETY:` comment and must be covered by fuzz or simulation tests.

mod buf;
mod file;
#[cfg(windows)]
mod iocp;
mod oneshot;
mod platform;
mod pool;
#[cfg(feature = "testsuite")]
pub mod testsuite;
#[cfg(target_os = "linux")]
mod uring;

pub use buf::{IO_ALIGN, IoBuf};
pub use file::{BufResult, DirectIo, File, Fs, OpenOptions, check_aligned, poisoned_error};
#[cfg(windows)]
pub use iocp::{IocpFile, IocpFs};
pub use pool::{PoolFile, PoolFs};
#[cfg(target_os = "linux")]
pub use uring::{UringFile, UringFs};
