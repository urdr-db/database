//! Runner for the W3C XQuery and XPath Full Text 1.0 Test Suite
//! (XQFTTS), from the `LeoWoerteler/XQFTTS` mirror of the W3C suite
//! (FT-06).
//!
//! The suite is not committed. `scripts/fetch-xqftts.sh` downloads it at
//! the commit pinned in [`XQFTTS_COMMIT`] into `testdata/xqftts/`, and
//! [`XqfttsCatalog::load`] reads it. [`run_xqftts_catalog`] runs the
//! selected test cases against an [`XqfttsProcessor`]; the reports are
//! the same as for QT3 ([`crate::write_suite_reports`]), with one report
//! per test group. The `urdr-xqftts` binary does both from the command
//! line. See `docs/testing/xqftts.md`.

pub mod catalog;
pub mod run;
pub mod urdr;

use std::path::PathBuf;

pub use catalog::{
    AuxKind, AuxResource, Compare, XqfttsCase, XqfttsCatalog, XqfttsGroup, XqfttsInput,
    XqfttsOutput,
};
pub use run::{
    UNSUPPORTED_FEATURE_ERRORS, XqfttsProcessor, XqfttsRequest, XqfttsRunOptions,
    XqfttsStubProcessor, run_xqftts_case, run_xqftts_catalog, select_xqftts,
};
pub use urdr::UrdrXqfttsProcessor;

/// The `LeoWoerteler/XQFTTS` commit this runner is pinned to.
pub const XQFTTS_COMMIT: &str = include_str!("../../xqftts-commit.txt").trim_ascii();

/// Environment variable overriding where the suite lives.
pub const XQFTTS_DIR_ENV: &str = "URDR_XQFTTS_DIR";

/// Where XQFTTS is expected: `$URDR_XQFTTS_DIR`, or `testdata/xqftts`
/// at the workspace root.
#[must_use]
pub fn xqftts_dir() -> PathBuf {
    match std::env::var_os(XQFTTS_DIR_ENV) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xqftts"),
    }
}
