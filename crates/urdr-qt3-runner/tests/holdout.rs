//! P0-03 acceptance tests: the runner reports on the visible set or the
//! holdout, holdout reports reveal no test names, and the split covers the
//! suite without overlap.

#![allow(clippy::unwrap_used)] // Tests may unwrap.

use std::path::Path;

use urdr_qt3_runner::{
    Catalog, Detail, RunInfo, RunOptions, Selection, Spec, StubProcessor, qt3_dir, run_catalog,
    select, testdata_required, write_reports,
};

/// A stand-in for the CI secret. The real seed is never in the repository.
const TEST_SEED: &str = "test-seed-for-unit-tests-only";

fn info(selection: Selection) -> RunInfo {
    RunInfo {
        processor: "stub".into(),
        spec: "XQ31".into(),
        qt3_commit: "test".into(),
        selection: selection.to_string(),
        cores: None,
    }
}

fn fixture() -> Catalog {
    Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mini")).unwrap()
}

#[test]
fn visible_and_holdout_need_a_seed() {
    let c = fixture();
    assert_eq!(select(&c, Selection::All, None), Ok(None));
    assert!(select(&c, Selection::Visible, None).is_err());
    assert!(select(&c, Selection::Holdout, None).is_err());
}

#[test]
fn holdout_report_has_counts_only() {
    let c = fixture();
    let names: Vec<String> = c.test_sets[0]
        .test_cases
        .iter()
        .map(|t| t.name.clone())
        .collect();
    let mut options = RunOptions::new(Spec::XQ31);
    // Use every fixture case so the report is not empty, whatever the split.
    options.cases = Some(names.iter().cloned().collect());
    let results = run_catalog(&c, &options, &mut StubProcessor);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("holdout-report");
    let _ = std::fs::remove_dir_all(&dir);
    let totals = write_reports(
        &dir,
        &info(Selection::Holdout),
        &results,
        Detail::CountsOnly,
    )
    .unwrap();
    assert_eq!(totals.total(), names.len());
    for entry in std::fs::read_dir(&dir).unwrap() {
        let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        for n in &names {
            assert!(
                !text.contains(n.as_str()),
                "holdout report leaks test name {n}"
            );
        }
    }
}

#[test]
fn split_partitions_the_suite() {
    let dir = qt3_dir();
    if !dir.join("catalog.xml").exists() {
        assert!(
            !testdata_required(),
            "QT3 suite not found in {}",
            dir.display()
        );
        eprintln!("SKIPPED: QT3 suite not found; run scripts/fetch-testdata.sh");
        return;
    }
    let c = Catalog::load(&dir).unwrap();
    let visible = select(&c, Selection::Visible, Some(TEST_SEED))
        .unwrap()
        .unwrap();
    let holdout = select(&c, Selection::Holdout, Some(TEST_SEED))
        .unwrap()
        .unwrap();
    assert!(visible.is_disjoint(&holdout));
    assert_eq!(visible.len() + holdout.len(), c.test_case_count());
    let share = holdout.len() as f64 / c.test_case_count() as f64;
    assert!((0.09..0.11).contains(&share), "holdout share {share}");

    let mut options = RunOptions::new(Spec::XQ31);
    options.cases = Some(holdout.clone());
    let results = run_catalog(&c, &options, &mut StubProcessor);
    let ran: usize = results.iter().map(|s| s.cases.len()).sum();
    assert_eq!(ran, holdout.len());
}
