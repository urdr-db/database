//! P0-10b acceptance test: static analysis against QT3.
//!
//! Every applicable test whose expected result is only static errors
//! (`XPST*`, `XQST*`) must fail analysis with one of the expected codes, and
//! analysis must raise no static error on any other test unless the test
//! lists that error. Static codes a query raises at run time through
//! `fn:error` cannot be detected statically and are counted separately.
//! Tests whose environment needs a schema are skipped, since Urdr is not
//! schema-aware yet.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::BTreeMap;
use std::path::PathBuf;

use urdr_qt3_runner::catalog::{Assertion, Catalog, Environment};
use urdr_qt3_runner::run::{Execution, Outcome, Processor, QueryValue, TestRequest, run_case};
use urdr_qt3_runner::spec::Spec;
use urdr_xq_analyze::{ExpandedName, ModuleResolver, StaticContext, analyze_query};
use urdr_xq_syntax::{Language, Version};

/// Features static analysis treats as present. Schema awareness, static
/// typing and the namespace axis are not offered.
const FEATURES: &[&str] = &[
    "moduleImport",
    "higherOrderFunctions",
    "serialization",
    "fn-load-xquery-module",
];

struct Files(Vec<(String, PathBuf)>);

impl ModuleResolver for Files {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.0
            .iter()
            .filter(|(uri, _)| uri == namespace)
            .filter_map(|(_, file)| std::fs::read_to_string(file).ok())
            .collect()
    }
}

#[derive(Debug)]
enum Analysis {
    Ok,
    Error(&'static str, String),
    SchemaNeeded,
}

struct Analyzer {
    language: Language,
    last: Option<Analysis>,
}

fn qname(lexical: &str, env: &Environment) -> ExpandedName {
    match lexical.split_once(':') {
        Some((p, l)) => {
            let uri = env
                .namespaces
                .iter()
                .find(|n| n.prefix == p)
                .map(|n| n.uri.clone())
                .unwrap_or_default();
            ExpandedName::new(uri, l)
        }
        None => ExpandedName::new("", lexical),
    }
}

fn context(language: Language, env: Option<&Environment>) -> StaticContext {
    let mut ctx = StaticContext::new(language, Version::V3_1);
    let Some(env) = env else { return ctx };
    for n in &env.namespaces {
        ctx.namespaces.push((n.prefix.clone(), n.uri.clone()));
    }
    for s in &env.sources {
        if let Some(var) = s.role.as_deref().and_then(|r| r.strip_prefix('$')) {
            ctx.variables.push(qname(var, env));
        }
    }
    for p in env.params.iter().filter(|p| !p.declared) {
        ctx.variables.push(qname(&p.name, env));
    }
    ctx.base_uri.clone_from(&env.static_base_uri);
    ctx.collations
        .extend(env.collations.iter().map(|c| c.uri.clone()));
    for f in &env.decimal_formats {
        if let Some(n) = &f.name {
            ctx.decimal_formats.push(qname(n, env));
        }
    }
    ctx
}

impl Processor for Analyzer {
    fn name(&self) -> String {
        "urdr static analysis".into()
    }

    fn supports(&self, kind: &str, value: &str) -> bool {
        match kind {
            "feature" => FEATURES.contains(&value),
            // XML 1.1 is not supported (decision D12); names follow XML 1.0
            // fifth edition.
            "xml-version" => !(value.contains("1.1") || value.contains("1.0:4-")),
            _ => true,
        }
    }

    fn execute(&mut self, request: &TestRequest<'_>) -> Execution {
        let env = request.environment;
        let analysis = if env.is_some_and(|e| !e.schemas.is_empty()) {
            Analysis::SchemaNeeded
        } else {
            let ctx = context(self.language, env);
            let files = Files(
                request
                    .test_case
                    .modules
                    .iter()
                    .map(|m| (m.uri.clone(), m.file.clone()))
                    .collect(),
            );
            match analyze_query(&request.query, &ctx, &files) {
                Ok(_) => Analysis::Ok,
                Err(e) => Analysis::Error(e.code(), e.to_string()),
            }
        };
        self.last = Some(analysis);
        Execution::Unsupported("analysis only".into())
    }

