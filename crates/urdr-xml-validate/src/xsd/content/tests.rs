//! The Unique Particle Attribution check against the reference it
//! replaced ([`Nfa::ambiguous_name_reference`]): while these tests read
//! schemas, every content model the reader checks goes through both, and
//! they must find the same name (or none). The schemas are those of the
//! W3C XSD test suite, TEI's `tei_all.xsd` when `URDR_TEI_XSD` names it,
//! and generated content models.
#![allow(clippy::unwrap_used, clippy::panic)] // Tests may unwrap (CLAUDE.md).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use urdr_xdm::NodeHandle;
use urdr_xml_parse::{ParseOptions, parse_tree};

use super::super::components::Name;
use super::super::read::{SchemaResolver, load_with};

/// What the comparisons on this thread found.
#[derive(Default)]
struct Record {
    /// Content models both checkers saw.
    compared: usize,
    /// Of them, those both found ambiguous.
    ambiguous: usize,
    /// Those they disagree on: the reference's name, then the new one's.
    disagreements: Vec<(Option<Name>, Option<Name>)>,
}

thread_local! {
    static RECORD: RefCell<Record> = RefCell::default();
}

/// Called by `check_model` with what both checkers found.
pub(super) fn compare(reference: Option<Name>, found: &Option<Name>) {
    RECORD.with(|r| {
        let mut r = r.borrow_mut();
        r.compared += 1;
        if reference != *found {
            r.disagreements.push((reference, found.clone()));
        } else if found.is_some() {
            r.ambiguous += 1;
        }
    });
}

fn take() -> Record {
    RECORD.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

fn check(what: &str, record: &Record) {
    eprintln!(
        "{what}: {} content models compared, {} ambiguous, {} disagreements",
        record.compared,
        record.ambiguous,
        record.disagreements.len()
    );
    assert!(
        record.disagreements.is_empty(),
        "{what}: the checkers disagree (reference, new): {:?}",
        &record.disagreements[..record.disagreements.len().min(20)]
    );
}

fn parse(bytes: &[u8], base: &str) -> Option<NodeHandle> {
    let options = ParseOptions {
        base_uri: Some(base),
        ..ParseOptions::default()
    };
    parse_tree(bytes, options).ok().map(|t| t.root_handle())
}

/// Finds included and imported documents as files next to the including
/// one, reading each once.
#[derive(Default)]
struct Files(RefCell<HashMap<PathBuf, NodeHandle>>);

impl Files {
    fn document(&self, path: &Path) -> Option<NodeHandle> {
        let path = path.canonicalize().ok()?;
        if let Some(d) = self.0.borrow().get(&path) {
            return Some(d.clone());
        }
        let bytes = std::fs::read(&path).ok()?;
        let d = parse(&bytes, &path.to_string_lossy())?;
        self.0.borrow_mut().insert(path, d.clone());
        Some(d)
    }
}

impl SchemaResolver for Files {
    fn resolve(
        &self,
        base: Option<&str>,
        location: Option<&str>,
        _: Option<&str>,
    ) -> Result<Option<NodeHandle>, String> {
        let (Some(base), Some(location)) = (base, location) else {
            return Ok(None);
        };
        if location.contains("://") {
            return Ok(None);
        }
        let base = base.strip_prefix("file://").unwrap_or(base);
        let dir = Path::new(base).parent().unwrap_or(Path::new("."));
        Ok(self.document(&dir.join(location)))
    }
}

fn load_file(path: &Path) {
    let files = Files::default();
    if let Some(d) = files.document(path) {
        let _ = load_with(&[d], &files);
    }
}

fn schema_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            schema_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "xsd") {
            out.push(p);
        }
    }
}

