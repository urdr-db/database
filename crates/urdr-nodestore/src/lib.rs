//! XML node encoding with stable ORDPATH-style node IDs, name pool and document storage.
//!
//! Layer: 4. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! - [`ordpath`]: node labels whose byte order is document order (P1-11).
//! - [`NodeStore`]: documents stored as chunks of records in versioned
//!   B+trees, with a chunk directory keyed by label (P1-12, decision 25).
//! - [`StoredDocument`]: a document read for one snapshot; implements
//!   [`urdr_xdm::TreeSource`] and gives back the exact parser events it was
//!   stored from (invariant 21).
//!
//! `docs/storage/nodestore.md` describes the layout.
#![forbid(unsafe_code)]

mod around;
mod build;
mod doc;
mod edit;
mod error;
mod names;
pub mod ordpath;
pub mod record;
mod store;
mod version;

pub use doc::{RecordEvents, StoredDocument};
pub use edit::Changes;
pub use error::{NodeStoreError, Result};
pub use names::Name;
pub use ordpath::{OrdPath, OrdPathError};
pub use store::{
    CHUNK_TARGET, ChunkCursor, DocStats, DocWriter, EncodedDocument, EncodedPartial, NameTable,
    NewVersion, NodeStore, PART_SIZE, ParsedDocument, RecordBatch, StreamParser,
};
