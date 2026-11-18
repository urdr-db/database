//! P0-09 acceptance: every applicable QT3 query tokenizes.
//!
//! Reads the QT3 suite from `$URDR_QT3_DIR`, or `testdata/qt3` at the workspace
//! root (fetched by `scripts/fetch-testdata.sh`, work package P0-01). A query may
//! fail to tokenize only with an error code the test expects.
//!
//! When the suite is not present the test reports that and passes, so that the
//! workspace builds before the harness lane lands; the QT3 runner (P0-02) runs
//! this check against the full suite in CI.

mod common;

use common::{qt3_dir, read_test_set, test_set_files};

#[test]
fn every_qt3_query_tokenizes() {
    let Some(root) = qt3_dir() else {
        eprintln!("QT3 suite not found; set URDR_QT3_DIR or run scripts/fetch-testdata.sh");
        return;
    };
    let mut total = 0usize;
    let mut failures = Vec::new();
    for file in test_set_files(&root) {
        for case in read_test_set(&file) {
            total += 1;
            if let Err(e) = urdr_xq_syntax::tokenize(&case.query, case.language) {
                if !case.expected_errors.iter().any(|c| c == e.code()) {
                    failures.push(format!("{}: {e}", case.name));
                }
            }
        }
    }
    eprintln!(
        "tokenized {total} QT3 queries, {} unexpected failures",
        failures.len()
    );
    assert!(total > 20_000, "only {total} test cases found");
    assert!(
        failures.is_empty(),
        "{} queries failed to tokenize:\n{}",
        failures.len(),
        failures
            .iter()
            .take(50)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
