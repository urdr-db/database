//! SA-00: James Clark's RELAX NG test suite (`spectest.xml` from
//! `relaxng/jing-trang`), see `docs/testing/rngtests.md`.
//!
//! Each test case holds one schema, either `incorrect` (the schema must be
//! rejected) or `correct` followed by documents that are `valid` or
//! `invalid` against it. A case may also hold `resource` and `dir`
//! elements: files that the schema's `include` and `externalRef` name.
//! The harness reads the cases, runs them through a [`Processor`] and
//! prints a report per section of the specification.
//!
//! Set `URDR_RNGTESTS_REPORT` to a directory to also write `summary.md`
//! and `results.tsv` (one line per case) there.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::PathBuf;

use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::rng;

/// Share of schema cases (is the schema correct?) that must give the
/// expected verdict (SA-11).
const REQUIRED_SCHEMA: f64 = 0.95;
/// Share of instance cases (is the document valid?) that must give the
/// expected verdict (SA-11).
const REQUIRED_INSTANCE: f64 = 0.95;
/// Share of compact syntax cases that must give the expected result: an
/// incorrect schema rejected, a correct one read as its XML form (SA-11).
const REQUIRED_COMPACT: f64 = 0.95;

/// The base URI the suite is read with. Resources of a test case live
/// under it: a `resource name="x"` inside `dir name="sub"` is
/// `http://rngtests.invalid/sub/x`, and the schema's relative references
/// resolve against `spectest.xml` in the same directory.
const BASE: &str = "http://rngtests.invalid/spectest.xml";
const DIR: &str = "http://rngtests.invalid/";

fn suite_dir() -> PathBuf {
    match std::env::var_os("URDR_RNGTESTS_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/rngtests"),
    }
}

fn required() -> bool {
    std::env::var("URDR_REQUIRE_TESTDATA").is_ok_and(|v| v != "0" && !v.is_empty())
}

// ---- reading the suite ----

fn local(node: &NodeHandle) -> Option<String> {
    if node.kind() != NodeKind::Element {
        return None;
    }
    node.name()
        .filter(|n| n.namespace().is_none())
        .map(|n| n.local_name().to_owned())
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

/// The one element inside a `correct`, `incorrect`, `valid`, `invalid` or
/// `resource` element.
fn content(node: &NodeHandle) -> Option<NodeHandle> {
    let mut e = elements(node);
    match (e.next(), e.next()) {
        (Some(x), None) => Some(x),
        _ => None,
    }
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

/// One test case of the suite: a schema, the files it may refer to, and
/// the documents to validate against it.
#[derive(Debug)]
struct TestCase {
    /// Position in the suite, from 1.
    number: usize,
    /// The first section of the specification the case names.
    section: String,
    /// `Some(true)` for a `correct` schema, `Some(false)` for an
    /// `incorrect` one; `None` when the case has neither (a suite error).
    correct: Option<bool>,
    schema: Option<NodeHandle>,
    /// The files of the case, by absolute URI.
    resources: HashMap<String, NodeHandle>,
    /// The documents, each with whether it is valid.
    instances: Vec<(bool, Option<NodeHandle>)>,
}

/// One schema or instance case, as the report counts them.
#[derive(Debug)]
struct Case {
    test: usize,
    section: String,
    kind: Kind,
    /// For instances, their position within the test case, from 1.
    index: usize,
}

fn collect_resources(node: &NodeHandle, dir: &str, out: &mut HashMap<String, NodeHandle>) {
    for child in elements(node) {
        match local(&child).as_deref() {
            Some("resource") => {
                if let (Some(name), Some(e)) = (attr(&child, "name"), content(&child)) {
                    out.insert(format!("{dir}{name}"), e);
                }
            }
            Some("dir") => {
                if let Some(name) = attr(&child, "name") {
                    collect_resources(&child, &format!("{dir}{name}/"), out);
                }
            }
            _ => {}
        }
    }
}

/// The first `section` child of a test suite or case.
fn section(node: &NodeHandle) -> Option<String> {
    child_text(node, "section")
}

fn child_text(node: &NodeHandle, name: &str) -> Option<String> {
    elements(node)
        .find(|c| local(c).as_deref() == Some(name))
        .map(|s| s.string_value().trim().to_owned())
}

/// Reads the cases below `node`; a case without a section of its own
/// takes that of the nearest test suite around it (`inherited`).
fn collect_cases(node: &NodeHandle, inherited: &str, out: &mut Vec<TestCase>) {
    for child in elements(node) {
        match local(&child).as_deref() {
            Some("testSuite") => {
                // The suites at the end name no section but say what they
                // test ("Regressions"); that labels them in the report.
                let s = section(&child)
                    .or_else(|| child_text(&child, "documentation"))
                    .unwrap_or_else(|| inherited.to_owned());
                collect_cases(&child, &s, out);
            }
            Some("testCase") => {
                let section = section(&child).unwrap_or_else(|| inherited.to_owned());
                let mut case = TestCase {
                    number: out.len() + 1,
                    section,
                    correct: None,
                    schema: None,
                    resources: HashMap::new(),
                    instances: Vec::new(),
                };
                collect_resources(&child, DIR, &mut case.resources);
                for part in elements(&child) {
                    match local(&part).as_deref() {
                        Some("correct") => {
                            case.correct = Some(true);
                            case.schema = content(&part);
                        }
                        Some("incorrect") => {
                            case.correct = Some(false);
                            case.schema = content(&part);
                        }
                        Some("valid") => case.instances.push((true, content(&part))),
                        Some("invalid") => case.instances.push((false, content(&part))),
                        _ => {}
                    }
                }
                out.push(case);
            }
            _ => {}
        }
    }
}

fn read_suite(path: &std::path::Path) -> Vec<TestCase> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let options = ParseOptions {
        base_uri: Some(BASE),
        ..ParseOptions::default()
    };
    let tree = parse_tree(&bytes, options).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut cases = Vec::new();
    collect_cases(&tree.root_handle(), "", &mut cases);
    cases
}

// ---- running it ----

/// What a processor says about a schema or a document.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Valid,
    Invalid(String),
    NotSupported(String),
}

