//! The XQUTS runner (U-00): reading the catalog, running states in order
//! on the same documents, grading, and the whole suite when it has been
//! fetched.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use urdr_qt3_runner::xquts::{
    Compare, UrdrXqutsProcessor, XQUTS_COMMIT, XqutsCatalog, XqutsRunOptions, XqutsStubProcessor,
    run_xquts_catalog, xquts_dir,
};
use urdr_qt3_runner::{COMMIT_MARKER, Outcome};

/// Number of test cases in the suite at [`XQUTS_COMMIT`]. Update it
/// together with `xquts-commit.txt`.
const PINNED_TEST_CASES: usize = 815;
/// Number of test groups that hold test cases at [`XQUTS_COMMIT`].
const PINNED_GROUPS: usize = 49;

fn mini_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xquts-mini")
}

fn outcomes(results: &[urdr_qt3_runner::SetResult]) -> HashMap<String, Outcome> {
    results
        .iter()
        .flat_map(|s| &s.cases)
        .map(|c| (c.name.clone(), c.outcome.clone()))
        .collect()
}

#[test]
fn reads_the_mini_catalog() {
    let catalog = XqutsCatalog::load(&mini_dir()).unwrap();
    let names: Vec<&str> = catalog.groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Toy", "Toy / Strict"]);
    assert_eq!(catalog.test_case_count(), 5);
    let strict = &catalog.groups[1];
    assert_eq!(strict.features.len(), 1);
    assert!(strict.features[0].supported);
    let insert = &catalog.groups[0].cases[0];
    assert_eq!(insert.states.len(), 2);
    assert!(
        insert.states[0]
            .query
            .ends_with("Queries/XQuery/T/insert.xq")
    );
    assert_eq!(insert.states[1].outputs[0].compare, Compare::Fragment);
    assert_eq!(insert.states[1].inputs[0].variable, "input-context");
    assert_eq!(catalog.groups[0].cases[1].states[0].errors, ["XUDY0027"]);
}

#[test]
fn runs_states_on_the_same_documents() {
    let catalog = XqutsCatalog::load(&mini_dir()).unwrap();
    let results = run_xquts_catalog(
        &catalog,
        &XqutsRunOptions::default(),
        &mut UrdrXqutsProcessor::new(),
    );
    let o = outcomes(&results);
    assert_eq!(o["toy-insert"], Outcome::Pass, "{:?}", o["toy-insert"]);
    assert_eq!(o["toy-error"], Outcome::Pass, "{:?}", o["toy-error"]);
    // Each case starts from the documents on disk.
    assert!(matches!(o["toy-wrong"], Outcome::Fail(_)));
    assert!(matches!(o["toy-schema"], Outcome::NotApplicable(_)));
    assert!(matches!(o["toy-strict"], Outcome::NotApplicable(_)));
}

#[test]
fn stub_fails_what_applies() {
    let catalog = XqutsCatalog::load(&mini_dir()).unwrap();
    let results = run_xquts_catalog(
        &catalog,
        &XqutsRunOptions::default(),
        &mut XqutsStubProcessor,
    );
    let o = outcomes(&results);
    for name in ["toy-insert", "toy-error", "toy-wrong"] {
        assert!(matches!(o[name], Outcome::Fail(_)), "{name}: {:?}", o[name]);
    }
}

/// The suite, if it has been fetched with `scripts/fetch-xquts.sh`. CI does
/// not fetch it yet, so a missing suite skips the test.
fn load_suite() -> Option<XqutsCatalog> {
    let dir = xquts_dir();
    if !dir.join("XQUTSCatalog.xml").exists() {
        eprintln!(
            "SKIPPED: XQUTS not found in {}; run scripts/fetch-xquts.sh",
            dir.display()
        );
        return None;
    }
    let marker = std::fs::read_to_string(dir.join(COMMIT_MARKER)).unwrap_or_default();
    assert_eq!(
        marker.trim(),
        XQUTS_COMMIT,
        "XQUTS in {} is not at the pinned commit; rerun scripts/fetch-xquts.sh",
        dir.display()
    );
    Some(XqutsCatalog::load(&dir).unwrap())
}

#[test]
fn loads_the_whole_suite_with_pinned_counts() {
    let Some(catalog) = load_suite() else { return };
    assert_eq!(catalog.groups.len(), PINNED_GROUPS);
    assert_eq!(catalog.test_case_count(), PINNED_TEST_CASES);
    let mut names = BTreeSet::new();
    for g in &catalog.groups {
        for case in &g.cases {
            assert!(
                names.insert(&case.name),
                "duplicate test case {}",
                case.name
            );
            for s in &case.states {
                assert!(
                    s.query.exists(),
                    "{}: missing {}",
                    case.name,
                    s.query.display()
                );
                for i in &s.inputs {
                    assert!(
                        catalog.sources.contains_key(&i.source),
                        "{}: unknown source {}",
                        case.name,
                        i.source
                    );
                }
            }
        }
    }
}

#[test]
fn stub_covers_the_whole_suite() {
    let Some(catalog) = load_suite() else { return };
    let results = run_xquts_catalog(
        &catalog,
        &XqutsRunOptions::default(),
        &mut XqutsStubProcessor,
    );
    let cases: Vec<_> = results.iter().flat_map(|s| &s.cases).collect();
    assert_eq!(cases.len(), PINNED_TEST_CASES);
    for c in cases {
        assert!(
            !matches!(c.outcome, Outcome::Error(_) | Outcome::Pass),
            "{}: {:?}",
            c.name,
            c.outcome
        );
    }
}
