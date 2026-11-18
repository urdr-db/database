//! P0-12 acceptance test: the W3C XML conformance suite (xmlts20130923).
//!
//! Every XML 1.0 (fifth edition) test is run. A `not-wf` test passes when
//! parsing fails; a `valid` or `invalid` test passes when parsing succeeds
//! (the parser does not validate, so invalid documents are still
//! well-formed). `error` tests may go either way and are not counted.
//! External entities are loaded from the suite's own files.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::{Path, PathBuf};

use urdr_xml_parse::{Event, FileResolver, ParseOptions, Parser};

/// Share of tests that must pass.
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

#[derive(Debug)]
struct Test {
    id: String,
    kind: String,
    /// Relative to the suite directory.
    path: String,
    namespaces: bool,
    /// Expected output in James Clark's canonical form.
    output: Option<String>,
}

/// The test-set files named by the suite catalog's entity declarations.
fn set_files(dir: &Path) -> Vec<String> {
    let catalog = std::fs::read_to_string(dir.join("xmlconf.xml")).unwrap();
    let mut files = Vec::new();
    for line in catalog.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("<!ENTITY") {
            if let Some(start) = rest.find("SYSTEM") {
                let quoted = rest[start + 6..].trim();
                let file = quoted.trim_start_matches('"').split('"').next().unwrap();
                files.push(file.to_owned());
            }
        }
    }
    files
}

/// Reads the `TEST` elements of a test-set file with the parser itself.
/// A test-set file is an external parsed entity (it has many `TEST`
/// elements at top level), so it is read through an entity reference.
fn tests_in(dir: &Path, file: &str) -> Vec<Test> {
    let wrapper = format!("<!DOCTYPE x [<!ENTITY set SYSTEM '{file}'>]><x>&set;</x>");
    let bytes = wrapper.into_bytes();
    let resolver = FileResolver::new(dir);
    let options = ParseOptions {
        namespaces: false,
        resolver: Some(&resolver),
        base_uri: Some("xmlconf.xml"),
        ..ParseOptions::default()
    };
    let mut parser = Parser::new(bytes.as_slice(), options).unwrap();
    let set_dir = Path::new(file).parent().unwrap_or(Path::new(""));
    let mut tests = Vec::new();
    while let Some(event) = parser
        .next_event()
        .unwrap_or_else(|e| panic!("{file}: {e}"))
    {
        let Event::StartElement(e) = event else {
            continue;
        };
        if e.name.local != "TEST" {
            continue;
        }
        let attr = |n: &str| {
            e.attributes
                .iter()
                .find(|a| a.name.local == n)
                .map(|a| a.value.clone())
        };
        let version = attr("VERSION").unwrap_or_default();
        let recommendation = attr("RECOMMENDATION").unwrap_or_default();
        let edition = attr("EDITION");
        // XML 1.1 is not supported (decision D12); names follow the fifth
        // edition.
        let xml10 = !version.contains("1.1") || version.contains("1.0");
        let fifth = edition.is_none_or(|e| e.split(' ').any(|x| x == "5"));
        if !xml10 || recommendation.ends_with("1.1") || !fifth {
            continue;
        }
        tests.push(Test {
            id: attr("ID").unwrap_or_default(),
            kind: attr("TYPE").unwrap_or_default(),
            path: set_dir
                .join(attr("URI").unwrap_or_default())
                .to_string_lossy()
                .into_owned(),
            namespaces: attr("NAMESPACE").as_deref() != Some("no"),
            output: attr("OUTPUT").map(|o| set_dir.join(o).to_string_lossy().into_owned()),
        });
    }
    tests
}

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}

/// James Clark's canonical form of a document: the element tree with
/// sorted attributes, escaped text and processing instructions; no
/// comments, declarations or DOCTYPE.
fn canonical(events: &[Event]) -> String {
    let mut out = String::new();
    for e in events {
        match e {
            Event::StartElement(s) => {
                out.push('<');
                out.push_str(&s.name.lexical());
                let mut attrs: Vec<(String, String)> = s
                    .attributes
                    .iter()
                    .map(|a| (a.name.lexical(), a.value.clone()))
                    .collect();
                for n in &s.namespaces {
                    let name = match &n.prefix {
                        Some(p) => format!("xmlns:{p}"),
                        None => "xmlns".to_owned(),
                    };
                    attrs.push((name, n.uri.clone()));
                }
                attrs.sort();
                for (name, value) in attrs {
                    out.push(' ');
                    out.push_str(&name);
                    out.push_str("=\"");
                    escape(&value, &mut out);
                    out.push('"');
                }
                out.push('>');
            }
            Event::EndElement(n) => {
                out.push_str("</");
                out.push_str(&n.lexical());
                out.push('>');
            }
            Event::Text(t) | Event::CData(t) => escape(t, &mut out),
            Event::ProcessingInstruction { target, data } => {
                out.push_str("<?");
                out.push_str(target);
                out.push(' ');
                out.push_str(data);
                out.push_str("?>");
            }
            _ => {}
        }
    }
    out
}

fn parses(dir: &Path, test: &Test) -> Result<(), String> {
    let bytes = std::fs::read(dir.join(&test.path)).map_err(|e| e.to_string())?;
    let resolver = FileResolver::new(dir);
    let options = ParseOptions {
        namespaces: test.namespaces,
        resolver: Some(&resolver),
        base_uri: Some(&test.path),
        ..ParseOptions::default()
    };
    let mut parser = Parser::new(bytes.as_slice(), options).map_err(|e| e.to_string())?;
    let mut events = Vec::new();
    while let Some(e) = parser.next_event().map_err(|e| e.to_string())? {
        events.push(e);
    }
    if let Some(output) = &test.output {
        let expected = std::fs::read_to_string(dir.join(output)).map_err(|e| e.to_string())?;
        // The second canonical form (with notations) is not compared.
        if !expected.contains("<!DOCTYPE") {
            let actual = canonical(&events);
            if actual != expected {
                return Err(format!(
                    "output differs:\n    expected {expected:?}\n    actual   {actual:?}"
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn xml_conformance_suite() {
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
    let mut passed = 0;
    let mut counted = 0;
    let mut failures = Vec::new();
    let mut by_kind = std::collections::BTreeMap::<String, (usize, usize)>::new();
    for file in set_files(&dir) {
        for test in tests_in(&dir, &file) {
            if test.kind == "error" {
                continue;
            }
            let result = parses(&dir, &test);
            let ok = match test.kind.as_str() {
                "not-wf" => result.is_err(),
                _ => result.is_ok(),
            };
            counted += 1;
            let entry = by_kind.entry(test.kind.clone()).or_default();
            entry.1 += 1;
            if ok {
                passed += 1;
                entry.0 += 1;
            } else {
                failures.push(format!(
                    "{} {} ({}): {}",
                    test.kind,
                    test.id,
                    test.path,
                    result.err().unwrap_or_else(|| "parsed".into())
                ));
            }
        }
    }
    for (kind, (p, n)) in &by_kind {
        println!("{kind}: {p}/{n}");
    }
    let share = passed as f64 / counted as f64;
    println!(
        "XML conformance: {passed}/{counted} ({:.1}%)",
        share * 100.0
    );
    for f in &failures {
        println!("  {f}");
    }
    assert!(share >= REQUIRED, "only {:.1}% pass", share * 100.0);
}