/// What the harness asks of a RELAX NG validator.
trait Processor {
    /// A schema the processor built.
    type Schema;

    /// Reads `schema` (an element of the suite), finding the files its
    /// `include` and `externalRef` name in `resources` by absolute URI.
    /// Returns the schema when it is correct.
    fn load(
        &mut self,
        schema: &NodeHandle,
        resources: &HashMap<String, NodeHandle>,
    ) -> (Verdict, Option<Self::Schema>);

    /// Validates `instance` (an element of the suite) against `schema`.
    fn validate(&mut self, schema: &Self::Schema, instance: &NodeHandle) -> Verdict;
}

/// Urdr's validator (SA-11).
struct Urdr;

/// Finds a case's files among its resources.
struct Resources<'a>(&'a HashMap<String, NodeHandle>);

impl rng::Resolver for Resources<'_> {
    fn resolve(&self, uri: &str) -> Result<Option<NodeHandle>, String> {
        Ok(self.0.get(uri).cloned())
    }
}

impl Processor for Urdr {
    type Schema = rng::Schema;

    fn load(
        &mut self,
        schema: &NodeHandle,
        resources: &HashMap<String, NodeHandle>,
    ) -> (Verdict, Option<rng::Schema>) {
        match rng::load_with(schema, &Resources(resources)) {
            Ok(s) => (Verdict::Valid, Some(s)),
            Err(e) => (Verdict::Invalid(e.to_string()), None),
        }
    }

