//! SA-00: the W3C XML Schema test suite (`w3c/xsdtests`), see
//! `docs/testing/xsdtests.md`.
//!
//! The suite lists schema tests ("is this schema valid?") and instance
//! tests ("is this document valid against the group's schema?"), each with
//! its expected outcome. The harness reads the suite's metadata, decides
//! which cases apply to Urdr's processor configuration, runs them through a
//! [`Processor`] and prints a report per contributor and test set.
//!
//! The processor is [`Urdr`]: it reads schemas (SA-01) and validates
//! instances against them (SA-03).
//!
//! Set `URDR_XSDTESTS_REPORT` to a directory to also write `summary.md`,
//! `results.tsv` (one line per case) and `totals.json` (counts per kind)
//! there.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd::{self, Schema, SchemaErrorKind, ValidationErrorKind};

const TS: &str = "http://www.w3.org/XML/2004/xml-schema-test-suite/";
const XLINK: &str = "http://www.w3.org/1999/xlink";

/// Share of applicable schema tests that must give the expected verdict.
/// SA-01 raises it to 0.90.
const REQUIRED_SCHEMA: f64 = 0.0;
/// Share of applicable instance tests that must give the expected verdict.
/// SA-03 raises it to 0.90.
const REQUIRED_INSTANCE: f64 = 0.0;

/// The version and feature tokens of `common/xsts.xsd` that Urdr's
/// processor configuration supports:
///
/// - `1.1`: the validator follows XSD 1.1 (decision `xsd-version`), so
///   cases only for `1.0` do not apply;
/// - `full-xpath-in-CTA`: type alternatives run full XPath (SA-09);
/// - `Unicode_6.0.0`: of the two Unicode versions the suite names, the one
///   closer to the tables Urdr uses.
const CONFIGURATION: &[&str] = &["1.1", "full-xpath-in-CTA", "Unicode_6.0.0"];

/// Test statuses whose expected outcome the suite itself disputes.
const DISPUTED: &[&str] = &["disputed-test", "disputed-spec"];

/// Expected outcomes the specification does not fix.
const NOT_FIXED: &[&str] = &[
    "indeterminate",
    "implementation-defined",
    "implementation-dependent",
    "invalid-latent",
];

fn suite_dir() -> PathBuf {
    match std::env::var_os("URDR_XSDTESTS_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xsdtests"),
    }
}

fn required() -> bool {
    std::env::var("URDR_REQUIRE_TESTDATA").is_ok_and(|v| v != "0" && !v.is_empty())
}

// ---- reading the suite ----

fn read(path: &Path) -> NodeHandle {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let base = path.to_string_lossy();
    let options = ParseOptions {
        base_uri: Some(&base),
        ..ParseOptions::default()
    };
    let tree = parse_tree(&bytes, options).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    tree.root_handle()
}

fn is(node: &NodeHandle, ns: &str, local: &str) -> bool {
    node.kind() == NodeKind::Element
        && node
            .name()
            .is_some_and(|n| n.namespace() == Some(ns) && n.local_name() == local)
}

fn children<'a>(node: &'a NodeHandle, local: &'a str) -> impl Iterator<Item = NodeHandle> + 'a {
    node.children().filter(move |c| is(c, TS, local))
}

fn attr(node: &NodeHandle, ns: Option<&str>, local: &str) -> Option<String> {
    node.attributes()
        .find(|a| {
            a.name()
                .is_some_and(|n| n.namespace() == ns && n.local_name() == local)
        })
        .map(|a| a.string_value())
}

fn document_element(doc: &NodeHandle) -> NodeHandle {
    doc.children()
        .find(|c| c.kind() == NodeKind::Element)
        .unwrap()
}

/// `version` attribute tokens; `None` when the attribute is absent.
fn version(node: &NodeHandle) -> Option<Vec<String>> {
    attr(node, None, "version").map(|v| v.split_whitespace().map(str::to_owned).collect())
}

fn supported(token: &str) -> bool {
    CONFIGURATION.contains(&token)
}

