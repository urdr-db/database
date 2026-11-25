//! Functions and Operators 3.1 (and 4.0 behind the version switch), EXPath modules.
//!
//! Layer: 5. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! So far this crate holds the signature table of the built-in functions,
//! which static analysis uses to resolve function calls and named function
//! references (`XPST0017`), and the arithmetic operators ([`ops`]). The
//! evaluator (`urdr-xq-exec`) depends on this crate and calls in
//! (maintainer's decision); function implementations follow family by
//! family (P1-05).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod builtins;
pub mod ft;
pub mod ops;
pub mod signatures;
mod temporal;
pub mod types;

pub use signatures::{
    BuiltinFunction, FILE_NAMESPACE, FT_NAMESPACE, Namespace, URDR_NAMESPACE, VALIDATE_NAMESPACE,
    XPATH_NAMESPACE, lookup,
};
