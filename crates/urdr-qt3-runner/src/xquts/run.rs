//! Running XQUTS test cases against an [`XqutsProcessor`] and grading the
//! results.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

use crate::holdout::{HOLDOUT_SEED_ENV, Selection, is_holdout};
use crate::run::{CaseResult, Execution, Outcome, QueryValue, SetResult};

use super::catalog::{Compare, XqutsCase, XqutsCatalog, XqutsGroup, XqutsOutput};

/// Everything a processor needs to run one test case.
#[derive(Debug)]
pub struct XqutsRequest<'a> {
    /// The whole catalog.
    pub catalog: &'a XqutsCatalog,
    /// The group of the test case.
    pub group: &'a XqutsGroup,
    /// The test case.
    pub case: &'a XqutsCase,
}

/// An XQuery Update processor under test.
pub trait XqutsProcessor {
    /// Name shown in reports.
    fn name(&self) -> String;

    /// Whether the processor offers an optional feature named in the
    /// catalog (`revalidation:skip`, `put:comment`, `static-typing`, …).
    fn supports(&self, feature: &str) -> bool;

    /// Runs every state of a test case in order. The documents a state
    /// changes (and those it stores with `fn:put`) are what the next state
    /// reads. Returns one execution per state.
    fn run(&mut self, request: &XqutsRequest<'_>) -> Vec<Execution>;

    /// Whether `value` matches the expected result `expected`.
    ///
    /// # Errors
    /// Why the comparison could not be made.
    fn compare(&mut self, value: &dyn QueryValue, expected: &XqutsOutput) -> Result<bool, String>;
}

/// Which tests to run.
#[derive(Debug, Clone, Default)]
pub struct XqutsRunOptions {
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

/// The optional features Urdr offers (`docs/testing/xquts.md`): every
/// revalidation mode, the full axis feature (every axis is part of
/// XQuery 3.1), static typing (applied to the tests that need it, as in
/// QT3), and `fn:put` of documents and elements only (no `put:comment`
/// and the like).
pub const XQUTS_FEATURES: &[&str] = &[
    "revalidation:skip",
    "revalidation:strict",
    "revalidation:lax",
    "full-axis",
    STATIC_TYPING,
];

/// The static typing feature, which the tests that need it run with.
pub const STATIC_TYPING: &str = "static-typing";

/// Why a test does not apply, or `None` if it does. A query that imports
/// a schema or validates needs schema awareness, which a processor may
/// lack (as QT3's `schemaImport` and `schemaValidation` features).
fn not_applicable(
    group: &XqutsGroup,
    case: &XqutsCase,
    processor: &dyn XqutsProcessor,
) -> Option<String> {
    for f in &group.features {
        if processor.supports(&f.name) != f.supported {
            let neg = if f.supported { "" } else { "not " };
            return Some(format!("requires {neg}feature {}", f.name));
        }
    }
    for s in &case.states {
        let Ok(text) = std::fs::read_to_string(&s.query) else {
            continue;
        };
        if needs_schema(&text) && !processor.supports("schema-aware") {
            return Some("requires schema awareness".into());
        }
    }
    None
}

/// Whether a query imports a schema or validates.
fn needs_schema(query: &str) -> bool {
    let words: Vec<&str> = query.split_whitespace().collect();
    words
        .windows(2)
        .any(|w| w[0] == "import" && w[1] == "schema")
        || words
            .iter()
            .any(|w| *w == "validate" || w.starts_with("validate{") || w.starts_with("validate("))
}

/// Error codes match on local name; `*` matches any error.
fn error_matches(expected: &str, actual: &str) -> bool {
    fn local(code: &str) -> &str {
        let code = code.rsplit('}').next().unwrap_or(code);
        code.rsplit(':').next().unwrap_or(code)
    }
    expected == "*" || local(expected) == local(actual)
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic".into())
}

/// Grades the executions of a case's states.
fn grade(
    processor: &mut dyn XqutsProcessor,
    case: &XqutsCase,
    runs: &[Execution],
) -> Result<Result<(), String>, String> {
    for (i, state) in case.states.iter().enumerate() {
        let Some(run) = runs.get(i) else {
            return Err(format!("state {i} was not run"));
        };
        match run {
            Execution::Unsupported(why) => return Ok(Err(format!("not supported: {why}"))),
            Execution::Error { code, message } => {
                if !state.errors.iter().any(|e| error_matches(e, code)) {
                    let expected = if state.errors.is_empty() {
                        "a result".to_owned()
                    } else {
                        state.errors.join(" or ")
                    };
                    return Ok(Err(format!(
                        "state {i}: expected {expected}, got {code}: {message}"
                    )));
                }
            }
            Execution::Value(value) => {
                // A state's expected results and errors are alternatives:
                // one with both passes with a matching result or error.
                if !state.errors.is_empty() && state.outputs.is_empty() {
                    return Ok(Err(format!(
                        "state {i}: expected {}, got a result",
                        state.errors.join(" or ")
                    )));
                }
                let mut matched = state.outputs.is_empty();
                let mut why = String::new();
                for out in &state.outputs {
                    if matches!(out.compare, Compare::Ignore | Compare::Inspect)
                        || processor.compare(value.as_ref(), out)?
                    {
                        matched = true;
                        break;
                    }
                    why = format!(
                        "state {i}: result {:?} does not match {}",
                        value.serialize().unwrap_or_else(|e| e),
                        out.file.display()
                    );
                }
                if !matched {
                    return Ok(Err(why));
                }
            }
        }
    }
    Ok(Ok(()))
}

/// Runs one test case.
pub fn run_xquts_case(
    catalog: &XqutsCatalog,
    group: &XqutsGroup,
    case: &XqutsCase,
    processor: &mut dyn XqutsProcessor,
) -> Outcome {
    if let Some(why) = not_applicable(group, case, processor) {
        return Outcome::NotApplicable(why);
    }
    let request = XqutsRequest {
        catalog,
        group,
        case,
    };
    let graded = catch_unwind(AssertUnwindSafe(|| {
        let runs = processor.run(&request);
        grade(processor, case, &runs)
    }));
    match graded {
        Ok(Ok(Ok(()))) => Outcome::Pass,
        Ok(Ok(Err(why))) => Outcome::Fail(why),
        Ok(Err(why)) => Outcome::Error(why),
        Err(p) => Outcome::Error(format!("processor panicked: {}", panic_text(p.as_ref()))),
    }
}

/// Runs every selected test case and returns results per group.
pub fn run_xquts_catalog(
    catalog: &XqutsCatalog,
    options: &XqutsRunOptions,
    processor: &mut dyn XqutsProcessor,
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
                let outcome = run_xquts_case(catalog, group, c, processor);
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
pub fn select_xquts(
    catalog: &XqutsCatalog,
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

/// A processor that runs nothing: every applicable test fails. It
/// answers feature dependencies like Urdr's processor
/// ([`XQUTS_FEATURES`]), so its report shows the tests that apply.
#[derive(Debug, Default)]
pub struct XqutsStubProcessor;

impl XqutsProcessor for XqutsStubProcessor {
    fn name(&self) -> String {
        "stub (always fails)".into()
    }

    fn supports(&self, feature: &str) -> bool {
        XQUTS_FEATURES.contains(&feature)
    }

    fn run(&mut self, request: &XqutsRequest<'_>) -> Vec<Execution> {
        request
            .case
            .states
            .iter()
            .map(|_| Execution::Unsupported("stub processor".into()))
            .collect()
    }

    fn compare(
        &mut self,
        _value: &dyn QueryValue,
        _expected: &XqutsOutput,
    ) -> Result<bool, String> {
        Err("stub processor cannot compare results".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_match_on_local_name() {
        assert!(error_matches("XUDY0027", "err:XUDY0027"));
        assert!(error_matches("*", "anything"));
        assert!(!error_matches("XUDY0027", "err:XUTY0005"));
    }

    #[test]
    fn schema_queries() {
        assert!(needs_schema("import schema namespace b = 'x';"));
        assert!(needs_schema("validate { $x }"));
        assert!(needs_schema("validate strict { $x }"));
        assert!(!needs_schema("insert node <validate/> into $x"));
    }
}