/// On test sets, groups and tests, `version` lists alternatives: the
/// element applies when any token is supported.
fn applies(node: &NodeHandle) -> bool {
    version(node).is_none_or(|v| v.iter().any(|t| supported(t)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Schema,
    Instance,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Schema => "schema",
            Kind::Instance => "instance",
        }
    }
}

/// One schema or instance test, with what the suite expects of Urdr's
/// configuration.
#[derive(Debug)]
struct Case {
    contributor: String,
    set: String,
    group: String,
    name: String,
    kind: Kind,
    /// Documents, relative to the suite directory: the schema documents in
    /// order, or the one instance document.
    documents: Vec<String>,
    expected: Expected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Expected {
    Valid,
    Invalid,
    /// The case is not run, for the reason given.
    Skip(Skip),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Skip {
    /// Only for versions or features Urdr's configuration does not have.
    NotApplicable,
    /// The specification leaves the outcome open.
    NotFixed,
    /// The suite marks the test as disputed.
    Disputed,
    /// The suite's metadata is inconsistent or a file is missing.
    SuiteError(String),
}

impl Skip {
    fn label(&self) -> &'static str {
        match self {
            Skip::NotApplicable => "not applicable",
            Skip::NotFixed => "outcome not fixed",
            Skip::Disputed => "disputed",
            Skip::SuiteError(_) => "suite error",
        }
    }
}

fn expected(test: &NodeHandle, dir: &Path, documents: &[String]) -> Expected {
    if !applies(test) {
        return Expected::Skip(Skip::NotApplicable);
    }
    if let Some(current) = children(test, "current").next() {
        let status = attr(&current, None, "status").unwrap_or_default();
        if DISPUTED.contains(&status.as_str()) {
            return Expected::Skip(Skip::Disputed);
        }
    }
    // On `expected`, `version` lists requirements: it applies when every
    // token is supported.
    let outcomes: Vec<String> = children(test, "expected")
        .filter(|e| version(e).is_none_or(|v| v.iter().all(|t| supported(t))))
        .filter_map(|e| attr(&e, None, "validity"))
        .collect();
    let outcome = match outcomes.as_slice() {
        [] => return Expected::Skip(Skip::NotApplicable),
        [one] => one.as_str(),
        _ => {
            return Expected::Skip(Skip::SuiteError(
                "more than one expected outcome applies".into(),
            ));
        }
    };
    if let Some(missing) = documents.iter().find(|d| !dir.join(d).is_file()) {
        return Expected::Skip(Skip::SuiteError(format!("{missing} is missing")));
    }
    match outcome {
        "valid" => Expected::Valid,
        "invalid" => Expected::Invalid,
        o if NOT_FIXED.contains(&o) => Expected::Skip(Skip::NotFixed),
        o => Expected::Skip(Skip::SuiteError(format!("unknown outcome '{o}'"))),
    }
}

/// `xlink:href` of a document reference, relative to the suite directory.
fn href(node: &NodeHandle, base: &Path) -> String {
    let h = attr(node, Some(XLINK), "href").unwrap_or_default();
    normalize(&base.join(h))
}

/// Joins `..` segments, so paths read the same in the report on every
/// platform.
fn normalize(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
            _ => {}
        }
    }
    parts.join("/")
}

