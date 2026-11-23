//! The Schematron conformance suite (SA-12), see
//! `docs/testing/schematron.md`: 50 cases from
//! Schematron/schematron-conformance, run with the query engine's XPath.
//!
//! Each case gives documents, one schema per query binding and the
//! expected verdict: `valid` (no failed assert or successful report),
//! `invalid` (at least one) or `error` (the schema must be rejected), and
//! sometimes XPath expectations on the SVRL report. A case passes when
//! every schema in it gives the verdict and meets the expectations.
//!
//! Without the suite the test prints `SKIPPED` and passes, unless
//! `URDR_REQUIRE_TESTDATA` is set, as in CI.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, NodeKind, Sequence};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Params, serialize};
use urdr_xml_validate::rng::Resolver;
use urdr_xml_validate::schematron::{self, Options, SVRL_NAMESPACE};
use urdr_xml_validate::xpath::{XPathCompiler, XPathLanguage, XPathStaticContext};

/// The share of cases that must pass (SA-12's acceptance bar).
const REQUIRED: f64 = 0.90;

/// The namespace of the suite's own elements.
const SUITE: &str = "tag:dmaus@dmaus.name,2019:Schematron:Testsuite";

/// Where a case's files live: `http://schematron.invalid/<filename>`.
const BASE: &str = "http://schematron.invalid/";

fn suite_dir() -> PathBuf {
    match std::env::var_os("URDR_SCHEMATRON_TESTS_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/schematron"),
    }
}

fn require_testdata() -> bool {
    std::env::var("URDR_REQUIRE_TESTDATA").is_ok_and(|v| v != "0" && !v.is_empty())
}

fn compiler() -> Arc<dyn XPathCompiler> {
    Arc::new(urdr_xq_exec::SchemaXPath)
}

fn is_suite(node: &NodeHandle, local: &str) -> bool {
    node.kind() == NodeKind::Element
        && node
            .name()
            .is_some_and(|n| n.namespace() == Some(SUITE) && n.local_name() == local)
}

fn elements(node: &NodeHandle) -> impl Iterator<Item = NodeHandle> + '_ {
    node.children().filter(|c| c.kind() == NodeKind::Element)
}

fn attr(node: &NodeHandle, name: &str) -> Option<String> {
    node.attributes()
        .find(|a| {
            a.name()
                .is_some_and(|n| n.namespace().is_none() && n.local_name() == name)
        })
        .map(|a| a.string_value())
}

fn child(node: &NodeHandle, local: &str) -> Option<NodeHandle> {
    elements(node).find(|c| is_suite(c, local))
}

/// An element of the case file as a document of its own, with the
/// namespaces in scope where it stands, read with base URI `uri`.
fn document(element: &NodeHandle, uri: &str) -> NodeHandle {
    let text = serialize(
        &Sequence::one(Item::Node(element.clone())),
        &Params::default(),
    )
    .unwrap();
    parse_tree(
        text.as_bytes(),
        ParseOptions {
            base_uri: Some(uri),
            ..ParseOptions::default()
        },
    )
    .unwrap()
    .root_handle()
}

/// The files of one case, by absolute URI.
struct Files(HashMap<String, NodeHandle>);

