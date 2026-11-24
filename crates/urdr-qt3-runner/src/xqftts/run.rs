//! Running XQFTTS test cases against an [`XqfttsProcessor`] and grading
//! the results.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use crate::holdout::{HOLDOUT_SEED_ENV, Selection, is_holdout};
use crate::run::{CaseResult, Execution, Outcome, QueryValue, SetResult};

use super::catalog::{Compare, XqfttsCase, XqfttsCatalog, XqfttsGroup, XqfttsOutput};

/// Everything a processor needs to run one test case.
#[derive(Debug)]
pub struct XqfttsRequest<'a> {
    /// The whole catalog.
    pub catalog: &'a XqfttsCatalog,
    /// The group of the test case.
    pub group: &'a XqfttsGroup,
    /// The test case.
    pub case: &'a XqfttsCase,
}

/// An XQuery Full Text processor under test.
pub trait XqfttsProcessor {
    /// Name shown in reports.
    fn name(&self) -> String;

    /// Runs a test case's query.
    fn run(&mut self, request: &XqfttsRequest<'_>) -> Execution;

    /// Whether `value` matches the expected result `expected`.
    ///
    /// # Errors
    /// Why the comparison could not be made.
    fn compare(&mut self, value: &dyn QueryValue, expected: &XqfttsOutput) -> Result<bool, String>;
}

/// Which tests to run.
#[derive(Debug, Clone, Default)]
pub struct XqfttsRunOptions {
    /// Only groups whose name starts with one of these (all if empty).
    pub group_prefixes: Vec<String>,
    /// Only these test cases (all if `None`). Used for the holdout split.
    pub cases: Option<BTreeSet<String>>,
    /// Time for the whole run: once spent, the remaining cases count as
    /// errors.
    pub budget: Option<Duration>,
    /// Cases that take longer than this are named on stderr.
    pub report_slow: Option<Duration>,
}

/// The error codes by which an implementation says it does not offer an
/// optional part of Full Text, or restricts it (Full Text 1.0, appendix
/// B). The suite accepts them as alternatives to the right answer; Urdr
/// offers every part, so they never pass a test (maintainer's choice,
/// 24 Nov 2026, `docs/testing/xqftts.md`).
pub const UNSUPPORTED_FEATURE_ERRORS: &[&str] = &[
    "FTST0001", "FTST0002", "FTST0003", "FTST0004", "FTST0005", "FTST0006", "FTST0007", "FTST0010",
    "FTST0011", "FTST0012", "FTST0013", "FTST0014", "FTST0015",
];

fn local(code: &str) -> &str {
    let code = code.rsplit('}').next().unwrap_or(code);
    code.rsplit(':').next().unwrap_or(code)
}

/// Whether error `actual` is one the test accepts: `*` matches any
/// error, codes match on local name, and an unsupported-feature error
/// never matches.
fn error_matches(expected: &str, actual: &str) -> bool {
    if UNSUPPORTED_FEATURE_ERRORS.contains(&local(actual)) {
        return false;
    }
    expected == "*" || local(expected) == local(actual)
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic".into())
}

/// Grades a case's execution. The outer error is a harness error, the
/// inner one a failure.
fn grade(
    processor: &mut dyn XqfttsProcessor,
    case: &XqfttsCase,
    run: &Execution,
) -> Result<Result<(), String>, String> {
    match run {
        Execution::Unsupported(why) => Ok(Err(format!("not supported: {why}"))),
        Execution::Error { code, message } => {
            if case.errors.iter().any(|e| error_matches(e, code)) {
                Ok(Ok(()))
            } else {
                let expected = if case.errors.is_empty() {
                    "a result".to_owned()
                } else {
                    case.errors.join(" or ")
                };
                let strict = if UNSUPPORTED_FEATURE_ERRORS.contains(&local(code)) {
                    " (an unsupported-feature error never passes)"
                } else {
                    ""
                };
                Ok(Err(format!(
                    "expected {expected}, got {code}{strict}: {message}"
                )))
            }
        }
        Execution::Value(value) => {
            if case.outputs.is_empty() {
                return Ok(Err(format!(
                    "expected {}, got a result",
                    case.errors.join(" or ")
                )));
            }
            let mut why = String::new();
            for out in &case.outputs {
                if matches!(out.compare, Compare::Ignore | Compare::Inspect)
                    || processor.compare(value.as_ref(), out)?
                {
                    return Ok(Ok(()));
                }
                why = format!(
                    "result {:?} does not match {}",
                    value.serialize().unwrap_or_else(|e| e),
                    out.file.display()
                );
            }
            Ok(Err(why))
        }
    }
}

/// Runs one test case.
pub fn run_xqftts_case(
    catalog: &XqfttsCatalog,
    group: &XqfttsGroup,
    case: &XqfttsCase,
    processor: &mut dyn XqfttsProcessor,
) -> Outcome {
    let request = XqfttsRequest {
        catalog,
        group,
        case,
    };
    let graded = catch_unwind(AssertUnwindSafe(|| {
        let run = processor.run(&request);
        grade(processor, case, &run)
    }));
    match graded {
        Ok(Ok(Ok(()))) => Outcome::Pass,
        Ok(Ok(Err(why))) => Outcome::Fail(why),
        Ok(Err(why)) => Outcome::Error(why),
        Err(p) => Outcome::Error(format!("processor panicked: {}", panic_text(p.as_ref()))),
    }
}

/// Runs every selected test case and returns results per group.
pub fn run_xqftts_catalog(
    catalog: &XqfttsCatalog,
    options: &XqfttsRunOptions,
    processor: &mut dyn XqfttsProcessor,
) -> Vec<SetResult> {
    let started = Instant::now();
    let mut out = Vec::new();
    for group in &catalog.groups {
        if !options.group_prefixes.is_empty()
            && !options
                .group_prefixes
                .iter()
                .any(|p| group.name.starts_with(p.as_str()))
        {
            continue;
        }
        let cases = group
            .cases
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
                let outcome = run_xqftts_case(catalog, group, c, processor);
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
            name: group.name.clone(),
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
pub fn select_xqftts(
    catalog: &XqfttsCatalog,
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
            .groups
            .iter()
            .flat_map(|g| &g.cases)
            .filter(|c| is_holdout(seed, &c.name) == want_holdout)
            .map(|c| c.name.clone())
            .collect(),
    ))
}

/// A processor that runs nothing: every test fails.
#[derive(Debug, Default)]
pub struct XqfttsStubProcessor;

impl XqfttsProcessor for XqfttsStubProcessor {
    fn name(&self) -> String {
        "stub (always fails)".into()
    }

    fn run(&mut self, _request: &XqfttsRequest<'_>) -> Execution {
        Execution::Unsupported("stub processor".into())
    }

    fn compare(
        &mut self,
        _value: &dyn QueryValue,
        _expected: &XqfttsOutput,
    ) -> Result<bool, String> {
        Err("stub processor cannot compare results".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_match_on_local_name() {
        assert!(error_matches("FTST0008", "err:FTST0008"));
        assert!(error_matches("*", "err:XPST0003"));
        assert!(!error_matches("FTST0008", "err:FTST0009"));
    }

    #[test]
    fn unsupported_feature_errors_never_match() {
        assert!(!error_matches("FTST0004", "err:FTST0004"));
        assert!(!error_matches("*", "err:FTST0001"));
        assert!(error_matches("FTDY0016", "err:FTDY0016"));
    }
}