/// Every case of the suite, in suite order, grouped as the suite groups
/// them: a group's instance tests use the schema of its schema test.
fn read_suite(dir: &Path) -> Vec<Vec<Case>> {
    let suite = document_element(&read(&dir.join("suite.xml")));
    assert!(is(&suite, TS, "testSuite"), "suite.xml is not a test suite");
    let mut groups = Vec::new();
    for set_ref in children(&suite, "testSetRef") {
        let file = href(&set_ref, Path::new(""));
        let set_dir = Path::new(&file)
            .parent()
            .unwrap_or(Path::new(""))
            .to_owned();
        let set = document_element(&read(&dir.join(&file)));
        let set_name = attr(&set, None, "name").unwrap_or_default();
        let contributor = attr(&set, None, "contributor").unwrap_or_default();
        let set_applies = applies(&set);
        for group in children(&set, "testGroup") {
            let group_name = attr(&group, None, "name").unwrap_or_default();
            let group_applies = set_applies && applies(&group);
            let mut cases = Vec::new();
            let tests = group
                .children()
                .filter(|c| is(c, TS, "schemaTest") || is(c, TS, "instanceTest"));
            for test in tests {
                let kind = if is(&test, TS, "schemaTest") {
                    Kind::Schema
                } else {
                    Kind::Instance
                };
                let docs = match kind {
                    Kind::Schema => "schemaDocument",
                    Kind::Instance => "instanceDocument",
                };
                let documents: Vec<String> =
                    children(&test, docs).map(|d| href(&d, &set_dir)).collect();
                let expected = if group_applies {
                    expected(&test, dir, &documents)
                } else {
                    Expected::Skip(Skip::NotApplicable)
                };
                cases.push(Case {
                    contributor: contributor.clone(),
                    set: set_name.clone(),
                    group: group_name.clone(),
                    name: attr(&test, None, "name").unwrap_or_default(),
                    kind,
                    documents,
                    expected,
                });
            }
            groups.push(cases);
        }
    }
    groups
}

// ---- the processor under test ----

/// A validator's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Valid,
    Invalid,
    /// The validator cannot decide yet (a feature it does not have).
    NotSupported(String),
}

/// What the harness asks of an XSD validator. Paths are relative to the
/// suite directory; documents they import, include or name in location
/// hints are found next to them.
trait Processor {
    /// A schema the processor built.
    type Schema;

    /// Builds one schema from `documents`, loaded one by one in order,
    /// and says whether it is valid. Returns the schema when it is.
    fn load(&mut self, dir: &Path, documents: &[String]) -> (Verdict, Option<Self::Schema>);

    /// Validates `instance` against `schema`, or against the built-in
    /// components and the instance's own location hints when the group
    /// has no schema test.
    fn validate(&mut self, dir: &Path, schema: Option<&Self::Schema>, instance: &str) -> Verdict;
}

/// Urdr's validator: schemas are read by SA-01 and instances validated by
/// SA-03.
struct Urdr;

/// The schema documents of one schema test, read from the suite's files:
/// those the test names and those they include or import by a relative
/// location. Each file is read once, so a document named twice, or an
/// include cycle, gives the same tree. Locations on the web are not
/// fetched.
#[derive(Default)]
struct Files {
    read: RefCell<HashMap<PathBuf, NodeHandle>>,
}

impl Files {
    fn read(&self, path: &Path) -> Result<NodeHandle, String> {
        let path = normalize_path(path);
        if let Some(root) = self.read.borrow().get(&path) {
            return Ok(root.clone());
        }
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let base = path.to_string_lossy();
        let options = ParseOptions {
            base_uri: Some(&base),
            ..ParseOptions::default()
        };
        // The suite's documents are well-formed; one the parser rejects
        // needs something it lacks (XML 1.1, for one).
        let root = parse_tree(&bytes, options)
            .map_err(|e| e.to_string())?
            .root_handle();
        self.read.borrow_mut().insert(path, root.clone());
        Ok(root)
    }
}

/// `path` without `.` and `..` steps.
fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

impl xsd::SchemaResolver for Files {
    fn resolve(
        &self,
        base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<NodeHandle>, String> {
        let (Some(location), Some(base)) = (location, base) else {
            return Ok(None);
        };
        let Some(dir) = Path::new(base).parent() else {
            return Ok(None);
        };
        let path = dir.join(location);
        if location.contains("://") || !path.is_file() {
            return Ok(None);
        }
        self.read(&path).map(Some)
    }
}

impl Processor for Urdr {
    type Schema = Schema;

    fn load(&mut self, dir: &Path, documents: &[String]) -> (Verdict, Option<Schema>) {
        let files = Files::default();
        let mut roots = Vec::new();
        for doc in documents {
            match files.read(&dir.join(doc)) {
                Ok(root) => roots.push(root),
                Err(e) => return (Verdict::NotSupported(format!("{doc}: {e}")), None),
            }
        }
        match xsd::load_with_xpath(
            &roots,
            &files,
            std::sync::Arc::new(urdr_xq_exec::SchemaXPath),
        ) {
            Ok(schema) => (Verdict::Valid, Some(schema)),
            Err(e) => match e.kind {
                SchemaErrorKind::Invalid(_) => (Verdict::Invalid, None),
                SchemaErrorKind::Unsupported => (Verdict::NotSupported(e.message), None),
            },
        }
    }