/// Every schema document of the W3C XSD test suite, read on its own.
#[test]
fn w3c_suite_models_agree() {
    let dir = match std::env::var_os("URDR_XSDTESTS_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/xsdtests"),
    };
    let mut paths = Vec::new();
    schema_files(&dir, &mut paths);
    if paths.is_empty() {
        let required =
            std::env::var("URDR_REQUIRE_TESTDATA").is_ok_and(|v| v != "0" && !v.is_empty());
        assert!(!required, "XSD test suite not found in {}", dir.display());
        eprintln!("SKIPPED: XSD test suite not found in {}", dir.display());
        return;
    }
    paths.sort();
    take();
    for p in &paths {
        load_file(p);
    }
    let record = take();
    check(
        &format!("W3C XSD test suite ({} schema documents)", paths.len()),
        &record,
    );
    // The suite has thousands of content models, a few dozen of them ambiguous.
    assert!(record.compared > 1000 && record.ambiguous > 10);
}

/// TEI's `tei_all.xsd`, when `URDR_TEI_XSD` names it (the reference takes
/// about a minute on it in a release build).
#[test]
fn tei_models_agree() {
    let Some(path) = std::env::var_os("URDR_TEI_XSD") else {
        eprintln!("SKIPPED: set URDR_TEI_XSD to tei_all.xsd to compare on TEI");
        return;
    };
    take();
    load_file(Path::new(&path));
    let record = take();
    check("tei_all.xsd", &record);
    assert!(record.compared > 100);
}

/// A small random number generator (xorshift), so the generated models
/// are the same on every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// A random particle: element particles (local ones and references to a
/// substitution group and its members), wildcards, and nested sequences
/// and choices, with small occurrence ranges.
fn particle(rng: &mut Rng, depth: u32, out: &mut String) {
    let min = rng.below(3);
    let max = match rng.below(4) {
        0 => "unbounded".to_string(),
        _ => (min.max(1) + rng.below(2)).to_string(),
    };
    let occurs = format!(r#" minOccurs="{min}" maxOccurs="{max}""#);
    let kind = if depth >= 3 {
        rng.below(3)
    } else {
        rng.below(5)
    };
    match kind {
        0 => {
            let name = ["a", "b", "c"][rng.below(3) as usize];
            out.push_str(&format!(
                r#"<xs:element name="{name}" type="xs:string"{occurs}/>"#
            ));
        }
        1 => {
            let name = ["h", "m1", "m2", "g"][rng.below(4) as usize];
            out.push_str(&format!(r#"<xs:element ref="{name}"{occurs}/>"#));
        }
        2 => {
            let ns = ["##any", "##other", "##local", "urn:x", "##targetNamespace"]
                [rng.below(5) as usize];
            let not = match rng.below(4) {
                0 => " notQName=\"##definedSibling\"",
                1 => r#" notQName="a""#,
                _ => "",
            };
            out.push_str(&format!(
                r#"<xs:any namespace="{ns}" processContents="lax"{not}{occurs}/>"#
            ));
        }
        _ => {
            let group = if kind == 3 { "sequence" } else { "choice" };
            out.push_str(&format!("<xs:{group}{occurs}>"));
            for _ in 0..=rng.below(3) {
                particle(rng, depth + 1, out);
            }
            out.push_str(&format!("</xs:{group}>"));
        }
    }
}

/// Generated content models, about a quarter of them ambiguous.
#[test]
fn generated_models_agree() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    take();
    for _ in 0..4000 {
        let mut model = String::new();
        particle(&mut rng, 0, &mut model);
        let group = if rng.below(2) == 0 {
            "sequence"
        } else {
            "choice"
        };
        let schema = format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="h" type="xs:string"/>
  <xs:element name="m1" type="xs:string" substitutionGroup="h"/>
  <xs:element name="m2" type="xs:string" substitutionGroup="m1"/>
  <xs:element name="g" type="xs:string" abstract="true"/>
  <xs:element name="a" type="xs:string" substitutionGroup="g"/>
  <xs:complexType name="t"><xs:{group}>{model}</xs:{group}></xs:complexType>
</xs:schema>"#
        );
        let d = parse(schema.as_bytes(), "file:///generated.xsd").unwrap();
        let _ = load_with(&[d], &Files::default());
    }
    let record = take();
    check("generated models", &record);
    assert!(record.compared > 2000);
    assert!(record.ambiguous > 200 && record.ambiguous < record.compared - 200);
}
