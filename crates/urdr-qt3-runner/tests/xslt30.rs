//! The XSLT 3.0 suite runner: reading the catalog, grading, applicability
//! and reports, on a small fixture catalog; and the whole suite at the
//! pinned commit when it has been fetched (`scripts/fetch-xslt30.sh`).
//!
//! Without the suite the full-suite tests print a notice and pass, unless
//! `URDR_REQUIRE_TESTDATA` is set.

#![allow(clippy::unwrap_used)] // Tests may unwrap.

use std::any::Any;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use urdr_qt3_runner::xslt::{
    Initial, XSLT30_COMMIT, XsltAssertion, XsltCatalog, XsltEnvironmentRef, XsltProcessor,
    XsltRequest, XsltRun, XsltRunOptions, XsltStubProcessor, run_xslt_catalog, xslt30_dir,
};
use urdr_qt3_runner::{
    COMMIT_MARKER, Counts, Detail, Execution, Outcome, QueryValue, RunInfo, testdata_required,
    write_suite_reports,
};

/// Number of test cases the catalog lists at [`XSLT30_COMMIT`]. Update it
/// together with `xslt30-commit.txt`.
const PINNED_TEST_CASES: usize = 14_601;
/// Number of test sets the catalog lists at [`XSLT30_COMMIT`].
const PINNED_TEST_SETS: usize = 234;

fn mini_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xslt30-mini")
}

struct Text(String);

impl QueryValue for Text {
    fn count(&self) -> usize {
        1
    }
    fn as_boolean(&self) -> Option<bool> {
        None
    }
    fn string_value(&self) -> String {
        self.0.clone()
    }
    fn serialize(&self) -> Result<String, String> {
        Ok(self.0.clone())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn text(s: &str) -> Execution {
    Execution::Value(Box::new(Text(s.into())))
}

/// Understands the toy stylesheets in `fixtures/xslt30-mini` by file name.
struct FakeProcessor;

impl XsltProcessor for FakeProcessor {
    fn name(&self) -> String {
        "fake".into()
    }

    fn supports(&self, kind: &str, _value: &str) -> bool {
        kind != "feature"
    }

    fn transform(&mut self, request: &XsltRequest<'_>) -> XsltRun {
        let file = request.test_case.test.stylesheets[0]
            .file
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        match file.as_str() {
            "hello.xsl" => XsltRun {
                principal: text("hello"),
                result_documents: vec![("file:///tmp/out/a.xml".into(), text("A"))],
                messages: vec![text("other"), text("note")],
                warnings: Vec::new(),
            },
            "bad.xsl" => XsltRun::of(Execution::Error {
                code: "err:XTSE0090".into(),
                message: "unknown attribute".into(),
            }),
            _ => XsltRun::of(Execution::Unsupported("toy".into())),
        }
    }

    fn check(
        &mut self,
        _value: &dyn QueryValue,
        assertion: &XsltAssertion,
    ) -> Result<bool, String> {
        match assertion {
            XsltAssertion::Assert(c) => Ok(c.xpath == "my:ok()"
                && c.namespaces
                    .contains(&("my".into(), "http://example.com/my".into()))),
            other => Err(format!("cannot check {other:?}")),
        }
    }
}

fn outcome<'a>(results: &'a [urdr_qt3_runner::SetResult], name: &str) -> &'a Outcome {
    &results
        .iter()
        .flat_map(|s| &s.cases)
        .find(|c| c.name == name)
        .unwrap()
        .outcome
}

#[test]
fn reads_the_fixture_catalog() {
    let catalog = XsltCatalog::load(&mini_dir()).unwrap();
    assert_eq!(catalog.test_sets.len(), 1);
    let set = &catalog.test_sets[0];
    assert_eq!(set.test_cases.len(), 7);
    assert_eq!(set.dependencies[0].kind, "spec");
    let env = &set.environments[0];
    assert_eq!(env.sources.len(), 2);
    assert_eq!(env.sources[0].role.as_deref(), Some("."));
    assert!(env.sources[0].file.as_ref().unwrap().ends_with("toy.xml"));
    assert_eq!(env.sources[1].content.as_deref(), Some("<in/>"));
    assert_eq!(env.params[0].as_type.as_deref(), Some("xs:integer"));

    let hello = &set.test_cases[0];
    assert_eq!(
        hello.environment,
        Some(XsltEnvironmentRef::Named("doc".into()))
    );
    let Some(Initial::Template { name, params }) = &hello.test.initial else {
        panic!("expected an initial template");
    };
    assert_eq!(name, "t:main");
    assert!(params[0].tunnel);
    assert!(
        hello
            .test
            .namespaces
            .contains(&("t".into(), "http://example.com/t".into()))
    );

    let Some(Initial::Function { params, .. }) = &set.test_cases[3].test.initial else {
        panic!("expected an initial function");
    };
    assert_eq!(params[0].name, None);
}