    fn validate(&mut self, dir: &Path, schema: Option<&Schema>, instance: &str) -> Verdict {
        let Some(schema) = schema else {
            return Verdict::NotSupported("validation without a schema test".into());
        };
        let path = dir.join(instance);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) => return Verdict::NotSupported(format!("{instance}: {e}")),
        };
        let base = path.to_string_lossy();
        let options = ParseOptions {
            base_uri: Some(&base),
            ..ParseOptions::default()
        };
        let tree = match parse_tree(&bytes, options) {
            Ok(tree) => tree,
            Err(e) => return Verdict::NotSupported(format!("{instance}: {e}")),
        };
        match xsd::validate(schema, &tree.root_handle()) {
            Ok(_) => Verdict::Valid,
            // A construct the validator skipped may hide or cause an error,
            // so any unsupported part makes the verdict unsupported.
            Err(errors) => match errors
                .iter()
                .find(|e| e.kind == ValidationErrorKind::Unsupported)
            {
                Some(e) => Verdict::NotSupported(e.message.clone()),
                None => Verdict::Invalid,
            },
        }
    }
}

// ---- running and reporting ----

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    Passed,
    Failed(String),
    NotSupported(String),
    Skipped(Skip),
}

impl Outcome {
    fn label(&self) -> &'static str {
        match self {
            Outcome::Passed => "passed",
            Outcome::Failed(_) => "failed",
            Outcome::NotSupported(_) => "not supported",
            Outcome::Skipped(s) => s.label(),
        }
    }

    fn detail(&self) -> &str {
        match self {
            Outcome::Failed(d)
            | Outcome::NotSupported(d)
            | Outcome::Skipped(Skip::SuiteError(d)) => d,
            _ => "",
        }
    }
}

/// Compares a verdict with the expected outcome of a case that runs.
fn grade(expected: &Expected, verdict: Verdict) -> Outcome {
    match (expected, verdict) {
        (Expected::Skip(s), _) => Outcome::Skipped(s.clone()),
        (_, Verdict::NotSupported(why)) => Outcome::NotSupported(why),
        (Expected::Valid, Verdict::Valid) | (Expected::Invalid, Verdict::Invalid) => {
            Outcome::Passed
        }
        (Expected::Valid, Verdict::Invalid) => Outcome::Failed("reported invalid".into()),
        (Expected::Invalid, Verdict::Valid) => Outcome::Failed("reported valid".into()),
    }
}

fn run<P: Processor>(processor: &mut P, dir: &Path, groups: &[Vec<Case>]) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    for cases in groups {
        let runs = |c: &Case| !matches!(c.expected, Expected::Skip(_));
        // The group's schema is built once, from its schema test, whenever
        // any case of the group runs: instance tests need it even when the
        // schema test itself does not apply.
        let schema_test = cases.iter().find(|c| c.kind == Kind::Schema);
        let (verdict, schema) = match schema_test {
            Some(test) if cases.iter().any(runs) => processor.load(dir, &test.documents),
            // No schema test: instances use the built-in components.
            None => (Verdict::Valid, None),
            Some(_) => (Verdict::NotSupported(String::new()), None),
        };
        for case in cases {
            let outcome = match (&case.expected, case.kind) {
                (Expected::Skip(s), _) => Outcome::Skipped(s.clone()),
                (_, Kind::Schema) => grade(&case.expected, verdict.clone()),
                (_, Kind::Instance) => match &verdict {
                    Verdict::NotSupported(why) => Outcome::NotSupported(why.clone()),
                    Verdict::Invalid => {
                        Outcome::Failed("the group's schema was reported invalid".into())
                    }
                    Verdict::Valid => match case.documents.first() {
                        Some(doc) => grade(
                            &case.expected,
                            processor.validate(dir, schema.as_ref(), doc),
                        ),
                        None => Outcome::Skipped(Skip::SuiteError("no instance document".into())),
                    },
                },
            };
            outcomes.push(outcome);
        }
    }
    outcomes
}

