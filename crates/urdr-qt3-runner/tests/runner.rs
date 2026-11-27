//! P0-02 acceptance tests: grading, filtering and reports, on a small
//! fixture catalog, and a complete report from the stub processor over the
//! full suite when it is available.

#![allow(clippy::unwrap_used)] // Tests may unwrap.

use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use urdr_qt3_runner::{
    Assertion, Catalog, Cores, Detail, Execution, Outcome, Processor, QueryValue, RunInfo,
    RunOptions, Spec, StubProcessor, TestRequest, qt3_dir, run_catalog, testdata_required,
    write_reports,
};

/// A value made of `count` items whose string value is `text`.
struct FakeValue {
    count: usize,
    boolean: Option<bool>,
    text: String,
}

impl QueryValue for FakeValue {
    fn count(&self) -> usize {
        self.count
    }
    fn as_boolean(&self) -> Option<bool> {
        self.boolean
    }
    fn string_value(&self) -> String {
        self.text.clone()
    }
    fn serialize(&self) -> Result<String, String> {
        Ok(self.text.clone())
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Understands the toy queries in `fixtures/mini`.
struct FakeProcessor;

impl Processor for FakeProcessor {
    fn name(&self) -> String {
        "fake".into()
    }

    fn supports(&self, kind: &str, value: &str) -> bool {
        kind == "feature" && value == "schemaImport"
    }

    fn execute(&mut self, request: &TestRequest<'_>) -> Execution {
        let q = request.query.as_str();
        let value = |count, boolean, text: &str| {
            Execution::Value(Box::new(FakeValue {
                count,
                boolean,
                text: text.into(),
            }))
        };
        if q == "true" {
            value(1, Some(true), "true")
        } else if q == "panic" {
            panic!("fake processor panic");
        } else if let Some(n) = q.strip_prefix("items:") {
            let n: usize = n.parse().unwrap();
            value(n, None, &n.to_string())
        } else if let Some(code) = q.strip_prefix("error:") {
            Execution::Error {
                code: code.into(),
                message: "fake".into(),
            }
        } else if let Some(s) = q.strip_prefix("string:") {
            value(1, None, s)
        } else {
            Execution::Unsupported(q.into())
        }
    }

    fn check(&mut self, value: &dyn QueryValue, assertion: &Assertion) -> Result<bool, String> {
        let v = value.as_any().downcast_ref::<FakeValue>().unwrap();
        match assertion {
            Assertion::AssertEq(e) => Ok(e.trim() == v.text),
            other => Err(format!("fake cannot check {other:?}")),
        }
    }
}

fn mini() -> Catalog {
    Catalog::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mini")).unwrap()
}

fn outcomes(spec: Spec, p: &mut dyn Processor) -> BTreeMap<String, Outcome> {
    let results = run_catalog(&mini(), &RunOptions::new(spec), p);
    results
        .into_iter()
        .flat_map(|s| s.cases)
        .map(|c| (c.name, c.outcome))
        .collect()
}

#[test]
fn grades_fixture_cases() {
    let o = outcomes(Spec::XQ31, &mut FakeProcessor);
    let label = |n: &str| o[n].label();
    assert_eq!(label("true-pass"), "pass");
    assert_eq!(label("count-fail"), "fail");
    assert_eq!(label("error-pass"), "pass");
    assert_eq!(label("error-wildcard"), "pass");
    assert_eq!(label("string-normalised"), "pass");
    assert_eq!(label("xpath-check"), "pass");
    assert_eq!(label("xpath-check-fails"), "fail");
    assert_eq!(label("needs-feature"), "pass");
    assert_eq!(label("needs-missing-feature"), "pass");
    assert_eq!(label("xquery-only-old"), "n/a");
    assert_eq!(label("panics"), "error");
    assert!(matches!(&o["panics"], Outcome::Error(r) if r.contains("fake processor panic")));
}

#[test]
fn spec_filter_applies_to_set_dependencies() {
    let o = outcomes(Spec::XP30, &mut FakeProcessor);
    assert!(o.values().all(|x| x.label() == "n/a"), "{o:?}");
}

#[test]
fn stub_fails_everything_applicable() {
    let o = outcomes(Spec::XQ31, &mut StubProcessor);
    assert_eq!(o.len(), 11);
    for (name, outcome) in &o {
        match name.as_str() {
            // Stub supports no features, so this one does not apply.
            "needs-feature" | "xquery-only-old" => assert_eq!(outcome.label(), "n/a"),
            _ => assert_eq!(outcome.label(), "fail", "{name}"),
        }
    }
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn info(processor: &str) -> RunInfo {
    RunInfo {
        processor: processor.into(),
        spec: "XQ31".into(),
        qt3_commit: "test".into(),
        selection: "all".into(),
        cores: Some(Cores::OFF.to_string()),
    }
}

#[test]
fn writes_json_and_html_per_set() {
    let results = run_catalog(&mini(), &RunOptions::new(Spec::XQ31), &mut FakeProcessor);
    let dir = scratch_dir("mini-report");
    let totals = write_reports(&dir, &info("fake"), &results, Detail::Full).unwrap();
    assert_eq!(totals.total(), 11);
    for f in ["index.html", "index.json", "mini.html", "mini.json"] {
        assert!(dir.join(f).exists(), "{f} missing");
    }
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("mini.json")).unwrap()).unwrap();
    assert_eq!(json["cases"].as_array().unwrap().len(), 11);
    assert_eq!(json["counts"]["pass"], totals.pass);
    let html = std::fs::read_to_string(dir.join("mini.html")).unwrap();
    assert!(html.contains("count-fail"));
    // Every report says how many threads a query of the run could use.
    assert_eq!(json["run"]["cores"], "off");
    assert!(html.contains("Tests: all · Cores: off · "), "{html}");
    let index = std::fs::read_to_string(dir.join("index.html")).unwrap();
    assert!(index.contains("Tests: all · Cores: off · "), "{index}");
    // And nothing where the runner does not decide it.
    let unknown = RunInfo {
        cores: None,
        ..info("fake")
    };
    let dir = scratch_dir("mini-report-no-cores");
    write_reports(&dir, &unknown, &results, Detail::Full).unwrap();
    let index = std::fs::read_to_string(dir.join("index.html")).unwrap();
    assert!(!index.contains("Cores"), "{index}");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("index.json")).unwrap()).unwrap();
    assert!(json["run"].get("cores").is_none());
}

