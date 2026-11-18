//! Functions and Operators 3.1 (and 4.0 behind the version switch), EXPath modules.
//!
//! Layer: 5. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! So far this crate holds the signature table of the built-in functions,
//! which static analysis uses to resolve function calls and named function
//! references (`XPST0017`). Implementations follow with the evaluator.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod signatures;

pub use signatures::{BuiltinFunction, Namespace, lookup};