    fn validate(&mut self, schema: &rng::Schema, instance: &NodeHandle) -> Verdict {
        match rng::validate(schema, instance) {
            Ok(()) => Verdict::Valid,
            Err(errors) => Verdict::Invalid(
                errors
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Passed,
    Failed(String),
    NotSupported(String),
    /// The case cannot run: the suite does not give what it needs.
    SuiteError(String),
}

impl Outcome {
    fn label(&self) -> &'static str {
        match self {
            Outcome::Passed => "passed",
            Outcome::Failed(_) => "failed",
            Outcome::NotSupported(_) => "not-supported",
            Outcome::SuiteError(_) => "suite-error",
        }
    }

    fn detail(&self) -> &str {
        match self {
            Outcome::Passed => "",
            Outcome::Failed(d) | Outcome::NotSupported(d) | Outcome::SuiteError(d) => d,
        }
    }
}

fn grade(expected_valid: bool, verdict: Verdict) -> Outcome {
    match (expected_valid, verdict) {
        (true, Verdict::Valid) | (false, Verdict::Invalid(_)) => Outcome::Passed,
        (true, Verdict::Invalid(why)) => Outcome::Failed(format!("expected valid: {why}")),
        (false, Verdict::Valid) => Outcome::Failed("expected invalid, got valid".into()),
        (_, Verdict::NotSupported(why)) => Outcome::NotSupported(why),
    }
}

fn run<P: Processor>(p: &mut P, tests: &[TestCase]) -> Vec<(Case, Outcome)> {
    let mut out = Vec::new();
    for t in tests {
        let case = |kind, index| Case {
            test: t.number,
            section: t.section.clone(),
            kind,
            index,
        };
        let (Some(correct), Some(schema)) = (t.correct, &t.schema) else {
            out.push((
                case(Kind::Schema, 0),
                Outcome::SuiteError("no single schema element".into()),
            ));
            continue;
        };
        let (verdict, built) = p.load(schema, &t.resources);
        let schema_failed = matches!(verdict, Verdict::Invalid(_) | Verdict::NotSupported(_));
        let why = match &verdict {
            Verdict::Invalid(w) | Verdict::NotSupported(w) => w.clone(),
            Verdict::Valid => String::new(),
        };
        let not_supported = matches!(verdict, Verdict::NotSupported(_));
        out.push((case(Kind::Schema, 0), grade(correct, verdict)));
        for (i, (valid, instance)) in t.instances.iter().enumerate() {
            let c = case(Kind::Instance, i + 1);
            let outcome = match (instance, &built) {
                (None, _) => Outcome::SuiteError("no single document element".into()),
                (Some(doc), Some(s)) => grade(*valid, p.validate(s, doc)),
                // The schema was not built: its documents cannot be judged.
                (Some(_), None) if not_supported => Outcome::NotSupported(why.clone()),
                (Some(_), None) if schema_failed => {
                    Outcome::Failed(format!("schema rejected: {why}"))
                }
                (Some(_), None) => Outcome::Failed("schema was not built".into()),
            };
            out.push((c, outcome));
        }
    }
    out
}

// ---- reporting ----

#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    passed: usize,
    failed: usize,
    not_supported: usize,
    suite_errors: usize,
}

impl Counts {
    fn add(&mut self, o: &Outcome) {
        match o {
            Outcome::Passed => self.passed += 1,
            Outcome::Failed(_) => self.failed += 1,
            Outcome::NotSupported(_) => self.not_supported += 1,
            Outcome::SuiteError(_) => self.suite_errors += 1,
        }
    }

    fn applicable(&self) -> usize {
        self.passed + self.failed + self.not_supported
    }

    fn share(&self) -> f64 {
        match self.applicable() {
            0 => 1.0,
            #[allow(clippy::cast_precision_loss)] // counts are far below 2^52
            n => self.passed as f64 / n as f64,
        }
    }

    fn row(&self, label: &str) -> String {
        format!(
            "| {label} | {} | {} | {} | {} | {:.1}% |",
            self.passed,
            self.failed,
            self.not_supported,
            self.suite_errors,
            self.share() * 100.0
        )
    }
}

const HEADER: &str = "| Cases | Passed | Failed | Not supported | Suite errors | Pass rate |\n| --- | --- | --- | --- | --- | --- |";

/// The section a case counts under in the report: its top-level section
/// of the specification ("4.5" counts under "4"). Labels that are not
/// section numbers stay whole.
fn chapter(section: &str) -> &str {
    match section.split('.').next() {
        Some(n) if n.parse::<u32>().is_ok() => n,
        _ => section,
    }
}

fn summary(results: &[(Case, Outcome)]) -> (String, BTreeMap<Kind, Counts>) {
    let mut by_kind: BTreeMap<Kind, Counts> = BTreeMap::new();
    let mut by_section: BTreeMap<(u32, String, Kind), Counts> = BTreeMap::new();
    for (c, o) in results {
        by_kind.entry(c.kind).or_default().add(o);
        let ch = chapter(&c.section);
        let order = ch.parse().unwrap_or(u32::MAX);
        by_section
            .entry((order, ch.to_owned(), c.kind))
            .or_default()
            .add(o);
    }
    let mut out = String::new();
    let _ = writeln!(out, "# RELAX NG test suite (spectest.xml)\n\n{HEADER}");
    for (kind, counts) in &by_kind {
        let _ = writeln!(out, "{}", counts.row(&format!("{} cases", kind.label())));
    }
    let _ = writeln!(out, "\n## Per section of the specification\n\n{HEADER}");
    for ((_, section, kind), counts) in &by_section {
        let _ = writeln!(
            out,
            "{}",
            counts.row(&format!("{section} ({})", kind.label()))
        );
    }
    (out, by_kind)
}

fn tsv(results: &[(Case, Outcome)]) -> String {
    let mut out = String::from("test\tsection\tkind\tdocument\tresult\tdetail\n");
    for (c, o) in results {
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}",
            c.test,
            c.section,
            c.kind.label(),
            c.index,
            o.label(),
            o.detail().replace(['\t', '\n'], " ")
        );
    }
    out
}

