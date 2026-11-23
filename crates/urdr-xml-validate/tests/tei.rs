//! TEI P5's `tei_all` schema against the TEI fixture (SA-11), see
//! `docs/testing/tei.md`: the RELAX NG schema in XML syntax and in compact
//! syntax must load, and give the fixture the same verdict and errors;
//! once loaded, validating the fixture takes under 100 ms.
//!
//! The schemas are fetched by `scripts/fetch-tei.sh`. Without them the
//! test prints `SKIPPED` and passes, also in CI, because they come from
//! outside GitHub.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use urdr_xdm::NodeHandle;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::{rng, schematron};

fn tei_dir() -> PathBuf {
    match std::env::var_os("URDR_TEI_DIR") {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/tei"),
    }
}

fn fixture(name: &str) -> NodeHandle {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/fixtures")
        .join(name);
    let bytes = std::fs::read(&path).unwrap();
    parse_tree(&bytes, ParseOptions::default())
        .unwrap()
        .root_handle()
}

/// The errors of a validation, as text; empty when valid.
fn errors(schema: &rng::Schema, doc: &NodeHandle) -> Vec<String> {
    match rng::validate(schema, doc) {
        Ok(()) => Vec::new(),
        Err(e) => e.iter().map(ToString::to_string).collect(),
    }
}

/// The fastest of a few validations of `doc`.
fn fastest(schema: &rng::Schema, doc: &NodeHandle) -> Duration {
    (0..5)
        .map(|_| {
            let t = Instant::now();
            let _ = rng::validate(schema, doc);
            t.elapsed()
        })
        .min()
        .unwrap()
}

#[test]
fn tei_all_in_both_syntaxes_validates_the_fixture() {
    let dir = tei_dir();
    let (rng_path, rnc_path) = (dir.join("tei_all.rng"), dir.join("tei_all.rnc"));
    if !rng_path.is_file() || !rnc_path.is_file() {
        eprintln!(
            "SKIPPED: TEI schemas not found in {} (run scripts/fetch-tei.sh)",
            dir.display()
        );
        return;
    }
    let tree = parse_tree(&std::fs::read(&rng_path).unwrap(), ParseOptions::default()).unwrap();
    let xml = rng::load(&tree.root_handle()).unwrap();
    let text = std::fs::read_to_string(&rnc_path).unwrap();
    let compact = rng::load_compact(&text, None, &rng::NoResources).unwrap();

    let sermo = fixture("Sermo_de_die_iudicii.xml");
    let from_xml = errors(&xml, &sermo);
    assert_eq!(from_xml, errors(&compact, &sermo));
    assert_eq!(from_xml, Vec::<String>::new(), "the fixture is valid TEI");

    // A broken copy gets the same errors from both.
    let broken =
        r#"<TEI xmlns="http://www.tei-c.org/ns/1.0"><teiHeader><bogus/></teiHeader></TEI>"#;
    let broken = parse_tree(broken.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    let from_xml = errors(&xml, &broken);
    assert!(!from_xml.is_empty());
    assert_eq!(from_xml, errors(&compact, &broken));

    let took = fastest(&xml, &sermo);
    println!("validating the fixture against tei_all.rng: {took:?}");
    assert!(took < Duration::from_millis(100), "took {took:?}");
}

/// TEI's Schematron rules, embedded in `tei_all.rng`, run with the query
/// engine's XPath: the fixture passes them, and a document that breaks
/// three of them gets those three messages.
#[test]
fn tei_all_embedded_schematron_runs_on_the_fixture() {
    let path = tei_dir().join("tei_all.rng");
    if !path.is_file() {
        eprintln!("SKIPPED: {} is missing", path.display());
        return;
    }
    let bytes = std::fs::read(&path).unwrap();
    let rng_doc = parse_tree(&bytes, ParseOptions::default())
        .unwrap()
        .root_handle();
    let schema =
        schematron::load_embedded(&rng_doc, &urdr_xq_exec::SchemaXPath, &rng::NoResources).unwrap();
    assert_eq!(schema.query_binding(), "xslt2");
    let options = schematron::Options::default();
    let report =
        schematron::validate(&schema, &fixture("Sermo_de_die_iudicii.xml"), &options).unwrap();
    let patterns = report
        .entries
        .iter()
        .filter(|e| matches!(e, schematron::Entry::ActivePattern { .. }))
        .count();
    // Every pattern of the grammar runs: TEI 4.12 has more than 80.
    assert!(patterns > 80, "{patterns} patterns");
    assert_eq!(report.messages().count(), 0, "{}", report.to_svrl());

    let broken = parse_tree(
        br##"<TEI xmlns="http://www.tei-c.org/ns/1.0"><teiHeader/><text><body><p><ref target="#a" cRef="b">x</ref><date when="2020" notBefore="2019">d</date><l><l>v</l></l></p></body></text></TEI>"##,
        ParseOptions::default(),
    )
    .unwrap()
    .root_handle();
    let report = schematron::validate(&schema, &broken, &options).unwrap();
    let p = "/Q{http://www.tei-c.org/ns/1.0}TEI[1]/Q{http://www.tei-c.org/ns/1.0}text[1]\
             /Q{http://www.tei-c.org/ns/1.0}body[1]/Q{http://www.tei-c.org/ns/1.0}p[1]";
    let mut got: Vec<(String, String)> = report
        .messages()
        .map(|m| (m.location.replace(p, "…"), m.text.clone()))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            (
                "…/Q{http://www.tei-c.org/ns/1.0}date[1]".to_owned(),
                "The @when attribute cannot be used with any other att.datable.w3c attributes."
                    .to_owned()
            ),
            (
                "…/Q{http://www.tei-c.org/ns/1.0}l[1]/Q{http://www.tei-c.org/ns/1.0}l[1]".to_owned(),
                "Abstract model violation: Metrical lines (<l> elements) may not contain <l> or <lg> elements."
                    .to_owned()
            ),
            (
                "…/Q{http://www.tei-c.org/ns/1.0}ref[1]".to_owned(),
                "Only one of the attributes @target and @cRef may be supplied on <ref>.".to_owned()
            ),
        ]
    );
}
