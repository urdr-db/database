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
//!
//! Work package X-02 runs stylesheets: [`generate`] turns a stylesheet
//! into an XQuery module (templates and modes become functions), and
//! [`transform`] analyzes, plans and evaluates it. [`parse_source`]
//! builds source documents with the stylesheet's `xsl:strip-space` rules.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod analyze;
pub mod cache;
pub mod call;
pub mod compile;
pub mod error;
pub mod generate;
pub mod host;
pub mod names;
pub mod output;
pub mod package;
pub mod pattern;
pub mod rebuilt;
mod schema;
pub mod space;
pub mod static_eval;
pub mod stream;
pub mod streamability;
pub mod transform;
pub mod tree;
pub mod xpath;

pub use cache::{Compiled, StylesheetCache};
pub use call::{TransformHost, call_transform, call_transform_kept};
pub use compile::{
    CompileOptions, Declaration, FileLoader, Instr, ModuleLoader, Stylesheet, XslElement,
    read_stylesheet,
};
pub use error::{Location, XsltError};
pub use generate::Entry;
pub use package::{Component, ComponentId, ComponentKind, PackageLoader, Visibility};
pub use rebuilt::rebuild_documents;
pub use space::{SimpleContent, SpaceRules, parse_source, parse_source_on, parse_validated_source};
pub use transform::{
    Messages, Note, PackageDocuments, Prepared, ResultDocument, TransformOptions, TransformResult,
    prepare, result_tree, run, run_kept, transform,
};
