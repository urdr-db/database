//! XML node encoding with stable ORDPATH-style node IDs, name pool and document storage.
//!
//! Layer: 4. See `ARCHITECTURE.md` for what this crate may depend on.
#![forbid(unsafe_code)]

pub mod ordpath;

pub use ordpath::{OrdPath, OrdPathError};
