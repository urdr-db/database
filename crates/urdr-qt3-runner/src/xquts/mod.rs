//! Runner for the XQuery Update Test Suite (XQUTS), from the
//! `LeoWoerteler/XQUTS` mirror of the W3C suite (U-00).
//!
//! The suite is not committed. `scripts/fetch-xquts.sh` downloads it at
//! the commit pinned in [`XQUTS_COMMIT`] into `testdata/xquts/`, and
//! [`XqutsCatalog::load`] reads it. [`run_xquts_catalog`] runs the
//! selected test cases against an [`XqutsProcessor`]; the reports are the
//! same as for QT3 ([`crate::write_suite_reports`]), with one report per
//! test group. The `urdr-xquts` binary does both from the command line.
//!
//! A test case has *states*, run in order on the same documents: an
//! updating query, then usually a query that reads the changed documents
//! and is compared with an expected result.

pub mod catalog;
pub mod run;
pub mod urdr;

use std::path::PathBuf;

pub use catalog::{
    Compare, FeatureDependency, XqutsCase, XqutsCatalog, XqutsGroup, XqutsInput, XqutsOutput,
    XqutsSchema, XqutsState,
};
pub use run::{
    STATIC_TYPING, XQUTS_FEATURES, XqutsProcessor, XqutsRequest, XqutsRunOptions,
    XqutsStubProcessor, run_xquts_case, run_xquts_catalog, select_xquts,
};
pub use urdr::UrdrXqutsProcessor;

/// The `LeoWoerteler/XQUTS` commit this runner is pinned to.
pub const XQUTS_COMMIT: &str = include_str!("../../xquts-commit.txt").trim_ascii();

/// Environment variable overriding where the suite lives.
pub const XQUTS_DIR_ENV: &str = "URDR_XQUTS_DIR";

/// Where XQUTS is expected: `$URDR_XQUTS_DIR`, or `testdata/xquts` at
/// the workspace root.
#[must_use]
pub fn xquts_dir() -> PathBuf {
    match std::env::var_os(XQUTS_DIR_ENV) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xquts"),
    }
}
