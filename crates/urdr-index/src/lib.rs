//! Index framework: path summary, name index, automatic path-value index, declared range indexes.
//!
//! Layer: 4. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! P1-14a: the [`PathIndex`], always on. A *path summary* gives every
//! distinct route from the document node down to an element or attribute
//! (`TEI/text/body/entry/@num`) a small number, its path ID. The index
//! files every element and attribute under its path ID, so a path query
//! reads exactly the nodes it needs. A name query such as `//lemma` reads
//! the summary for every path ending in `lemma` and merges their lists
//! (Martin's choice over a separate name index). Names match on namespace
//! URI and local name, never on prefix (invariant 22).
//!
//! The index is updated in the same transaction as the data (invariant 9):
//! the catalog calls [`PathIndex::add`] and [`PathIndex::remove`] next to
//! the node store, or [`PathIndex::edit`] for a new version of a document,
//! which writes only the entries of the nodes the edit touched ([`DocEdit`]). `docs/storage/indexes.md` describes the layout.
#![forbid(unsafe_code)]

pub mod check;
mod edit;
mod lists;
mod path;
pub mod pipeline;
mod range;
pub mod sort;
mod value;

pub use edit::{DocEdit, Reach};
pub use path::{
    IndexError, NameTest, NodeTest, PathEntries, PathId, PathIndex, PathStep, PathTable, Posting,
    Result, Step, StepAxis, StoredPaths, path_tally,
};
pub use range::{
    EvaluatorFactory, KeyEvaluator, KeyField, KeyType, MAX_KEYS_PER_NODE, MAX_STRING_KEY,
    RangeBuild, RangeEntries, RangeIndex, RangeIndexDef, RangeIndexHandle, RangeKeys, RangeParts,
    RangeRebuild, RangeWriter, SimpleKeyEvaluator, StoredRanges,
};
pub use value::{
    DocValues, HitValue, KeyForm, MAX_KEY_VALUE, REBUILD_MEMORY, StoredValues, ValueEntries,
    ValueHit, ValueIndex, ValueRebuild,
};