#[test]
fn grades_the_fixture_catalog() {
    let catalog = XsltCatalog::load(&mini_dir()).unwrap();
    let results = run_xslt_catalog(&catalog, &XsltRunOptions::default(), &mut FakeProcessor);
    assert_eq!(outcome(&results, "toy-hello"), &Outcome::Pass);
    assert_eq!(outcome(&results, "toy-error"), &Outcome::Pass);
    assert!(matches!(outcome(&results, "toy-wrong"), Outcome::Fail(_)));
    assert_eq!(outcome(&results, "toy-assert"), &Outcome::Pass);
    assert!(matches!(
        outcome(&results, "toy-unsupported"),
        Outcome::Fail(why) if why.contains("not supported")
    ));
    assert!(matches!(
        outcome(&results, "toy-xslt20-only"),
        Outcome::NotApplicable(_)
    ));
    assert!(matches!(
        outcome(&results, "toy-streaming"),
        Outcome::NotApplicable(_)
    ));
}

#[test]
fn filters_cases_and_writes_reports() {
    let catalog = XsltCatalog::load(&mini_dir()).unwrap();
    let options = XsltRunOptions {
        cases: Some(BTreeSet::from(["toy-hello".to_owned()])),
        ..XsltRunOptions::default()
    };
    let results = run_xslt_catalog(&catalog, &options, &mut FakeProcessor);
    assert_eq!(results[0].cases.len(), 1);

    let dir = std::env::temp_dir().join(format!("urdr-xslt30-report-{}", std::process::id()));
    let info = RunInfo {
        processor: "fake".into(),
        spec: "XSLT30".into(),
        qt3_commit: "test".into(),
        selection: "all".into(),
        cores: None,
    };
    let totals = write_suite_reports(&dir, "XSLT 3.0", &info, &results, Detail::Full).unwrap();
    assert_eq!(totals.pass, 1);
    let index = std::fs::read_to_string(dir.join("index.html")).unwrap();
    assert!(index.contains("XSLT 3.0 conformance report"));
    assert!(
        std::fs::read_to_string(dir.join("toy.json"))
            .unwrap()
            .contains("toy-hello")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

fn load_suite() -> Option<XsltCatalog> {
    let dir = xslt30_dir();
    if !dir.join("catalog.xml").exists() {
        assert!(
            !testdata_required(),
            "XSLT 3.0 suite not found in {}; run scripts/fetch-xslt30.sh",
            dir.display()
        );
        eprintln!(
            "SKIPPED: XSLT 3.0 suite not found in {}; run scripts/fetch-xslt30.sh",
            dir.display()
        );
        return None;
    }
    let marker = std::fs::read_to_string(dir.join(COMMIT_MARKER)).unwrap_or_default();
    assert_eq!(
        marker.trim(),
        XSLT30_COMMIT,
        "XSLT 3.0 suite in {} is not at the pinned commit; rerun scripts/fetch-xslt30.sh",
        dir.display()
    );
    Some(XsltCatalog::load(&dir).unwrap())
}

#[test]
fn loads_the_whole_suite_with_pinned_counts() {
    let Some(catalog) = load_suite() else { return };
    assert_eq!(catalog.test_sets.len(), PINNED_TEST_SETS);
    assert_eq!(catalog.test_case_count(), PINNED_TEST_CASES);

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
            for s in &case.test.stylesheets {
                assert!(
                    s.file.exists(),
                    "{}: missing {}",
                    case.name,
                    s.file.display()
                );
            }
        }
    }
}

#[test]
fn stub_covers_the_whole_suite() {
    let Some(catalog) = load_suite() else { return };
    let results = run_xslt_catalog(&catalog, &XsltRunOptions::default(), &mut XsltStubProcessor);
    let mut totals = Counts::default();
    for set in &results {
        let c = Counts::of(set);
        totals.pass += c.pass;
        totals.fail += c.fail;
        totals.error += c.error;
        totals.not_applicable += c.not_applicable;
    }
    assert_eq!(totals.total(), PINNED_TEST_CASES);
    assert_eq!(totals.pass, 0, "the stub must not pass anything");
    assert_eq!(totals.error, 0, "the harness must not break");
    // The XSLT 2.0-only tests (1,098) and those needing features not
    // offered (XML 1.1, disabling output escaping...) do not apply.
    assert!(totals.not_applicable > 1_000, "{totals:?}");
}
