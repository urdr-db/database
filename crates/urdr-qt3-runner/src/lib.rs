//! Runner for the W3C QT3 conformance suite and other spec suites.
//!
//! The [`xslt`] module runs the W3C XSLT 3.0 test suite the same way, and
//! [`xquts`] the XQuery Update Test Suite and [`xqftts`] the XQuery Full
//! Text Test Suite.
//!
//! Layer: test. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! The suite is not committed. `scripts/fetch-testdata.sh` downloads it at
//! the commit pinned in [`QT3_COMMIT`] into `testdata/qt3/`, and
//! [`Catalog::load`] reads it.
//!
//! [`run_catalog`] runs the selected test cases against a [`Processor`]
//! and [`write_reports`] writes JSON and HTML reports per test set. The
//! `urdr-qt3` binary does both from the command line.
#![forbid(unsafe_code)]

pub mod catalog;
pub mod holdout;
pub mod report;
pub mod run;
pub mod spec;
pub mod urdr;
mod xml;
pub mod xqftts;
pub mod xquts;
pub mod xslt;

use std::num::NonZeroUsize;
use std::path::PathBuf;

pub use catalog::{
    Assertion, Catalog, CatalogError, Collation, Collection, DecimalFormat, Dependency,
    Environment, EnvironmentRef, Expected, Link, Module, Namespace, Param, Query, Resource, Schema,
    Source, TestCase, TestSet,
};
pub use holdout::{HOLDOUT_SEED_ENV, Selection, is_holdout, select};
pub use report::{Counts, Detail, RunInfo, write_reports, write_suite_reports};
pub use run::{
    CaseResult, Execution, Outcome, Processor, QueryValue, RunOptions, SetResult, StubProcessor,
    TestRequest, run_case, run_catalog,
};
pub use spec::{Spec, spec_matches};
pub use urdr::UrdrProcessor;

/// How many threads the query or transformation of a test may use
/// (`urdr_xq_exec::DynamicContext::cores`). The suites run as a query a
/// user sends runs, so a processor that was told nothing takes
/// [`Cores::engine_default`]; `--cores N` of the binaries says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cores(pub Option<NonZeroUsize>);

impl Cores {
    /// The option left off: a query runs as it did before a loop could
    /// run its turns on several threads.
    pub const OFF: Cores = Cores(None);

    /// What a host takes when nobody set a number
    /// ([`urdr_xq_exec::default_cores`]): the machine's cores, at most
    /// four, and off where the machine cannot say how many it has.
    #[must_use]
    pub fn engine_default() -> Self {
        Cores(urdr_xq_exec::default_cores())
    }

    /// The value of `--cores N`: `0` leaves the option off, and any
    /// other number is that many threads (`1` is one thread with the
    /// option on, which names the trees a query makes by their places).
    ///
    /// # Errors
    /// A value that is not a whole number.
    pub fn from_arg(value: &str) -> Result<Self, String> {
        let n: usize = value
            .parse()
            .map_err(|_| "--cores takes a number of threads, or 0 for off".to_owned())?;
        Ok(Cores(NonZeroUsize::new(n)))
    }
}

impl std::fmt::Display for Cores {
    /// `off`, or the number of threads: what a report says of its run.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(n) => write!(f, "{n}"),
            None => f.write_str("off"),
        }
    }
}

/// The `w3c/qt3tests` commit this runner is pinned to.
pub const QT3_COMMIT: &str = include_str!("../qt3-commit.txt").trim_ascii();

/// Environment variable overriding where the suite lives.
pub const QT3_DIR_ENV: &str = "URDR_QT3_DIR";

/// Environment variable that makes missing test data an error rather than a
/// skip. CI sets it.
pub const REQUIRE_TESTDATA_ENV: &str = "URDR_REQUIRE_TESTDATA";

/// Name of the marker file the fetch script writes with the commit it
/// fetched.
pub const COMMIT_MARKER: &str = ".urdr-commit";

/// Where the QT3 suite is expected: `$URDR_QT3_DIR`, or `testdata/qt3`
/// at the workspace root.
#[must_use]
pub fn qt3_dir() -> PathBuf {
    match std::env::var_os(QT3_DIR_ENV) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/qt3"),
    }
}

/// Whether missing test data must fail tests (true when
/// [`REQUIRE_TESTDATA_ENV`] is set to anything but `0`).
#[must_use]
pub fn testdata_required() -> bool {
    std::env::var(REQUIRE_TESTDATA_ENV).is_ok_and(|v| v != "0" && !v.is_empty())
}