#[test]
fn relax_ng_test_suite() {
    let path = suite_dir().join("spectest.xml");
    if !path.is_file() {
        assert!(
            !required(),
            "RELAX NG test suite not found at {} (run scripts/fetch-rngtests.sh)",
            path.display()
        );
        eprintln!(
            "SKIPPED: RELAX NG test suite not found at {}",
            path.display()
        );
        return;
    }
    let tests = read_suite(&path);
    let results = run(&mut Urdr, &tests);
    let (report, by_kind) = summary(&results);
    println!("{report}");
    if let Some(out) = std::env::var_os("URDR_RNGTESTS_REPORT") {
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("summary.md"), &report).unwrap();
        std::fs::write(out.join("results.tsv"), tsv(&results)).unwrap();
    }

    // The harness must see the whole suite: the pinned commit has 385 test
    // cases with 580 documents.
    assert_eq!(tests.len(), 385, "test cases read from the suite");
    let schema = by_kind.get(&Kind::Schema).copied().unwrap_or_default();
    let instance = by_kind.get(&Kind::Instance).copied().unwrap_or_default();
    assert_eq!(schema.suite_errors + instance.suite_errors, 0);
    assert!(
        instance.applicable() > 500,
        "only {} documents",
        instance.applicable()
    );
    assert!(
        schema.share() >= REQUIRED_SCHEMA,
        "only {:.1}% of schema cases pass",
        schema.share() * 100.0
    );
    assert!(
        instance.share() >= REQUIRED_INSTANCE,
        "only {:.1}% of instance cases pass",
        instance.share() * 100.0
    );
}

// ---- the compact syntax suite ----

/// One case of `compacttest.xml`: a compact schema, correct or not, and
/// for correct ones the XML schema it stands for.
struct CompactCase {
    number: usize,
    correct: bool,
    text: String,
    texts: HashMap<String, String>,
    xml: Option<NodeHandle>,
    xml_resources: HashMap<String, NodeHandle>,
}