    fn check(&mut self, _: &dyn QueryValue, _: &Assertion) -> Result<bool, String> {
        Ok(false)
    }
}

/// The expected error codes, and whether the expected result is only errors.
fn expected_errors(a: &Assertion, out: &mut Vec<String>) -> bool {
    match a {
        Assertion::Error(c) => {
            out.push(c.rsplit(':').next().unwrap_or(c).to_owned());
            true
        }
        Assertion::AnyOf(v) => {
            // Visit every alternative to collect all codes.
            let mut all = true;
            for x in v {
                all &= expected_errors(x, out);
            }
            all
        }
        Assertion::AllOf(v) => v.iter().any(|x| expected_errors(x, out)),
        _ => false,
    }
}

fn is_static(code: &str) -> bool {
    code.starts_with("XPST") || code.starts_with("XQST")
}

#[derive(Default)]
struct Tally {
    static_expected: usize,
    static_passed: usize,
    runtime_fn_error: usize,
    schema_skipped: usize,
    clean: usize,
    failures: BTreeMap<String, Vec<String>>,
}

#[test]
fn qt3_static_errors() {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

fn run() {
    let dir = urdr_qt3_runner::qt3_dir();
    if !dir.join("catalog.xml").is_file() {
        assert!(
            !urdr_qt3_runner::testdata_required(),
            "QT3 suite not found in {}",
            dir.display()
        );
        eprintln!("SKIPPED: QT3 suite not found in {}", dir.display());
        return;
    }
    let catalog = Catalog::load(&dir).expect("catalog loads");
    let mut t = Tally::default();
    for set in &catalog.test_sets {
        for case in &set.test_cases {
            let mut result = None;
            for (spec, language) in [
                (Spec::XQ31, Language::XQuery),
                (Spec::XP31, Language::XPath),
            ] {
                let mut p = Analyzer {
                    language,
                    last: None,
                };
                let outcome = run_case(&catalog, set, case, spec, &mut p);
                if !matches!(outcome, Outcome::NotApplicable(_)) {
                    result = Some((p.last, outcome));
                    break;
                }
            }
            let Some((analysis, outcome)) = result else {
                continue;
            };
            let Some(analysis) = analysis else {
                // The harness could not run the case (unreadable query).
                t.failures
                    .entry("harness".into())
                    .or_default()
                    .push(format!("{}: {outcome:?}", case.name));
                continue;
            };
            let mut codes = Vec::new();
            let only_errors = expected_errors(&case.result, &mut codes);
            let all_static = only_errors && !codes.is_empty() && codes.iter().all(|c| is_static(c));
            match analysis {
                Analysis::SchemaNeeded => t.schema_skipped += 1,
                Analysis::Ok if all_static => {
                    let query = match &case.test {
                        urdr_qt3_runner::catalog::Query::Inline(q) => q.clone(),
                        q => q.text().unwrap_or_default(),
                    };
                    if query.contains("error(") {
                        t.runtime_fn_error += 1;
                    } else {
                        t.static_expected += 1;
                        t.failures
                            .entry(format!("missed {}", codes.join("|")))
                            .or_default()
                            .push(case.name.clone());
                    }
                }
                Analysis::Ok => t.clean += 1,
                Analysis::Error(code, message) => {
                    let listed = codes.iter().any(|c| c == code || c == "*");
                    if all_static {
                        t.static_expected += 1;
                    }
                    if listed {
                        if all_static {
                            t.static_passed += 1;
                        } else {
                            t.clean += 1;
                        }
                    } else {
                        t.failures
                            .entry(format!(
                                "raised {code}, expected {}",
                                if codes.is_empty() {
                                    "a value".to_owned()
                                } else {
                                    codes.join("|")
                                }
                            ))
                            .or_default()
                            .push(format!("{}: {message}", case.name));
                    }
                }
            }
        }
    }
    let failed: usize = t.failures.values().map(Vec::len).sum();
    println!(
        "static errors: {}/{} expected static errors raised; {} tests analyzed clean; \
         {} raise static codes at run time through fn:error; {} need a schema; {failed} failures",
        t.static_passed, t.static_expected, t.clean, t.runtime_fn_error, t.schema_skipped
    );
    let mut report = String::new();
    for (k, v) in &t.failures {
        report.push_str(&format!("{} x {k}\n", v.len()));
        for c in v.iter().take(4) {
            report.push_str(&format!("    {c}\n"));
        }
    }
    assert!(failed == 0, "{report}");
}
