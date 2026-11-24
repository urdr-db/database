//! The XQFTTS runner (FT-06): reading the catalog and its auxiliary
//! resources, grading (an unsupported-feature error never passes), and
//! the whole suite when it has been fetched.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use urdr_qt3_runner::xqftts::{
    AuxKind, Compare, UrdrXqfttsProcessor, XQFTTS_COMMIT, XqfttsCatalog, XqfttsRunOptions,
    XqfttsStubProcessor, run_xqftts_catalog, xqftts_dir,
};
use urdr_qt3_runner::{COMMIT_MARKER, Outcome, testdata_required};

/// Number of test cases in the suite at [`XQFTTS_COMMIT`]. Update it
/// together with `xqftts-commit.txt`.
const PINNED_TEST_CASES: usize = 692;
/// Number of test groups that hold test cases at [`XQFTTS_COMMIT`].
const PINNED_GROUPS: usize = 85;

fn mini_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xqftts-mini")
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
    let catalog = XqfttsCatalog::load(&mini_dir()).unwrap();
    let names: Vec<&str> = catalog.groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Toy", "Toy / Strict"]);
    assert_eq!(catalog.test_case_count(), 4);
    let count = &catalog.groups[0].cases[0];
    assert!(count.query.ends_with("Queries/XQuery/T/count.xq"));
    assert_eq!(count.inputs[0].variable, "input-context");
    assert_eq!(count.outputs[0].compare, Compare::Fragment);
    assert_eq!(catalog.groups[0].cases[1].errors, ["FOER0000"]);
    let strict = &catalog.groups[1].cases[0];
    assert_eq!(strict.context_item.as_deref(), Some("doc"));
    assert_eq!(strict.aux, ["sw", "missing", "english"]);
    assert_eq!(strict.errors, ["FTST0004"]);
    let sw = &catalog.resources["sw"];
    assert_eq!(sw.kind, AuxKind::StopWords);
    assert_eq!(sw.uri.as_deref(), Some("http://example.com/sw"));
    assert_eq!(catalog.resources["swdef"].uri.as_deref(), Some("##default"));
    assert_eq!(catalog.resources["missing"].kind, AuxKind::Thesaurus);
    assert_eq!(
        catalog.resources["english"].kind,
        AuxKind::StemmingDictionary
    );
}

#[test]
fn grades_the_mini_catalog() {
    let catalog = XqfttsCatalog::load(&mini_dir()).unwrap();
    let results = run_xqftts_catalog(
        &catalog,
        &XqfttsRunOptions::default(),
        &mut UrdrXqfttsProcessor::new(),
    );
    let o = outcomes(&results);
    for name in ["toy-count", "toy-error", "toy-stopwords"] {
        assert_eq!(o[name], Outcome::Pass, "{name}: {:?}", o[name]);
    }
    // FTST0004 says the processor lacks FTScope: never a pass, even when
    // the catalog lists it.
    let Outcome::Fail(why) = &o["toy-unsupported"] else {
        panic!("{:?}", o["toy-unsupported"]);
    };
    assert!(why.contains("unsupported-feature"), "{why}");
}

#[test]
fn stub_fails_everything() {
    let catalog = XqfttsCatalog::load(&mini_dir()).unwrap();
    let results = run_xqftts_catalog(
        &catalog,
        &XqfttsRunOptions::default(),
        &mut XqfttsStubProcessor,
    );
    for (name, o) in outcomes(&results) {
        assert!(matches!(o, Outcome::Fail(_)), "{name}: {o:?}");
    }
}

/// The suite, if it has been fetched with `scripts/fetch-xqftts.sh`
/// (which `scripts/fetch-testdata.sh` runs). A missing suite skips the
/// test, unless `URDR_REQUIRE_TESTDATA` is set, as in CI.
fn load_suite() -> Option<XqfttsCatalog> {
    let dir = xqftts_dir();
    if !dir.join("XQFTTSCatalog.xml").exists() {
        assert!(
            !testdata_required(),
            "XQFTTS not found in {}; run scripts/fetch-xqftts.sh",
            dir.display()
        );
        eprintln!(
            "SKIPPED: XQFTTS not found in {}; run scripts/fetch-xqftts.sh",
            dir.display()
        );
        return None;
    }
    let marker = std::fs::read_to_string(dir.join(COMMIT_MARKER)).unwrap_or_default();
    assert_eq!(
        marker.trim(),
        XQFTTS_COMMIT,
        "XQFTTS in {} is not at the pinned commit; rerun scripts/fetch-xqftts.sh",
        dir.display()
    );
    Some(XqfttsCatalog::load(&dir).unwrap())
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
            assert!(
                case.query.exists(),
                "{}: missing {}",
                case.name,
                case.query.display()
            );
            for source in case
                .inputs
                .iter()
                .map(|i| &i.source)
                .chain(&case.context_item)
            {
                assert!(
                    catalog.sources.contains_key(source),
                    "{}: unknown source {source}",
                    case.name
                );
            }
            for id in &case.aux {
                assert!(
                    catalog.resources.contains_key(id),
                    "{}: unknown resource {id}",
                    case.name
                );
            }
        }
    }
}

/// The share of applicable tests the engine must pass: FT-06's target.
/// CI fails when a change drops the engine below it. Unsupported-feature
/// errors never pass (decision `xqft-scoring`).
const MIN_PASS_RATE: f64 = 0.85;

#[test]
fn engine_passes_enough_of_the_suite() {
    let Some(catalog) = load_suite() else { return };
    // Deeply recursive test queries need more stack than a test thread
    // has, as in the `urdr-xqftts` binary.
    let results = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            run_xqftts_catalog(
                &catalog,
                &XqfttsRunOptions::default(),
                &mut UrdrXqfttsProcessor::new(),
            )
        })
        .unwrap()
        .join()
        .unwrap();
    let cases: Vec<_> = results.iter().flat_map(|s| &s.cases).collect();
    assert_eq!(cases.len(), PINNED_TEST_CASES);
    let (mut pass, mut applicable) = (0usize, 0usize);
    for c in cases {
        match &c.outcome {
            Outcome::Pass => pass += 1,
            Outcome::Fail(_) => {}
            Outcome::Error(why) => panic!("{}: harness error: {why}", c.name),
            Outcome::NotApplicable(_) => continue,
        }
        applicable += 1;
    }
    let rate = pass as f64 / applicable as f64;
    assert!(
        rate >= MIN_PASS_RATE,
        "{pass} of {applicable} applicable XQFTTS tests pass ({:.1}%), below {:.0}%",
        rate * 100.0,
        MIN_PASS_RATE * 100.0
    );
}
