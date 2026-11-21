//! Running test cases against a [`Processor`] and grading the results.

use std::panic::{AssertUnwindSafe, catch_unwind};

use serde::Serialize;

use crate::catalog::{Assertion, Catalog, Dependency, Environment, Query, TestCase, TestSet};
use crate::spec::{Spec, spec_matches};

/// What a processor produced for a query.
pub enum Execution {
    /// The query returned a value.
    Value(Box<dyn QueryValue>),
    /// The query raised an error.
    Error {
        /// Error code as a lexical QName or EQName, for example `err:XPTY0004`.
        code: String,
        /// Human-readable message.
        message: String,
    },
    /// The processor cannot run this query yet.
    Unsupported(String),
}

impl std::fmt::Debug for Execution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Execution::Value(_) => f.write_str("Value(..)"),
            Execution::Error { code, message } => write!(f, "Error({code}: {message})"),
            Execution::Unsupported(why) => write!(f, "Unsupported({why})"),
        }
    }
}

/// A query result as the runner sees it. Processors wrap their own value
/// type; the runner grades the simple assertions through this trait and
/// hands XPath-based ones back to [`Processor::check`].
pub trait QueryValue {
    /// Number of items.
    fn count(&self) -> usize;
    /// The value if it is exactly one `xs:boolean`.
    fn as_boolean(&self) -> Option<bool>;
    /// String values of the items joined by single spaces.
    fn string_value(&self) -> String;
    /// Serialised form.
    ///
    /// # Errors
    /// The serialisation error code.
    fn serialize(&self) -> Result<String, String>;
    /// Downcasting hook for [`Processor::check`].
    fn as_any(&self) -> &dyn std::any::Any;
}

/// Everything a processor needs to run one test case.
#[derive(Debug)]
pub struct TestRequest<'a> {
    /// The whole catalog.
    pub catalog: &'a Catalog,
    /// The test set.
    pub test_set: &'a TestSet,
    /// The test case.
    pub test_case: &'a TestCase,
    /// The query text.
    pub query: String,
    /// The resolved environment, if the test has one.
    pub environment: Option<&'a Environment>,
    /// The language and version being tested.
    pub spec: Spec,
}

/// A query processor under test.
pub trait Processor {
    /// Name shown in reports.
    fn name(&self) -> String;

    /// Whether a non-`spec` dependency (`feature`, `xml-version`,
    /// `language`, ...) is met, ignoring `satisfied`. The runner applies
    /// `satisfied="false"`.
    fn supports(&self, kind: &str, value: &str) -> bool;

    /// Whether the processor can run a test both with and without this
    /// feature, choosing per test (as the static typing feature is): a
    /// dependency on it is then met whether or not it is `satisfied`.
    fn switchable(&self, kind: &str, value: &str) -> bool {
        let _ = (kind, value);
        false
    }

    /// Runs one query.
    fn execute(&mut self, request: &TestRequest<'_>) -> Execution;

    /// Evaluates an XPath-based assertion (`assert`, `assert-eq`,
    /// `assert-deep-eq`, `assert-permutation`, `assert-type`) or
    /// `assert-xml` against a value this processor returned.
    ///
    /// # Errors
    /// Why the assertion could not be evaluated.
    fn check(&mut self, value: &dyn QueryValue, assertion: &Assertion) -> Result<bool, String>;
}

/// Outcome of one test case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", content = "reason", rename_all = "kebab-case")]
pub enum Outcome {
    /// The result met the expected result.
    Pass,
    /// The result did not meet it, or the processor could not run the query.
    Fail(String),
    /// The harness or the processor broke (panic, unreadable query, an
    /// assertion that could not be evaluated).
    Error(String),
    /// The test does not apply to this spec or feature set.
    NotApplicable(String),
}

impl Outcome {
    /// Short label: `pass`, `fail`, `error` or `n/a`.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Outcome::Pass => "pass",
            Outcome::Fail(_) => "fail",
            Outcome::Error(_) => "error",
            Outcome::NotApplicable(_) => "n/a",
        }
    }
}

/// Result of one test case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CaseResult {
    /// Test-case name.
    pub name: String,
    /// The earlier version of the language the case ran in, for a case
    /// written only for earlier versions (see [`RunOptions::older`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<Spec>,
    /// What happened.
    #[serde(flatten)]
    pub outcome: Outcome,
}

/// Results of one test set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetResult {
    /// Test-set name.
    pub name: String,
    /// One entry per test case, in catalog order.
    pub cases: Vec<CaseResult>,
}