#[test]
fn cores_are_read_from_the_command_line() {
    assert_eq!(Cores::from_arg("0"), Ok(Cores::OFF));
    assert_eq!(Cores::from_arg("0").unwrap().to_string(), "off");
    let three = Cores::from_arg("3").unwrap();
    assert_eq!(three.0.map(std::num::NonZeroUsize::get), Some(3));
    assert_eq!(three.to_string(), "3");
    assert!(Cores::from_arg("many").is_err());
    assert!(Cores::from_arg("-1").is_err());
    // Told nothing, a processor takes what the engine's hosts take.
    assert_eq!(Cores::engine_default().0, urdr_xq_exec::default_cores());
}

#[test]
fn stub_report_covers_the_whole_suite() {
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
    let catalog = Catalog::load(&dir).unwrap();
    let results = run_catalog(&catalog, &RunOptions::new(Spec::XQ31), &mut StubProcessor);
    assert_eq!(results.len(), catalog.test_sets.len());
    let out = scratch_dir("stub-report");
    let totals = write_reports(&out, &info("stub"), &results, Detail::Full).unwrap();
    assert_eq!(totals.total(), catalog.test_case_count());
    assert_eq!(totals.pass, 0);
    assert_eq!(totals.error, 0, "the harness itself must not error");
    for set in &catalog.test_sets {
        assert!(out.join(format!("{}.json", set.name)).exists());
        assert!(out.join(format!("{}.html", set.name)).exists());
    }
}
