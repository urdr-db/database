//! Validation: XSD 1.1, RELAX NG, Schematron and DTD.
//!
//! Layer: 2. See `ARCHITECTURE.md` for what this crate may depend on.
#![forbid(unsafe_code)]

pub mod check;
pub mod dtd;
pub mod outline;
pub mod rng;
pub mod schematron;
pub mod xpath;
pub mod xsd;