fn read_compact_suite(path: &std::path::Path) -> Vec<CompactCase> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let options = ParseOptions {
        base_uri: Some(BASE),
        ..ParseOptions::default()
    };
    let tree = parse_tree(&bytes, options).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let root = tree.root_handle();
    let suite = elements(&root).next().unwrap();
    let mut out = Vec::new();
    for case in elements(&suite).filter(|c| local(c).as_deref() == Some("testCase")) {
        let mut c = CompactCase {
            number: out.len() + 1,
            correct: false,
            text: String::new(),
            texts: HashMap::new(),
            xml: None,
            xml_resources: HashMap::new(),
        };
        for part in elements(&case) {
            match local(&part).as_deref() {
                Some("compact") => {
                    for x in elements(&part) {
                        match local(&x).as_deref() {
                            Some("correct") => {
                                c.correct = true;
                                c.text = x.string_value();
                            }
                            Some("incorrect") => c.text = x.string_value(),
                            Some("resource") => {
                                if let Some(name) = attr(&x, "name") {
                                    c.texts.insert(format!("{DIR}{name}"), x.string_value());
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Some("xml") => {
                    collect_resources(&part, DIR, &mut c.xml_resources);
                    c.xml = elements(&part)
                        .find(|x| local(x).as_deref() == Some("correct"))
                        .and_then(|x| content(&x));
                }
                _ => {}
            }
        }
        out.push(c);
    }
    out
}

/// Finds a compact case's files: compact text, or XML elements.
struct CompactResources<'a>(&'a HashMap<String, String>, &'a HashMap<String, NodeHandle>);

impl rng::Resolver for CompactResources<'_> {
    fn resolve(&self, uri: &str) -> Result<Option<NodeHandle>, String> {
        Ok(self.1.get(uri).cloned())
    }

    fn resolve_compact(&self, uri: &str) -> Result<Option<String>, String> {
        Ok(self.0.get(uri).cloned())
    }
}

/// Grades one compact case. An incorrect schema must be rejected. A
/// correct one is correct compact syntax, but need not be a correct
/// RELAX NG schema (some start with a value, to test its translation):
/// it must be read exactly as its XML form is, giving the same simplified
/// schema, or be rejected when the XML form is.
fn grade_compact(c: &CompactCase) -> Outcome {
    let (no_texts, no_nodes) = (HashMap::new(), HashMap::new());
    let compact = rng::load_compact(
        &c.text,
        Some("http://rngtests.invalid/compact.rnc"),
        &CompactResources(&c.texts, &no_nodes),
    );
    if !c.correct {
        return match compact {
            Err(_) => Outcome::Passed,
            Ok(_) => Outcome::Failed("expected incorrect, got correct".into()),
        };
    }
    let Some(xml) = &c.xml else {
        return match compact {
            Ok(_) => Outcome::Passed,
            Err(e) => Outcome::Failed(format!("expected correct: {e}")),
        };
    };
    let xml = rng::load_with(xml, &CompactResources(&no_texts, &c.xml_resources));
    match (compact, xml) {
        (Ok(a), Ok(b)) if a.simplified_form() == b.simplified_form() => Outcome::Passed,
        (Ok(a), Ok(b)) => Outcome::Failed(format!(
            "differs from the XML form: {} vs {}",
            a.simplified_form(),
            b.simplified_form()
        )),
        (Err(_), Err(_)) => Outcome::Passed,
        (Err(e), Ok(_)) => Outcome::Failed(format!("expected correct: {e}")),
        (Ok(_), Err(e)) => Outcome::Failed(format!("the XML form is rejected ({e}), this is not")),
    }
}

#[test]
fn relax_ng_compact_test_suite() {
    let path = suite_dir().join("compacttest.xml");
    if !path.is_file() {
        assert!(
            !required(),
            "RELAX NG compact test suite not found at {} (run scripts/fetch-rngtests.sh)",
            path.display()
        );
        eprintln!(
            "SKIPPED: RELAX NG compact test suite not found at {}",
            path.display()
        );
        return;
    }
    let cases = read_compact_suite(&path);
    let mut counts = Counts::default();
    let mut lines = String::from("test\tresult\tdetail\n");
    for c in &cases {
        let o = grade_compact(c);
        counts.add(&o);
        let _ = writeln!(
            lines,
            "{}\t{}\t{}",
            c.number,
            o.label(),
            o.detail().replace(['\t', '\n'], " ")
        );
    }
    let report = format!(
        "# RELAX NG compact syntax test suite (compacttest.xml)\n\n{HEADER}\n{}\n",
        counts.row("compact schemas")
    );
    println!("{report}");
    if let Some(out) = std::env::var_os("URDR_RNGTESTS_REPORT") {
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("compact-summary.md"), &report).unwrap();
        std::fs::write(out.join("compact-results.tsv"), lines).unwrap();
    }
    // 87 test cases; one more case is marked `bug` and is not a test.
    assert_eq!(cases.len(), 87, "test cases read from the compact suite");
    assert_eq!(counts.suite_errors, 0, "suite errors in the compact suite");
    assert!(
        counts.share() >= REQUIRED_COMPACT,
        "only {:.1}% of compact cases pass",
        counts.share() * 100.0
    );
}

#[test]
fn verdicts_are_graded_against_the_expected_outcome() {
    assert_eq!(grade(true, Verdict::Valid), Outcome::Passed);
    assert_eq!(grade(false, Verdict::Invalid("x".into())), Outcome::Passed);
    assert!(matches!(
        grade(true, Verdict::Invalid("x".into())),
        Outcome::Failed(_)
    ));
    assert!(matches!(grade(false, Verdict::Valid), Outcome::Failed(_)));
    assert!(matches!(
        grade(false, Verdict::NotSupported("x".into())),
        Outcome::NotSupported(_)
    ));
}

#[test]
fn sections_count_under_their_chapter() {
    assert_eq!(chapter("4.5"), "4");
    assert_eq!(chapter("7.1.2"), "7");
    assert_eq!(chapter("3"), "3");
    assert_eq!(chapter("Datatype problems"), "Datatype problems");
}
