//! P0-09 acceptance: every applicable QT3 query tokenizes.
//!
//! Reads the QT3 suite from `$URDR_QT3_DIR`, or `testdata/qt3` at the workspace
//! root (fetched by `scripts/fetch-testdata.sh`, work package P0-01). A query may
//! fail to tokenize only with an error code the test expects.
//!
//! When the suite is not present the test reports that and passes, so that the
//! workspace builds before the harness lane lands; the QT3 runner (P0-02) runs
//! this check against the full suite in CI.

use std::fs;
use std::path::{Path, PathBuf};

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};
use urdr_xq_syntax::Language;

fn qt3_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("URDR_QT3_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/qt3"));
    dir.join("catalog.xml").is_file().then_some(dir)
}

const XQ31: &[&str] = &["XQ31", "XQ31+", "XQ30+", "XQ10+"];
const XP31: &[&str] = &["XP31", "XP31+", "XP30+", "XP20+"];

/// Which 3.1 languages a `spec` dependency value admits: (XPath, XQuery).
fn spec_languages(value: &str) -> (bool, bool) {
    let has = |set: &[&str]| value.split_whitespace().any(|v| set.contains(&v));
    (has(XP31), has(XQ31))
}

struct Case {
    name: String,
    query: String,
    language: Language,
    expected_errors: Vec<String>,
}

fn attr(e: &quick_xml::events::BytesStart<'_>, name: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == name)
        .and_then(|a| {
            a.normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned())
        })
}

fn read_test_set(path: &Path) -> Vec<Case> {
    let Ok(xml) = fs::read_to_string(path) else {
        panic!("cannot read {}", path.display());
    };
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut reader = Reader::from_str(&xml);
    let mut cases = Vec::new();
    let mut set_langs = (true, true);
    let mut in_case = false;
    let mut in_result = false;
    let mut in_test = false;
    let mut case_langs = (true, true);
    let mut case_applies = true;
    let mut name = String::new();
    let mut query = String::new();
    let mut expected_errors = Vec::new();
    loop {
        let event = match reader.read_event() {
            Ok(e) => e,
            Err(e) => panic!("{}: {e}", path.display()),
        };
        match event {
            Event::Start(e) | Event::Empty(e) => {
                let local = e.local_name();
                match local.as_ref() {
                    b"test-case" => {
                        in_case = true;
                        case_langs = (true, true);
                        case_applies = true;
                        name = attr(&e, b"name").unwrap_or_default();
                        query.clear();
                        expected_errors.clear();
                    }
                    b"dependency" if attr(&e, b"type").as_deref() == Some("spec") => {
                        let (xp, xq) = spec_languages(&attr(&e, b"value").unwrap_or_default());
                        let langs = if in_case {
                            &mut case_langs
                        } else {
                            &mut set_langs
                        };
                        langs.0 &= xp;
                        langs.1 &= xq;
                    }
                    // XML 1.1 is not supported yet (design decision D12).
                    b"dependency"
                        if in_case
                            && attr(&e, b"type").as_deref() == Some("xml-version")
                            && attr(&e, b"value").is_some_and(|v| !v.contains("1.0"))
                            && attr(&e, b"satisfied").as_deref() != Some("false") =>
                    {
                        case_applies = false;
                    }
                    b"test" if in_case => {
                        if let Some(file) = attr(&e, b"file") {
                            query = fs::read_to_string(dir.join(&file)).unwrap_or_default();
                        } else {
                            in_test = true;
                        }
                    }
                    b"result" => in_result = true,
                    b"error" if in_result => {
                        expected_errors.extend(attr(&e, b"code"));
                    }
                    _ => {}
                }
            }
            Event::Text(t) if in_test => {
                if let Ok(text) = t.xml10_content() {
                    query.push_str(&text);
                }
            }
            Event::GeneralRef(r) if in_test => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    query.push(c);
                } else {
                    let name = r.decode().map(|n| n.into_owned()).unwrap_or_default();
                    query.push_str(match name.as_str() {
                        "lt" => "<",
                        "gt" => ">",
                        "amp" => "&",
                        "quot" => "\"",
                        "apos" => "'",
                        other => panic!("{}: unknown entity &{other};", path.display()),
                    });
                }
            }
            Event::CData(t) if in_test => {
                query.push_str(&String::from_utf8_lossy(&t));
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"test" => in_test = false,
                b"result" => in_result = false,
                b"test-case" => {
                    in_case = false;
                    let xp = set_langs.0 && case_langs.0;
                    let xq = set_langs.1 && case_langs.1;
                    if case_applies && (xp || xq) {
                        cases.push(Case {
                            name: std::mem::take(&mut name),
                            query: std::mem::take(&mut query),
                            language: if xq {
                                Language::XQuery
                            } else {
                                Language::XPath
                            },
                            expected_errors: std::mem::take(&mut expected_errors),
                        });
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    cases
}

fn test_set_files(root: &Path) -> Vec<PathBuf> {
    let Ok(xml) = fs::read_to_string(root.join("catalog.xml")) else {
        panic!("cannot read the QT3 catalog");
    };
    let mut reader = Reader::from_str(&xml);
    let mut files = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) if e.local_name().as_ref() == b"test-set" => {
                if let Some(file) = attr(&e, b"file") {
                    files.push(root.join(file));
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => panic!("catalog.xml: {e}"),
            _ => {}
        }
    }
    files
}

#[test]
fn every_qt3_query_tokenizes() {
    let Some(root) = qt3_dir() else {
        eprintln!("QT3 suite not found; set URDR_QT3_DIR or run scripts/fetch-testdata.sh");
        return;
    };
    let mut total = 0usize;
    let mut failures = Vec::new();
    for file in test_set_files(&root) {
        for case in read_test_set(&file) {
            total += 1;
            if let Err(e) = urdr_xq_syntax::tokenize(&case.query, case.language) {
                if !case.expected_errors.iter().any(|c| c == e.code()) {
                    failures.push(format!("{}: {e}", case.name));
                }
            }
        }
    }
    eprintln!(
        "tokenized {total} QT3 queries, {} unexpected failures",
        failures.len()
    );
    assert!(total > 20_000, "only {total} test cases found");
    assert!(
        failures.is_empty(),
        "{} queries failed to tokenize:\n{}",
        failures.len(),
        failures
            .iter()
            .take(50)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
