//! P0-01 acceptance test: the reader loads every QT3 test set at the pinned
//! commit, and the test-case count matches the pinned catalog.
//!
//! Needs the suite fetched by `scripts/fetch-testdata.sh`. Without it the
//! test prints a notice and passes, unless `URDR_REQUIRE_TESTDATA` is set
//! (CI sets it), in which case missing data fails the test.

use std::collections::BTreeSet;

use urdr_qt3_runner::{
    Assertion, COMMIT_MARKER, Catalog, EnvironmentRef, Expected, QT3_COMMIT, Query, qt3_dir,
    testdata_required,
};

/// Number of `<test-case>` elements in the suite at [`QT3_COMMIT`].
/// Update it together with `qt3-commit.txt`.
const PINNED_TEST_CASES: usize = 31_821;
/// Number of test sets at [`QT3_COMMIT`].
const PINNED_TEST_SETS: usize = 428;

fn load() -> Option<Catalog> {
    let dir = qt3_dir();
    if !dir.join("catalog.xml").exists() {
        assert!(
            !testdata_required(),
            "QT3 suite not found in {}; run scripts/fetch-testdata.sh",
            dir.display()
        );
        eprintln!(
            "SKIPPED: QT3 suite not found in {}; run scripts/fetch-testdata.sh",
            dir.display()
        );
        return None;
    }
    let marker = std::fs::read_to_string(dir.join(COMMIT_MARKER)).unwrap_or_default();
    assert_eq!(
        marker.trim(),
        QT3_COMMIT,
        "QT3 suite in {} is not at the pinned commit; rerun scripts/fetch-testdata.sh",
        dir.display()
    );
    match Catalog::load(&dir) {
        Ok(c) => Some(c),
        Err(e) => panic!("failed to load the QT3 catalog: {e}"),
    }
}

#[test]
fn loads_every_test_set_with_pinned_count() {
    let Some(catalog) = load() else { return };
    assert_eq!(catalog.test_suite, "FOTS");
    assert_eq!(catalog.test_sets.len(), PINNED_TEST_SETS);
    assert_eq!(catalog.test_case_count(), PINNED_TEST_CASES);
}

#[test]
fn references_resolve() {
    let Some(catalog) = load() else { return };
    let mut names = BTreeSet::new();
    for set in &catalog.test_sets {
        for case in &set.test_cases {
            assert!(
                names.insert(&case.name),
                "duplicate test case {}",
                case.name
            );
            if let Some(env) = &case.environment {
                assert!(
                    catalog.resolve_environment(set, env).is_some(),
                    "{}: unknown environment {env:?}",
                    case.name
                );
            }
            if let Query::File(p) = &case.test {
                assert!(
                    p.exists(),
                    "{}: missing query file {}",
                    case.name,
                    p.display()
                );
            }
            // Module files are not checked: some error tests (for example
            // module-URIs-4, expecting XQST0059) name a module file that
            // does not exist in the suite.
        }
    }
}

#[test]
fn spot_checks() {
    let Some(catalog) = load() else { return };
    let abs = catalog
        .test_sets
        .iter()
        .find(|s| s.name == "fn-abs")
        .expect("fn-abs test set");
    let case = abs
        .test_cases
        .iter()
        .find(|c| c.name == "fn-abs-1")
        .expect("fn-abs-1");
    assert!(matches!(case.test, Query::Inline(ref q) if q.contains("abs")));
    // Every assertion kind and environment form appears somewhere.
    let mut kinds = BTreeSet::new();
    let mut inline_envs = 0;
    let mut file_xml = 0;
    fn walk(a: &Assertion, kinds: &mut BTreeSet<&'static str>, file_xml: &mut usize) {
        let k = match a {
            Assertion::AllOf(v) | Assertion::AnyOf(v) => {
                v.iter().for_each(|a| walk(a, kinds, file_xml));
                "group"
            }
            Assertion::Not(a) => {
                walk(a, kinds, file_xml);
                "not"
            }
            Assertion::AssertXml {
                expected: Expected::File(_),
                ..
            } => {
                *file_xml += 1;
                "assert-xml"
            }
            Assertion::AssertXml { .. } => "assert-xml",
            Assertion::Error(_) => "error",
            Assertion::AssertTrue => "assert-true",
            _ => "other",
        };
        kinds.insert(k);
    }
    for set in &catalog.test_sets {
        for case in &set.test_cases {
            walk(&case.result, &mut kinds, &mut file_xml);
            if matches!(case.environment, Some(EnvironmentRef::Inline(_))) {
                inline_envs += 1;
            }
        }
    }
    assert_eq!(kinds.len(), 6, "{kinds:?}");
    assert!(inline_envs > 0);
    assert!(file_xml > 0);
}
