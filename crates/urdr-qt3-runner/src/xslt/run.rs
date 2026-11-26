//! Running XSLT test cases against an [`XsltProcessor`] and grading the
//! results.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use crate::catalog::Dependency;
use crate::holdout::{HOLDOUT_SEED_ENV, Selection, is_holdout};
use crate::run::{CaseResult, Execution, Outcome, QueryValue, SetResult};

use super::catalog::{XsltAssertion, XsltCatalog, XsltEnvironment, XsltTestCase, XsltTestSet};

/// The XSLT version this runner tests, as written in `spec` dependencies.
pub const XSLT_VERSION: u32 = 30;

/// Whether a `spec` dependency such as `XSLT10+` or `XSLT20 XSLT30`
/// includes XSLT 3.0. Space-separated values are alternatives; a trailing
/// `+` means "this version or later".
#[must_use]
pub fn xslt_spec_matches(value: &str) -> bool {
    value.split_whitespace().any(|token| {
        let (code, or_later) = match token.strip_suffix('+') {
            Some(c) => (c, true),
            None => (token, false),
        };
        let Some(version) = code
            .strip_prefix("XSLT")
            .and_then(|v| v.parse::<u32>().ok())
        else {
            return false;
        };
        version == XSLT_VERSION || (or_later && version <= XSLT_VERSION)
    })
}

/// Everything a processor needs to run one test case.
#[derive(Debug)]
pub struct XsltRequest<'a> {
    /// The whole catalog.
    pub catalog: &'a XsltCatalog,
    /// The test set.
    pub test_set: &'a XsltTestSet,
    /// The test case.
    pub test_case: &'a XsltTestCase,
    /// The resolved environment, if the test has one.
    pub environment: Option<&'a XsltEnvironment>,
}

/// What a transformation produced.
#[derive(Debug)]
pub struct XsltRun {
    /// The principal result, or the error the transformation raised.
    pub principal: Execution,
    /// Secondary result documents (`xsl:result-document`) by the `href`
    /// they were written with.
    pub result_documents: Vec<(String, Execution)>,
    /// `xsl:message` output, each message as a document.
    pub messages: Vec<Execution>,
    /// Warnings the processor reported.
    pub warnings: Vec<String>,
}