/// Which tests to run.
#[derive(Debug, Clone)]
pub struct RunOptions {
    /// The language and version under test.
    pub spec: Spec,
    /// Only test sets whose name starts with one of these (all if empty).
    pub set_prefixes: Vec<String>,
    /// Only these test cases (all if `None`). Used for the holdout split.
    pub cases: Option<std::collections::BTreeSet<String>>,
    /// Time for the whole run: once it is spent, the remaining cases are
    /// not run and count as errors, so one slow area cannot stall CI.
    pub budget: Option<std::time::Duration>,
    /// Cases that take longer than this are named on stderr.
    pub report_slow: Option<std::time::Duration>,
    /// Run a case that applies only to earlier versions of the language
    /// (`XQ10` or `XQ30` in an `XQ31` run) in the newest of them it applies
    /// to, so that every test of the language runs once, rather than
    /// counting it as not applicable. On by default.
    pub older: bool,
}

impl RunOptions {
    /// Every test set, for `spec`.
    #[must_use]
    pub fn new(spec: Spec) -> Self {
        RunOptions {
            spec,
            set_prefixes: Vec::new(),
            cases: None,
            budget: None,
            report_slow: None,
            older: true,
        }
    }
}

/// The earlier version of `spec`'s language a test with these dependencies
/// is written for, when it is not written for `spec` itself: the newest
/// one whose `spec` dependencies it meets.
#[must_use]
pub fn older_spec(deps: &[&Dependency], spec: Spec) -> Option<Spec> {
    let meets = |s: Spec| {
        deps.iter()
            .filter(|d| d.kind == "spec")
            .all(|d| spec_matches(&d.value, s) == d.satisfied)
    };
    if meets(spec) {
        return None;
    }
    spec.earlier().into_iter().find(|s| meets(*s))
}