impl Resolver for Files {
    fn resolve(&self, uri: &str) -> Result<Option<NodeHandle>, String> {
        Ok(self.0.get(uri).cloned())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    Valid,
    Invalid,
    Error,
}

/// Runs one case; `Err` says why it failed.
fn run_case(case: &NodeHandle, compiler: &dyn XPathCompiler) -> Result<(), String> {
    let expect = match attr(case, "expect").as_deref() {
        Some("valid") => Expect::Valid,
        Some("invalid") => Expect::Invalid,
        Some("error") => Expect::Error,
        other => return Err(format!("unknown expectation {other:?}")),
    };
    let documents = child(case, "documents").ok_or("no documents")?;
    let mut files = HashMap::new();
    let mut primary = None;
    for d in elements(&documents) {
        let name = attr(&d, "filename").ok_or("a document has no filename")?;
        let uri = format!("{BASE}{name}");
        let root = elements(&d).next().ok_or("an empty document")?;
        let doc = document(&root, &uri);
        if is_suite(&d, "primary") {
            primary = Some(doc.clone());
        }
        files.insert(uri, doc);
    }
    let primary = primary.ok_or("no primary document")?;
    let files = Files(files);
    let schemas = child(case, "schemas").ok_or("no schemas")?;
    let options = Options {
        phase: attr(&schemas, "phase"),
    };
    let mut ran = 0;
    for s in elements(&schemas) {
        ran += 1;
        let binding = attr(&s, "queryBinding").unwrap_or_else(|| "xslt".into());
        let schema = document(&s, &format!("{BASE}schema.sch"));
        let report = schematron::load(&schema, compiler, &files)
            .and_then(|sch| schematron::validate_with(&sch, &primary, &options, &files));
        let report = match (report, expect) {
            (Err(_), Expect::Error) => continue,
            (Err(e), _) => return Err(format!("[{binding}] {e}")),
            (Ok(_), Expect::Error) => return Err(format!("[{binding}] no error")),
            (Ok(r), _) => r,
        };
        let messages = report.messages().count();
        match (expect, messages) {
            (Expect::Valid, 0) => {}
            (Expect::Valid, n) => {
                let first = report.messages().next().map(|m| m.test.clone());
                return Err(format!(
                    "[{binding}] {n} messages for a valid document, first {first:?}"
                ));
            }
            (Expect::Invalid, 0) => return Err(format!("[{binding}] no message")),
            _ => {}
        }
        if let Some(ex) = child(case, "expectations") {
            let svrl = parse_tree(report.to_svrl().as_bytes(), ParseOptions::default())
                .map_err(|e| format!("[{binding}] the SVRL does not parse: {e}"))?
                .root_handle();
            let ctx = XPathStaticContext {
                namespaces: vec![("svrl".into(), SVRL_NAMESPACE.into())],
                default_element_namespace: None,
                base_uri: None,
                variables: Vec::new(),
            };
            for e in elements(&ex) {
                let test = attr(&e, "test").ok_or("an expectation has no test")?;
                let ok = compiler
                    .compile(&test, XPathLanguage::XPath31, &ctx)
                    .and_then(|x| x.evaluate_boolean(Some(&Item::Node(svrl.clone())), &[]))
                    .map_err(|err| format!("[{binding}] expectation {test}: {err}"))?;
                if !ok {
                    return Err(format!(
                        "[{binding}] expectation {test} is false on {}",
                        report.to_svrl()
                    ));
                }
            }
        }
    }
    if ran == 0 {
        return Err("no schema".into());
    }
    Ok(())
}

fn case_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for sub in ["core", "svrl"] {
        if let Ok(entries) = std::fs::read_dir(dir.join(sub)) {
            out.extend(
                entries
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "xml")),
            );
        }
    }
    out.sort();
    out
}

#[test]
fn schematron_conformance_suite() {
    let dir = suite_dir();
    let files = case_files(&dir);
    if files.is_empty() {
        assert!(
            !require_testdata(),
            "the Schematron conformance suite is missing at {}",
            dir.display()
        );
        eprintln!(
            "SKIPPED: Schematron conformance suite not found at {} (scripts/fetch-schematron-tests.sh)",
            dir.display()
        );
        return;
    }
    assert_eq!(files.len(), 50, "the pinned suite has 50 cases");
    let compiler = compiler();
    let mut passed = 0;
    let mut report = String::new();
    for f in &files {
        let bytes = std::fs::read(f).unwrap();
        let case = parse_tree(&bytes, ParseOptions::default())
            .unwrap()
            .root_handle();
        let case = elements(&case).next().unwrap();
        let id = attr(&case, "id").unwrap_or_default();
        match run_case(&case, compiler.as_ref()) {
            Ok(()) => {
                passed += 1;
                let _ = writeln!(report, "pass\t{id}");
            }
            Err(why) => {
                let _ = writeln!(report, "FAIL\t{id}\t{why}");
            }
        }
    }
    let share = f64::from(passed) / files.len() as f64;
    eprintln!("{report}");
    eprintln!(
        "Schematron conformance: {passed} of {} cases pass ({:.1}%)",
        files.len(),
        share * 100.0
    );
    if let Some(out) = std::env::var_os("URDR_SCHEMATRON_REPORT") {
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("results.tsv"), &report).unwrap();
    }
    assert!(
        share >= REQUIRED,
        "{passed} of {} cases pass, below {REQUIRED}",
        files.len()
    );
}