impl XsltRun {
    /// A run that only has a principal outcome.
    #[must_use]
    pub fn of(principal: Execution) -> XsltRun {
        XsltRun {
            principal,
            result_documents: Vec::new(),
            messages: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// An XSLT processor under test.
pub trait XsltProcessor {
    /// Name shown in reports.
    fn name(&self) -> String;

    /// Whether a non-`spec` dependency (`feature`, `year_component_values`,
    /// ...) is met, ignoring `satisfied`. The runner applies
    /// `satisfied="false"`.
    fn supports(&self, kind: &str, value: &str) -> bool;

    /// Whether the processor can run a test both with and without this
    /// feature, choosing per test (as XML 1.1 is): a dependency on it is
    /// then met whether or not it is `satisfied`.
    fn switchable(&self, kind: &str, value: &str) -> bool {
        let _ = (kind, value);
        false
    }

    /// Runs one transformation.
    fn transform(&mut self, request: &XsltRequest<'_>) -> XsltRun;

    /// Evaluates an assertion the runner cannot check itself: the XPath
    /// ones (`assert`, `assert-eq`, `assert-deep-eq`, `assert-count`,
    /// `assert-type`), `assert-xml`, `serialization-matches`,
    /// `assert-serialization` and `assert-posture-and-sweep`. `value` is
    /// the result being checked: the principal result, a result document
    /// or a message.
    ///
    /// # Errors
    /// Why the assertion could not be evaluated.
    fn check(&mut self, value: &dyn QueryValue, assertion: &XsltAssertion) -> Result<bool, String>;
}

/// Which tests to run.
#[derive(Debug, Clone, Default)]
pub struct XsltRunOptions {
    /// Only test sets whose name starts with one of these (all if empty).
    pub set_prefixes: Vec<String>,
    /// Only these test cases (all if `None`). Used for the holdout split.
    pub cases: Option<BTreeSet<String>>,
    /// Time for the whole run: once spent, the remaining cases count as
    /// errors.
    pub budget: Option<Duration>,
    /// Cases that take longer than this are named on stderr.
    pub report_slow: Option<Duration>,
}

/// Why a test does not apply, or `None` if it does.
fn not_applicable(deps: &[&Dependency], processor: &dyn XsltProcessor) -> Option<String> {
    for d in deps {
        let met = if d.kind == "spec" {
            xslt_spec_matches(&d.value)
        } else if d
            .value
            .split_whitespace()
            .any(|v| processor.switchable(&d.kind, v))
        {
            d.satisfied
        } else if d.value.is_empty() {
            processor.supports(&d.kind, "")
        } else {
            d.value
                .split_whitespace()
                .any(|v| processor.supports(&d.kind, v))
        };
        if met != d.satisfied {
            let neg = if d.satisfied { "" } else { "not " };
            return Some(format!("requires {neg}{} {}", d.kind, d.value));
        }
    }
    None
}

/// Error codes match on local name; `*` matches any error.
fn error_matches(expected: &str, actual: &str) -> bool {
    fn local(code: &str) -> &str {
        let code = code.rsplit('}').next().unwrap_or(code);
        code.rsplit(':').next().unwrap_or(code)
    }
    expected == "*" || local(expected) == local(actual)
}

fn normalize_space(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

type Graded = Result<Result<(), String>, String>;

/// Grades a whole run against an assertion. `Ok(Err(reason))` is a
/// failed check; `Err` means the check could not be performed.
fn grade(processor: &mut dyn XsltProcessor, run: &XsltRun, assertion: &XsltAssertion) -> Graded {
    match assertion {
        XsltAssertion::AllOf(list) => {
            for a in list {
                let r = grade(processor, run, a)?;
                if r.is_err() {
                    return Ok(r);
                }
            }
            Ok(Ok(()))
        }
        XsltAssertion::AnyOf(list) => {
            let mut reasons = Vec::new();
            for a in list {
                match grade(processor, run, a)? {
                    Ok(()) => return Ok(Ok(())),
                    Err(why) => reasons.push(why),
                }
            }
            Ok(Err(format!("none of: {}", reasons.join("; "))))
        }
        XsltAssertion::Not(a) => Ok(match grade(processor, run, a)? {
            Ok(()) => Err("negated assertion held".into()),
            Err(_) => Ok(()),
        }),
        XsltAssertion::AssertResultDocument { uri, assertion } => {
            let doc = run
                .result_documents
                .iter()
                .find(|(href, _)| href == uri || href.ends_with(&format!("/{uri}")));
            match doc {
                Some((_, execution)) => grade_execution(processor, execution, assertion),
                None => Ok(Err(format!("no result document {uri}"))),
            }
        }
        XsltAssertion::AssertMessage(inner) => {
            for m in &run.messages {
                if grade_execution(processor, m, inner)?.is_ok() {
                    return Ok(Ok(()));
                }
            }
            Ok(Err("no message satisfies the assertion".into()))
        }
        XsltAssertion::AssertWarning => Ok(if run.warnings.is_empty() {
            Err("expected a warning".into())
        } else {
            Ok(())
        }),
        other => grade_execution(processor, &run.principal, other),
    }
}

/// Grades one result (principal, result document or message).
fn grade_execution(
    processor: &mut dyn XsltProcessor,
    execution: &Execution,
    assertion: &XsltAssertion,
) -> Graded {
    match assertion {
        XsltAssertion::AllOf(list) => {
            for a in list {
                let r = grade_execution(processor, execution, a)?;
                if r.is_err() {
                    return Ok(r);
                }
            }
            Ok(Ok(()))
        }
        XsltAssertion::AnyOf(list) => {
            let mut reasons = Vec::new();
            for a in list {
                match grade_execution(processor, execution, a)? {
                    Ok(()) => return Ok(Ok(())),
                    Err(why) => reasons.push(why),
                }
            }
            Ok(Err(format!("none of: {}", reasons.join("; "))))
        }
        XsltAssertion::Not(a) => Ok(match grade_execution(processor, execution, a)? {
            Ok(()) => Err("negated assertion held".into()),
            Err(_) => Ok(()),
        }),
        XsltAssertion::Error(code) => Ok(match execution {
            Execution::Error {
                code: actual,
                message,
            } => {
                if error_matches(code, actual) {
                    Ok(())
                } else {
                    Err(format!("expected error {code}, got {message}"))
                }
            }
            // A serialization error is raised when the result is
            // serialized.
            Execution::Value(v) if code.starts_with("SE") => match v.serialize() {
                Err(actual) if error_matches(code, &actual) => Ok(()),
                Err(actual) => Err(format!("expected error {code}, got {actual}")),
                Ok(_) => Err(format!("expected error {code}, got a result")),
            },
            Execution::Value(_) => Err(format!("expected error {code}, got a result")),
            Execution::Unsupported(why) => Err(format!("not supported: {why}")),
        }),
        XsltAssertion::AssertResultDocument { .. }
        | XsltAssertion::AssertMessage(_)
        | XsltAssertion::AssertWarning => {
            Err("result-document, message and warning checks cannot be nested here".into())
        }
        _ => {
            let value = match execution {
                Execution::Value(v) => v.as_ref(),
                Execution::Error { code, message } => {
                    return Ok(Err(format!("unexpected error {code}: {message}")));
                }
                Execution::Unsupported(why) => return Ok(Err(format!("not supported: {why}"))),
            };
            grade_value(processor, value, assertion)
        }
    }
}

fn grade_value(
    processor: &mut dyn XsltProcessor,
    value: &dyn QueryValue,
    assertion: &XsltAssertion,
) -> Graded {
    let ok = |b: bool, why: String| if b { Ok(()) } else { Err(why) };
    Ok(match assertion {
        XsltAssertion::AssertEmpty => ok(
            value.count() == 0,
            format!("expected empty, got {} items", value.count()),
        ),
        XsltAssertion::AssertStringValue {
            expected,
            normalize_space: norm,
        } => {
            let actual = value.string_value();
            // Whitespace at either end is not compared: many expected
            // values leave out what the specification makes a processor
            // write there (maintainer's choice, 23 Nov 2026; see
            // docs/testing/xslt30.md).
            let (a, e) = if *norm {
                (normalize_space(&actual), normalize_space(expected))
            } else {
                (actual.trim().to_owned(), expected.trim().to_owned())
            };
            ok(a == e, format!("expected string value {e:?}, got {a:?}"))
        }
        XsltAssertion::AssertSerializationError(code) => match value.serialize() {
            Ok(_) => Err(format!("expected serialization error {code}")),
            Err(actual) => ok(
                error_matches(code, &actual),
                format!("expected serialization error {code}, got {actual}"),
            ),
        },
        other => {
            let held = processor.check(value, other)?;
            ok(held, format!("assertion failed: {}", describe(other)))
        }
    })
}

fn describe(a: &XsltAssertion) -> String {
    match a {
        XsltAssertion::Assert(c) => format!("assert {}", c.xpath.trim()),
        XsltAssertion::AssertEq(c) => format!("assert-eq {}", c.xpath.trim()),
        XsltAssertion::AssertDeepEq(c) => format!("assert-deep-eq {}", c.xpath.trim()),
        XsltAssertion::AssertCount(c) => format!("assert-count {}", c.xpath.trim()),
        XsltAssertion::AssertType(c) => format!("assert-type {}", c.xpath.trim()),
        XsltAssertion::AssertXml { .. } => "assert-xml".into(),
        XsltAssertion::SerializationMatches { regex, .. } => {
            format!("serialization-matches {}", regex.trim())
        }
        XsltAssertion::AssertSerialization { .. } => "assert-serialization".into(),
        XsltAssertion::AssertPostureAndSweep { posture, sweep } => {
            format!("posture {posture}, sweep {sweep}")
        }
        other => format!("{other:?}"),
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic".into())
}

/// Runs one test case.
pub fn run_xslt_case(
    catalog: &XsltCatalog,
    set: &XsltTestSet,
    case: &XsltTestCase,
    processor: &mut dyn XsltProcessor,
) -> Outcome {
    let deps: Vec<&Dependency> = set.dependencies.iter().chain(&case.dependencies).collect();
    if let Some(why) = not_applicable(&deps, processor) {
        return Outcome::NotApplicable(why);
    }
    let environment = match &case.environment {
        None => None,
        Some(r) => match catalog.resolve_environment(set, r) {
            Some(e) => Some(e),
            None => return Outcome::Error(format!("unknown environment {r:?}")),
        },
    };
    let request = XsltRequest {
        catalog,
        test_set: set,
        test_case: case,
        environment,
    };
    let graded = catch_unwind(AssertUnwindSafe(|| {
        let run = processor.transform(&request);
        // A transformation the processor cannot run fails, whatever the
        // assertions say: `not` must not turn "not supported" into a pass.
        if let Execution::Unsupported(why) = &run.principal {
            return Ok(Err(format!("not supported: {why}")));
        }
        grade(processor, &run, &case.result)
    }));
    match graded {
        Ok(Ok(Ok(()))) => Outcome::Pass,
        Ok(Ok(Err(why))) => Outcome::Fail(why),
        Ok(Err(why)) => Outcome::Error(why),
        Err(p) => Outcome::Error(format!("processor panicked: {}", panic_text(p.as_ref()))),
    }
}

/// Runs every selected test case and returns results per test set.
pub fn run_xslt_catalog(
    catalog: &XsltCatalog,
    options: &XsltRunOptions,
    processor: &mut dyn XsltProcessor,
) -> Vec<SetResult> {
    let started = Instant::now();
    let mut out = Vec::new();
    for set in &catalog.test_sets {
        if !options.set_prefixes.is_empty()
            && !options
                .set_prefixes
                .iter()
                .any(|p| set.name.starts_with(p.as_str()))
        {
            continue;
        }
        let cases = set
            .test_cases
            .iter()
            .filter(|c| {
                options
                    .cases
                    .as_ref()
                    .is_none_or(|only| only.contains(&c.name))
            })
            .map(|c| {
                if options.budget.is_some_and(|b| started.elapsed() > b) {
                    return CaseResult {
                        spec: None,
                        name: c.name.clone(),
                        outcome: Outcome::Error("the time budget of the run was spent".into()),
                    };
                }
                let case_started = Instant::now();
                let outcome = run_xslt_case(catalog, set, c, processor);
                let took = case_started.elapsed();
                if options.report_slow.is_some_and(|s| took > s) {
                    eprintln!("slow: {} took {:.1} s", c.name, took.as_secs_f64());
                }
                CaseResult {
                    spec: None,
                    name: c.name.clone(),
                    outcome,
                }
            })
            .collect();
        out.push(SetResult {
            name: set.name.clone(),
            cases,
        });
    }
    out
}

/// The test cases `selection` keeps, or `None` for all of them. Uses the
/// same seed and rule as the QT3 holdout ([`is_holdout`]).
///
/// # Errors
/// If a seed is needed and missing.
pub fn select_xslt(
    catalog: &XsltCatalog,
    selection: Selection,
    seed: Option<&str>,
) -> Result<Option<BTreeSet<String>>, String> {
    let want_holdout = match selection {
        Selection::All => return Ok(None),
        Selection::Visible => false,
        Selection::Holdout => true,
    };
    let Some(seed) = seed else {
        return Err(format!("selection `{selection}` needs {HOLDOUT_SEED_ENV}"));
    };
    Ok(Some(
        catalog
            .test_sets
            .iter()
            .flat_map(|s| &s.test_cases)
            .filter(|c| is_holdout(seed, &c.name) == want_holdout)
            .map(|c| c.name.clone())
            .collect(),
    ))
}

/// The optional features Urdr's XSLT processor is built to offer
/// (`docs/work-packages/xslt.md`): a basic XSLT 3.0 processor with the
/// backwards compatibility, dynamic evaluation (`xsl:evaluate`),
/// higher-order functions and serialization features, XPath 3.1, DTD
/// processing, the namespace axis, schema awareness, streaming and HTML
/// output.
pub const TARGET_FEATURES: &[&str] = &[
    "backwards_compatibility",
    "built_in_derived_types",
    "dtd",
    "dynamic_evaluation",
    "higher_order_functions",
    // The `html` and `xhtml` output methods, for HTML 4.01 and HTML5.
    "HTML4",
    "HTML5",
    "namespace_axis",
    "schema_aware",
    "serialization",
    "streaming",
    "streaming-fallback",
    "XPath_3.1",
    "XSD_1.1",
    // A source names its stylesheet, possibly embedded in it.
    "xsl-stylesheet-processing-instruction",
];

/// A processor that runs nothing: every applicable test fails. It answers
/// dependencies like Urdr's processor will ([`TARGET_FEATURES`]), so its
/// report shows the full set of tests that apply.
#[derive(Debug, Default)]
pub struct XsltStubProcessor;

impl XsltProcessor for XsltStubProcessor {
    fn name(&self) -> String {
        "stub (always fails)".into()
    }

    fn supports(&self, kind: &str, value: &str) -> bool {
        match kind {
            "feature" => TARGET_FEATURES.contains(&value),
            "xml-version" | "XML_1.1" => value.is_empty() || value.starts_with("1.0"),
            "ignore_doc_failure" => false,
            _ => true,
        }
    }

    fn transform(&mut self, _request: &XsltRequest<'_>) -> XsltRun {
        XsltRun::of(Execution::Unsupported("stub processor".into()))
    }

    fn check(
        &mut self,
        _value: &dyn QueryValue,
        _assertion: &XsltAssertion,
    ) -> Result<bool, String> {
        Err("stub processor cannot evaluate assertions".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_values() {
        assert!(xslt_spec_matches("XSLT10+"));
        assert!(xslt_spec_matches("XSLT20+"));
        assert!(xslt_spec_matches("XSLT30+"));
        assert!(xslt_spec_matches("XSLT20 XSLT30"));
        assert!(!xslt_spec_matches("XSLT10 XSLT20"));
        assert!(!xslt_spec_matches("XSLT20"));
        assert!(!xslt_spec_matches("XSLT40+"));
        assert!(!xslt_spec_matches("XP31+"));
    }

    #[test]
    fn error_codes_match_on_local_name() {
        assert!(error_matches("XTSE0010", "err:XTSE0010"));
        assert!(error_matches("*", "anything"));
        assert!(!error_matches("XTSE0010", "XTDE0040"));
    }
}