#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    passed: usize,
    failed: usize,
    not_supported: usize,
    skipped: usize,
}

impl Counts {
    fn add(&mut self, r: &Outcome) {
        match r {
            Outcome::Passed => self.passed += 1,
            Outcome::Failed(_) => self.failed += 1,
            Outcome::NotSupported(_) => self.not_supported += 1,
            Outcome::Skipped(_) => self.skipped += 1,
        }
    }

    /// Cases that count: passed, failed or not supported.
    fn applicable(&self) -> usize {
        self.passed + self.failed + self.not_supported
    }

    fn share(&self) -> f64 {
        if self.applicable() == 0 {
            1.0
        } else {
            self.passed as f64 / self.applicable() as f64
        }
    }

    fn row(&self, label: &str) -> String {
        format!(
            "| {label} | {} | {} | {} | {} | {:.1}% |",
            self.passed,
            self.failed,
            self.not_supported,
            self.skipped,
            self.share() * 100.0
        )
    }
}

const HEADER: &str = "| | passed | failed | not supported | not run | pass rate |\n| --- | --- | --- | --- | --- | --- |";

fn summary(cases: &[&Case], outcomes: &[Outcome]) -> (String, BTreeMap<Kind, Counts>) {
    let mut by_kind: BTreeMap<Kind, Counts> = BTreeMap::new();
    let mut by_set: BTreeMap<(String, String, Kind), Counts> = BTreeMap::new();
    let mut skips: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut suite_errors = BTreeSet::new();
    for (c, r) in cases.iter().zip(outcomes) {
        by_kind.entry(c.kind).or_default().add(r);
        by_set
            .entry((c.contributor.clone(), c.set.clone(), c.kind))
            .or_default()
            .add(r);
        if let Outcome::Skipped(s) = r {
            *skips.entry(s.label()).or_default() += 1;
            if let Skip::SuiteError(e) = s {
                suite_errors.insert(format!("{}/{}/{}: {e}", c.set, c.group, c.name));
            }
        }
    }
    let mut out = String::new();
    let _ = writeln!(out, "# XSD test suite\n");
    let _ = writeln!(out, "Configuration: {}.\n", CONFIGURATION.join(", "));
    let _ = writeln!(out, "{HEADER}");
    for (kind, counts) in &by_kind {
        let _ = writeln!(out, "{}", counts.row(&format!("{} tests", kind.label())));
    }
    let _ = writeln!(out, "\nNot run: {skips:?}.\n");
    let _ = writeln!(out, "## Per test set\n\n{HEADER}");
    for ((contributor, set, kind), counts) in &by_set {
        let label = format!("{contributor} {set} ({})", kind.label());
        let _ = writeln!(out, "{}", counts.row(&label));
    }
    if !suite_errors.is_empty() {
        let _ = writeln!(out, "\n## Suite errors\n");
        for e in &suite_errors {
            let _ = writeln!(out, "- {e}");
        }
    }
    (out, by_kind)
}

/// The counts per kind as JSON, for `scripts/chartbook.sh xsd`:
/// `{"schema": {"passed": 1, "failed": 0, "not_supported": 2, "skipped": 3}, ...}`.
fn totals_json(by_kind: &BTreeMap<Kind, Counts>) -> String {
    let kinds: Vec<String> = by_kind
        .iter()
        .map(|(kind, c)| {
            format!(
                "  \"{}\": {{\"passed\": {}, \"failed\": {}, \"not_supported\": {}, \"skipped\": {}}}",
                kind.label(),
                c.passed,
                c.failed,
                c.not_supported,
                c.skipped
            )
        })
        .collect();
    format!("{{\n{}\n}}\n", kinds.join(",\n"))
}

