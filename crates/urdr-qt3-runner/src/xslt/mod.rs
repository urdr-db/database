//! Runner for the W3C XSLT 3.0 test suite (`w3c/xslt30-test`).
//!
//! The suite is not committed. `scripts/fetch-xslt30.sh` downloads it at
//! the commit pinned in [`XSLT30_COMMIT`] into `testdata/xslt30/`, and
//! [`XsltCatalog::load`] reads it. [`run_xslt_catalog`] runs the selected
//! test cases against an [`XsltProcessor`]; the reports are the same as
//! for QT3 ([`crate::write_suite_reports`]). The `urdr-xslt30` binary does
//! both from the command line.

pub mod catalog;
pub mod run;
pub mod urdr;

use std::path::PathBuf;

pub use catalog::{
    Initial, Output, PackageRef, Stylesheet, Transformation, XPathCheck, XsltAssertion,
    XsltCatalog, XsltCollection, XsltEnvironment, XsltEnvironmentRef, XsltParam, XsltResource,
    XsltSchema, XsltSource, XsltTestCase, XsltTestSet,
};
pub use run::{
    TARGET_FEATURES, XsltProcessor, XsltRequest, XsltRun, XsltRunOptions, XsltStubProcessor,
    run_xslt_case, run_xslt_catalog, select_xslt, xslt_spec_matches,
};
pub use urdr::UrdrXsltProcessor;

/// The `w3c/xslt30-test` commit this runner is pinned to.
pub const XSLT30_COMMIT: &str = include_str!("../../xslt30-commit.txt").trim_ascii();

/// Environment variable overriding where the suite lives.
pub const XSLT30_DIR_ENV: &str = "URDR_XSLT30_DIR";

/// Where the XSLT 3.0 suite is expected: `$URDR_XSLT30_DIR`, or
/// `testdata/xslt30` at the workspace root.
#[must_use]
pub fn xslt30_dir() -> PathBuf {
    match std::env::var_os(XSLT30_DIR_ENV) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xslt30"),
    }
}
