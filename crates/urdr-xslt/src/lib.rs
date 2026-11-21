//! XSLT 3.0 compiler and runtime on the shared XPath engine.
//!
//! Layer: 5. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! Stylesheets run on the same parser, analyzer, planner and evaluator as
//! XQuery (invariant 11): a stylesheet is compiled into the query tree
//! XQuery uses (decision `xslt-shared-engine`). Work package X-01
//! (`docs/work-packages/xslt.md`) reads stylesheets: [`read_stylesheet`]
//! loads the modules, does the static processing (`use-when`, static
//! parameters, shadow attributes, includes and imports), checks every
//! element against the XSLT 3.0 element syntax and parses every
//! expression, pattern, sequence type and attribute value template. Errors
//! carry W3C codes (`XTSE0010`, `XPST0003`...) and the place in the
//! stylesheet (invariant 13).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod analyze;
pub mod compile;
pub mod error;
pub mod names;
pub mod pattern;
pub mod static_eval;
pub mod tree;
pub mod xpath;

pub use compile::{
    CompileOptions, Declaration, FileLoader, Instr, ModuleLoader, Stylesheet, XslElement,
    read_stylesheet,
};
pub use error::{Location, XsltError};