fn tsv(cases: &[&Case], outcomes: &[Outcome]) -> String {
    let mut out = String::from("set\tgroup\ttest\tkind\tresult\tdetail\n");
    for (c, r) in cases.iter().zip(outcomes) {
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}",
            c.set,
            c.group,
            c.name,
            c.kind.label(),
            r.label(),
            r.detail().replace(['\t', '\n'], " ")
        );
    }
    out
}

#[test]
fn xsd_test_suite() {
    let dir = suite_dir();
    if !dir.join("suite.xml").is_file() {
        assert!(
            !required(),
            "XSD test suite not found in {} (run scripts/fetch-xsdtests.sh)",
            dir.display()
        );
        eprintln!("SKIPPED: XSD test suite not found in {}", dir.display());
        return;
    }
    let groups = read_suite(&dir);
    let outcomes = run(&mut Urdr, &dir, &groups);
    let cases: Vec<&Case> = groups.iter().flatten().collect();
    let (report, by_kind) = summary(&cases, &outcomes);
    println!("{report}");
    if let Some(out) = std::env::var_os("URDR_XSDTESTS_REPORT") {
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("summary.md"), &report).unwrap();
        std::fs::write(out.join("results.tsv"), tsv(&cases, &outcomes)).unwrap();
        std::fs::write(out.join("totals.json"), totals_json(&by_kind)).unwrap();
    }

    // The harness must see the whole suite: a pinned commit with far fewer
    // cases means the metadata was misread.
    let total = cases.len();
    let applicable: usize = by_kind.values().map(Counts::applicable).sum();
    assert!(total > 40_000, "only {total} cases read from the suite");
    assert!(applicable > 30_000, "only {applicable} cases apply");

    let schema = by_kind.get(&Kind::Schema).copied().unwrap_or_default();
    let instance = by_kind.get(&Kind::Instance).copied().unwrap_or_default();
    assert!(
        schema.share() >= REQUIRED_SCHEMA,
        "only {:.1}% of schema tests pass",
        schema.share() * 100.0
    );
    assert!(
        instance.share() >= REQUIRED_INSTANCE,
        "only {:.1}% of instance tests pass",
        instance.share() * 100.0
    );
}

#[test]
fn version_tokens_follow_the_suite_rules() {
    // On tests, any supported token makes the test apply.
    assert!(CONFIGURATION.contains(&"1.1"));
    assert!(!supported("1.0"));
    // On expected outcomes, every token must be supported.
    let all = |tokens: &[&str]| tokens.iter().all(|t| supported(t));
    assert!(all(&["1.1", "full-xpath-in-CTA"]));
    assert!(!all(&["1.1", "restricted-xpath-in-CTA"]));
}

#[test]
fn verdicts_are_graded_against_the_expected_outcome() {
    assert_eq!(grade(&Expected::Valid, Verdict::Valid), Outcome::Passed);
    assert_eq!(grade(&Expected::Invalid, Verdict::Invalid), Outcome::Passed);
    assert!(matches!(
        grade(&Expected::Valid, Verdict::Invalid),
        Outcome::Failed(_)
    ));
    assert!(matches!(
        grade(&Expected::Invalid, Verdict::Valid),
        Outcome::Failed(_)
    ));
    assert!(matches!(
        grade(&Expected::Invalid, Verdict::NotSupported("x".into())),
        Outcome::NotSupported(_)
    ));
    assert_eq!(
        grade(&Expected::Skip(Skip::Disputed), Verdict::Valid),
        Outcome::Skipped(Skip::Disputed)
    );
}

#[test]
fn totals_are_written_per_kind() {
    let mut by_kind = BTreeMap::new();
    by_kind.insert(
        Kind::Schema,
        Counts {
            passed: 3,
            failed: 1,
            not_supported: 2,
            skipped: 4,
        },
    );
    by_kind.insert(Kind::Instance, Counts::default());
    assert_eq!(
        totals_json(&by_kind),
        "{\n  \"schema\": {\"passed\": 3, \"failed\": 1, \"not_supported\": 2, \"skipped\": 4},\n  \"instance\": {\"passed\": 0, \"failed\": 0, \"not_supported\": 0, \"skipped\": 0}\n}\n"
    );
}
