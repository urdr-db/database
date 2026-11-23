//! SA-10 acceptance test: the `valid` and `invalid` tests of the W3C XML
//! conformance suite (xmlts20130923), see `docs/testing/dtd.md`.
//!
//! Each XML 1.0 (fifth edition) test of type `valid` or `invalid` is parsed
//! with external entities loaded from the suite's own files, and its DTD
//! checked by `dtd::validate`. A `valid` test passes with no validity
//! error, an `invalid` test with at least one. A test whose document does
//! not parse fails. `not-wf` and `error` tests are the parser's
//! (`urdr-xml-parse/tests/xmlconf.rs`) and are not counted.
//!
//! Without the suite the test prints `SKIPPED` and passes, unless
//! `URDR_REQUIRE_TESTDATA` is set, as in CI.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::{FileResolver, ParseOptions, parse_document, parse_tree};
use urdr_xml_validate::dtd;

/// The share of tests that must give the expected verdict (SA-10).
const REQUIRED: f64 = 0.95;

fn suite_dir() -> PathBuf {
    match std::env::var_os("URDR_XMLCONF_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xmlconf"),
    }
}

fn required() -> bool {
    std::env::var("URDR_REQUIRE_TESTDATA").is_ok_and(|v| v != "0" && !v.is_empty())
}

struct Test {
    id: String,
    valid: bool,
    /// Relative to the suite directory.
    path: String,
    namespaces: bool,
}

/// The test-set files named by the catalog's entity declarations.
fn set_files(dir: &Path) -> Vec<String> {
    let catalog = std::fs::read_to_string(dir.join("xmlconf.xml")).unwrap();
    catalog
        .lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("<!ENTITY")?;
            let at = rest.find("SYSTEM")?;
            let quoted = rest[at + 6..].trim().trim_start_matches('"');
            Some(quoted.split('"').next()?.to_owned())
        })
        .collect()
}

/// The XML 1.0 fifth-edition `valid` and `invalid` tests of a test-set
/// file, read through an entity reference (a set is an external parsed
/// entity with many `TEST` elements).
fn tests_in(dir: &Path, file: &str) -> Vec<Test> {
    let wrapper = format!("<!DOCTYPE x [<!ENTITY set SYSTEM '{file}'>]><x>&set;</x>");
    let resolver = FileResolver::new(dir);
    let options = ParseOptions {
        namespaces: false,
        resolver: Some(&resolver),
        base_uri: Some("xmlconf.xml"),
        ..ParseOptions::default()
    };
    let tree = parse_tree(wrapper.as_bytes(), options).unwrap();
    let set_dir = Path::new(file).parent().unwrap_or(Path::new(""));
    let root = tree.root_handle();
    let x = root
        .children()
        .find(|c| c.kind() == NodeKind::Element)
        .unwrap();
    let mut all = Vec::new();
    descendants(&x, &mut all);
    let mut out = Vec::new();
    for t in all
        .iter()
        .filter(|c| c.name().is_some_and(|n| n.local_name() == "TEST"))
    {
        let attr = |n: &str| {
            t.attributes()
                .find(|a| a.name().is_some_and(|q| q.local_name() == n))
                .map(|a| a.string_value())
        };
        let version = attr("VERSION").unwrap_or_default();
        let recommendation = attr("RECOMMENDATION").unwrap_or_default();
        let xml10 = (!version.contains("1.1") || version.contains("1.0"))
            && !recommendation.ends_with("1.1");
        let fifth = attr("EDITION").is_none_or(|e| e.split(' ').any(|x| x == "5"));
        let valid = match attr("TYPE").as_deref() {
            Some("valid") => true,
            Some("invalid") => false,
            _ => continue,
        };
        if !xml10 || !fifth {
            continue;
        }
        out.push(Test {
            id: attr("ID").unwrap_or_default(),
            valid,
            path: set_dir
                .join(attr("URI").unwrap_or_default())
                .to_string_lossy()
                .into_owned(),
            namespaces: attr("NAMESPACE").as_deref() != Some("no"),
        });
    }
    out
}

/// The elements below `n`, in document order (test sets nest `TESTCASES`).
fn descendants(n: &NodeHandle, out: &mut Vec<NodeHandle>) {
    for c in n.children().filter(|c| c.kind() == NodeKind::Element) {
        out.push(c.clone());
        descendants(&c, out);
    }
}

/// The validity errors of a test's document.
fn errors(dir: &Path, test: &Test) -> Result<Vec<String>, String> {
    let bytes = std::fs::read(dir.join(&test.path)).map_err(|e| e.to_string())?;
    let resolver = FileResolver::new(dir);
    let options = ParseOptions {
        namespaces: test.namespaces,
        resolver: Some(&resolver),
        base_uri: Some(&test.path),
        ..ParseOptions::default()
    };
    let (tree, doctype) = parse_document(&bytes, options).map_err(|e| e.to_string())?;
    let Some(doctype) = doctype else {
        return Ok(vec!["the document has no document type declaration".into()]);
    };
    Ok(match dtd::validate(&doctype, &tree.root_handle()) {
        Ok(()) => Vec::new(),
        Err(e) => e.iter().map(ToString::to_string).collect(),
    })
}

#[test]
fn xml_conformance_validity() {
    let dir = suite_dir();
    if !dir.join("xmlconf.xml").is_file() {
        assert!(
            !required(),
            "XML conformance suite not found in {}",
            dir.display()
        );
        eprintln!(
            "SKIPPED: XML conformance suite not found in {}",
            dir.display()
        );
        return;
    }
    let (mut passed, mut counted) = (0, 0);
    let mut by_kind = [(0, 0), (0, 0)];
    let mut report = String::new();
    for file in set_files(&dir) {
        for test in tests_in(&dir, &file) {
            counted += 1;
            let kind = usize::from(!test.valid);
            by_kind[kind].1 += 1;
            let (ok, why) = match errors(&dir, &test) {
                Err(e) => (false, format!("does not parse: {e}")),
                Ok(e) if test.valid => (e.is_empty(), e.join("; ")),
                Ok(e) => (!e.is_empty(), "no validity error".into()),
            };
            if ok {
                passed += 1;
                by_kind[kind].0 += 1;
            } else {
                let k = if test.valid { "valid" } else { "invalid" };
                let _ = writeln!(report, "FAIL\t{k}\t{}\t{}\t{why}", test.id, test.path);
            }
        }
    }
    let share = f64::from(passed) / f64::from(counted);
    eprint!("{report}");
    eprintln!("valid: {}/{}", by_kind[0].0, by_kind[0].1);
    eprintln!("invalid: {}/{}", by_kind[1].0, by_kind[1].1);
    eprintln!("DTD validity: {passed}/{counted} ({:.1}%)", share * 100.0);
    assert!(share >= REQUIRED, "only {:.1}% pass", share * 100.0);
}