/// Why a test does not apply, or `None` if it does.
fn not_applicable(deps: &[&Dependency], spec: Spec, processor: &dyn Processor) -> Option<String> {
    for d in deps {
        let met = if d.kind == "spec" {
            spec_matches(&d.value, spec)
        } else if d
            .value
            .split_whitespace()
            .any(|v| processor.switchable(&d.kind, v))
        {
            d.satisfied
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

/// Grades `execution` against `assertion`. `Ok(Err(reason))` is a failed
/// check; `Err` means the check itself could not be performed.
fn grade(
    processor: &mut dyn Processor,
    execution: &Execution,
    assertion: &Assertion,
) -> Result<Result<(), String>, String> {
    let ok = |b: bool, why: &dyn Fn() -> String| if b { Ok(()) } else { Err(why()) };
    match assertion {
        Assertion::AllOf(list) => {
            for a in list {
                let r = grade(processor, execution, a)?;
                if r.is_err() {
                    return Ok(r);
                }
            }
            Ok(Ok(()))
        }
        Assertion::AnyOf(list) => {
            let mut reasons = Vec::new();
            for a in list {
                match grade(processor, execution, a)? {
                    Ok(()) => return Ok(Ok(())),
                    Err(why) => reasons.push(why),
                }
            }
            Ok(Err(format!("none of: {}", reasons.join("; "))))
        }
        Assertion::Not(a) => Ok(ok(grade(processor, execution, a)?.is_err(), &|| {
            "negated assertion held".into()
        })),
        Assertion::Error(code) => Ok(match execution {
            Execution::Error { code: actual, .. } => ok(error_matches(code, actual), &|| {
                format!("expected error {code}, got {actual}")
            }),
            Execution::Value(_) => Err(format!("expected error {code}, got a value")),
            Execution::Unsupported(why) => Err(format!("not supported: {why}")),
        }),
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
    processor: &mut dyn Processor,
    value: &dyn QueryValue,
    assertion: &Assertion,
) -> Result<Result<(), String>, String> {
    let ok = |b: bool, why: String| if b { Ok(()) } else { Err(why) };
    Ok(match assertion {
        Assertion::AssertEmpty => ok(
            value.count() == 0,
            format!("expected empty, got {} items", value.count()),
        ),
        Assertion::AssertCount(n) => ok(
            value.count() as u64 == *n,
            format!("expected {n} items, got {}", value.count()),
        ),
        Assertion::AssertTrue => ok(value.as_boolean() == Some(true), "expected true()".into()),
        Assertion::AssertFalse => ok(value.as_boolean() == Some(false), "expected false()".into()),
        Assertion::AssertStringValue {
            expected,
            normalize_space: norm,
        } => {
            let actual = value.string_value();
            let (a, e) = if *norm {
                (normalize_space(&actual), normalize_space(expected))
            } else {
                (actual, expected.clone())
            };
            ok(a == e, format!("expected string value {e:?}, got {a:?}"))
        }
        Assertion::SerializationMatches { .. } => match value.serialize() {
            // A result that cannot be serialized does not match; inside
            // `any-of`, another alternative may still expect the error.
            Err(actual) => Err(format!("serialization failed with {actual}")),
            Ok(_) => {
                // XSD regex matching arrives with urdr-xsd-regex (P0-11);
                // until then the processor evaluates this check.
                let held = processor.check(value, assertion)?;
                ok(held, "serialization does not match".into())
            }
        },
        Assertion::AssertSerializationError(code) => match value.serialize() {
            Ok(_) => Err(format!("expected serialization error {code}")),
            Err(actual) => ok(
                error_matches(code, &actual),
                format!("expected serialization error {code}, got {actual}"),
            ),
        },
        Assertion::Assert(_)
        | Assertion::AssertEq(_)
        | Assertion::AssertDeepEq(_)
        | Assertion::AssertPermutation(_)
        | Assertion::AssertType(_)
        | Assertion::AssertXml { .. } => {
            let held = processor.check(value, assertion)?;
            ok(held, format!("assertion failed: {}", describe(assertion)))
        }
        // Handled in `grade`.
        Assertion::AllOf(_) | Assertion::AnyOf(_) | Assertion::Not(_) | Assertion::Error(_) => {
            return Err("internal: composite assertion in grade_value".into());
        }
    })
}

fn describe(a: &Assertion) -> String {
    match a {
        Assertion::Assert(s) => format!("assert {s}"),
        Assertion::AssertEq(s) => format!("assert-eq {s}"),
        Assertion::AssertDeepEq(s) => format!("assert-deep-eq {s}"),
        Assertion::AssertPermutation(s) => format!("assert-permutation {s}"),
        Assertion::AssertType(s) => format!("assert-type {s}"),
        Assertion::AssertXml { .. } => "assert-xml".into(),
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
pub fn run_case(
    catalog: &Catalog,
    set: &TestSet,
    case: &TestCase,
    spec: Spec,
    processor: &mut dyn Processor,
) -> Outcome {
    let deps: Vec<&Dependency> = set.dependencies.iter().chain(&case.dependencies).collect();
    if let Some(why) = not_applicable(&deps, spec, processor) {
        return Outcome::NotApplicable(why);
    }
    let environment = match &case.environment {
        None => None,
        Some(r) => match catalog.resolve_environment(set, r) {
            Some(e) => Some(e),
            None => return Outcome::Error(format!("unknown environment {r:?}")),
        },
    };
    let query = match &case.test {
        Query::Inline(q) => q.clone(),
        q @ Query::File(_) => match q.text() {
            Ok(t) => t,
            Err(e) => return Outcome::Error(e.to_string()),
        },
    };
    let request = TestRequest {
        catalog,
        test_set: set,
        test_case: case,
        query,
        environment,
        spec,
    };
    let graded = catch_unwind(AssertUnwindSafe(|| {
        let execution = processor.execute(&request);
        grade(processor, &execution, &case.result)
    }));
    match graded {
        Ok(Ok(Ok(()))) => Outcome::Pass,
        Ok(Ok(Err(why))) => Outcome::Fail(why),
        Ok(Err(why)) => Outcome::Error(why),
        Err(p) => Outcome::Error(format!("processor panicked: {}", panic_text(p.as_ref()))),
    }
}

/// Runs every selected test case and returns results per test set.
pub fn run_catalog(
    catalog: &Catalog,
    options: &RunOptions,
    processor: &mut dyn Processor,
) -> Vec<SetResult> {
    let started = std::time::Instant::now();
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
                        name: c.name.clone(),
                        spec: None,
                        outcome: Outcome::Error("the time budget of the run was spent".into()),
                    };
                }
                let older = if options.older {
                    let deps: Vec<&Dependency> =
                        set.dependencies.iter().chain(&c.dependencies).collect();
                    older_spec(&deps, options.spec)
                } else {
                    None
                };
                let case_started = std::time::Instant::now();
                let outcome = run_case(catalog, set, c, older.unwrap_or(options.spec), processor);
                let took = case_started.elapsed();
                if options.report_slow.is_some_and(|s| took > s) {
                    eprintln!("slow: {} took {:.1} s", c.name, took.as_secs_f64());
                }
                CaseResult {
                    name: c.name.clone(),
                    spec: older,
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

/// A processor that runs nothing: every applicable test fails. Used to
/// check that the harness and reports cover the whole catalog.
#[derive(Debug, Default)]
pub struct StubProcessor;

impl Processor for StubProcessor {
    fn name(&self) -> String {
        "stub (always fails)".into()
    }

    fn supports(&self, _kind: &str, _value: &str) -> bool {
        false
    }

    fn execute(&mut self, _request: &TestRequest<'_>) -> Execution {
        Execution::Unsupported("stub processor".into())
    }

    fn check(&mut self, _value: &dyn QueryValue, _assertion: &Assertion) -> Result<bool, String> {
        Err("stub processor cannot evaluate assertions".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_match_on_local_name() {
        assert!(error_matches("XPTY0004", "err:XPTY0004"));
        assert!(error_matches("*", "anything"));
        assert!(error_matches(
            "XPTY0004",
            "Q{http://www.w3.org/2005/xqt-errors}XPTY0004"
        ));
        assert!(!error_matches("XPTY0004", "XPST0003"));
    }
}
