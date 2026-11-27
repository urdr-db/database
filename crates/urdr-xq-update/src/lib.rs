//! XQuery Update Facility 3.0: pending update lists and copy-modify.
//!
//! Layer: 5. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! An updating query does not change anything while it runs. It collects
//! *update primitives* (insert these nodes here, delete that node, rename
//! this one) in a [`PendingUpdates`] list, the XQUF "pending update list",
//! and only when it has finished are they checked and applied together
//! (`upd:applyUpdates`). The query therefore never sees its own changes,
//! and a failed check leaves everything as it was.
//!
//! This crate holds the list, its checks (`XUDY0015`, `XUDY0016`,
//! `XUDY0017`, `XUDY0023`, `XUDY0024`, `XUDY0031`) and [`apply`], which
//! applies a list to in-memory trees by building a changed copy of each
//! touched tree (`XUDY0021`). Trees are immutable, so "changing" a tree
//! means building its next version; the caller swaps it in. Stored
//! documents keep markup that XDM does not model (invariant 21), so the
//! node store applies the same edits to its own records instead
//! ([`PendingUpdates::edits`] gives them per tree).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod apply;
mod error;
mod pul;
mod typed;

pub use apply::{Applied, DocumentVersion, apply, document_version, rebuild};
pub use error::UpdateError;
pub use pul::{
    InsertPlace, NodeEdits, PendingUpdates, Primitive, Revalidate, Revalidation, SentUpdates,
    TreeEdits,
};
