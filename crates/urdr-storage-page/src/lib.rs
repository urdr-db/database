//! Custom page store: page layout, checksums, free-space management, on-disk format versioning.
//!
//! Layer: 3. See `ARCHITECTURE.md` for what this crate may depend on.
#![deny(unsafe_op_in_unsafe_fn)]
// This crate is on the unsafe allowlist in `layers.txt`. Every `unsafe` block
// needs a `// SAFETY:` comment and must be covered by fuzz or simulation tests.
