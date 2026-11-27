//! XDM 3.1 data model: items, sequences, atomic values, node handles, maps and arrays.
//!
//! Layer: 1. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! # Design
//!
//! - **Values are owned and reference-counted.** Every value is cheap to clone
//!   (at most a reference-count increment) and may outlive the query that made it,
//!   so results can be streamed, cached or kept in sessions.
//! - **Nodes are handles.** A [`NodeHandle`] is a shared [`TreeSource`] plus a
//!   [`NodeKey`]. Stored documents and in-memory trees implement [`TreeSource`],
//!   and nodes from both can share one sequence.
//! - **Sequences are immutable.** [`Sequence`] stores zero or one item inline and
//!   longer sequences in a shared buffer; subsequences share that buffer.
//! - **Numbers are exact.** [`Integer`] and [`Decimal`] are unbounded, with an
//!   inline `i64` fast path.
//! - **Maps keep insertion order** and compare keys with `op:same-key` ([`MapKey`]).
//!
//! `PartialEq` on values is representation equality (same type, same value, nodes
//! by identity), useful for tests and caching. The XPath comparison operators
//! (`eq`, `=`, `deep-equal`) need casting and collations and live in higher layers.
//!
//! Lexical parsing, canonical output and casting of atomic values live in
//! `urdr-xsd-types`.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod annotation;
pub mod array;
pub mod atomic;
pub mod datetime;
pub mod error;
pub mod function;
pub mod ids;
pub mod item;
pub mod map;
pub mod node;
pub mod numeric;
pub mod place;
pub mod qname;
pub mod sent;
pub mod sequence;
pub mod untyped;

pub use annotation::{
    ContentVariety, MAX_SCHEMA_TYPES, RegisteredType, SchemaType, SchemaTypeId, TooManySchemaTypes,
    TypeAnnotation,
};
pub use array::XdmArray;
pub use atomic::{AtomicType, AtomicValue, Payload, PayloadKind, XS_NAMESPACE};
pub use datetime::{DateTime, Duration};
pub use error::{XdmError, XdmResult};
pub use function::{FunctionBody, FunctionItem, SentFunction, SentFunctionBody};
pub use ids::IdIndex;
pub use item::Item;
pub use map::{MapKey, XdmMap};
pub use node::{
    NodeHandle, NodeKey, NodeKind, Scan, ThreadBound, TreeId, TreeSource, UnparsedEntity,
    XML_NAMESPACE,
};
pub use numeric::{Decimal, Integer};
pub use place::{Place, PlaceScope, TreeMark};
pub use qname::QName;
pub use sent::{Crossed, Reading, Sending, SentArray, SentItem, SentMap, SentNode, SentSequence};
pub use sequence::{Sequence, SequenceBuilder, SequenceIdentity};
pub use untyped::strip_type_annotations;
