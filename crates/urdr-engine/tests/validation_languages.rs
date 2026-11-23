//! `Validate` in every schema language (protocol 1.7, decision
//! `validate-request`): RELAX NG in XML and compact syntax with the
//! Schematron rules a grammar embeds, standalone ISO Schematron, and DTD,
//! each picked by the document's hints, with stored schemas read through
//! the same sources as XML Schema.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, Engine, IssueSeverity, SchemaLanguage, ScramCredential, Session, StoreMode,
    ValidationReport, ValidationStatus,
};

/// Letters, each with a positive `n` and a `to`; embedded rules check
/// that `n` is positive (an error) and warn about a letter to nobody in
/// particular.
const RNG: &str = r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0"
    xmlns:sch="http://purl.oclc.org/dsdl/schematron"
    ns="urn:example:letters"
    datatypeLibrary="http://www.w3.org/2001/XMLSchema-datatypes">
  <sch:ns prefix="l" uri="urn:example:letters"/>
  <start>
    <element name="letters">
      <oneOrMore>
        <element name="letter">
          <attribute name="n"><data type="integer"/></attribute>
          <element name="to"><text/></element>
          <sch:pattern>
            <sch:rule context="l:letter">
              <sch:assert id="positive" test="xs:integer(@n) gt 0">n must be positive</sch:assert>
              <sch:report role="warning" test="l:to = 'Sir'">a letter to Sir</sch:report>
            </sch:rule>
          </sch:pattern>
        </element>
      </oneOrMore>
    </element>
  </start>
</grammar>"#;

const RNC: &str = r#"default namespace = "urn:example:letters"
start = element letters { element letter { attribute n { xsd:integer }, element to { text } }+ }
"#;

const SCH: &str = r#"<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2">
  <ns prefix="l" uri="urn:example:letters"/>
  <phase id="quick"><active pattern="count"/></phase>
  <pattern id="count">
    <rule context="l:letters">
      <assert test="count(l:letter) le 2">at most two letters</assert>
    </rule>
  </pattern>
  <pattern id="names">
    <rule context="l:to">
      <report role="info" test="string-length(.) lt 2">a short name</report>
    </rule>
  </pattern>
</schema>"#;

const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="to" type="xs:string"/>
</xs:schema>"#;

const DTD: &str = r#"<!ELEMENT letters (letter+)>
<!ELEMENT letter (to)>
<!ATTLIST letter n CDATA #REQUIRED id ID #IMPLIED ref IDREF #IMPLIED>
<!ELEMENT to (#PCDATA)>
"#;

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = e.session("admin");
    a.create_database("d").unwrap();
    for c in ["letters", "schemas"] {
        a.create_collection("d", c).unwrap();
    }
    for (p, s) in [
        ("schemas/letters.rng", RNG),
        ("schemas/rules.sch", SCH),
        ("schemas/rules", SCH),
        ("schemas/to.xsd", XSD),
    ] {
        a.store_document("d", p, StoreMode::Upsert, s.as_bytes().to_vec())
            .unwrap();
    }
    for (p, s) in [("schemas/letters.dtd", DTD), ("schemas/letters.rnc", RNC)] {
        a.store_binary("d", p, StoreMode::Upsert, s.as_bytes().to_vec())
            .unwrap();
    }
    (dir, e)
}

fn check(s: &Session, text: &str) -> ValidationReport {
    s.validate("d", "letters/one.xml", text.as_bytes(), "")
        .unwrap()
}

const RNG_PI: &str = r#"<?xml-model href="../schemas/letters.rng" type="application/xml" schematypens="http://relaxng.org/ns/structure/1.0"?>"#;
const SCH_ON_RNG_PI: &str = r#"<?xml-model href="../schemas/letters.rng" type="application/xml" schematypens="http://purl.oclc.org/dsdl/schematron"?>"#;

fn letters(body: &str) -> String {
    format!(r#"<letters xmlns="urn:example:letters">{body}</letters>"#)
}

#[test]
fn relax_ng_with_its_embedded_rules() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let ok = check(
        &a,
        &format!(
            "{RNG_PI}{}",
            letters(r#"<letter n="1"><to>Ada</to></letter>"#)
        ),
    );
    assert_eq!(ok.status, ValidationStatus::Valid, "{ok:?}");
    assert_eq!(
        ok.languages,
        [SchemaLanguage::RelaxNg, SchemaLanguage::Schematron]
    );
    assert_eq!(ok.schemas, ["/d/schemas/letters.rng"]);
    assert!(ok.issues.is_empty());

    // The grammar's error, with the path in the form XSD gives it.
    let bad = check(&a, &format!("{RNG_PI}{}", letters(r#"<letter n="1"/>"#)));
    assert_eq!(bad.status, ValidationStatus::Invalid);
    let issue = &bad.issues[0];
    assert_eq!(issue.language, SchemaLanguage::RelaxNg);
    assert_eq!(issue.severity, IssueSeverity::Error);
    assert_eq!(
        issue.path,
        "/Q{urn:example:letters}letters[1]/Q{urn:example:letters}letter[1]"
    );

    // The embedded rules: an error, and a warning that alone leaves the
    // document valid.
    let rules = check(
        &a,
        &format!(
            "{RNG_PI}{}",
            letters(r#"<letter n="1"><to>Sir</to></letter><letter n="0"><to>Bo</to></letter>"#)
        ),
    );
    assert_eq!(rules.status, ValidationStatus::Invalid, "{rules:?}");
    let found: Vec<_> = rules
        .issues
        .iter()
        .map(|i| {
            (
                i.language,
                i.severity,
                i.constraint.as_str(),
                i.path.as_str(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                SchemaLanguage::Schematron,
                IssueSeverity::Warning,
                "",
                "/Q{urn:example:letters}letters[1]/Q{urn:example:letters}letter[1]"
            ),
            (
                SchemaLanguage::Schematron,
                IssueSeverity::Error,
                "positive",
                "/Q{urn:example:letters}letters[1]/Q{urn:example:letters}letter[2]"
            ),
        ]
    );
    let warned = check(
        &a,
        &format!(
            "{RNG_PI}{}",
            letters(r#"<letter n="1"><to>Sir</to></letter>"#)
        ),
    );
    assert_eq!(warned.status, ValidationStatus::Valid);
    assert_eq!(warned.issues.len(), 1);
}

#[test]
fn a_schematron_hint_on_the_grammar_runs_its_rules_once() {
    // As TEI documents name tei_all.rng twice: once as RELAX NG, once as
    // Schematron.
    let (_dir, e) = engine();
    let a = e.session("admin");
    let r = check(
        &a,
        &format!(
            "{RNG_PI}\n{SCH_ON_RNG_PI}{}",
            letters(r#"<letter n="0"><to>Bo</to></letter>"#)
        ),
    );
    assert_eq!(r.status, ValidationStatus::Invalid);
    assert_eq!(
        r.languages,
        [SchemaLanguage::RelaxNg, SchemaLanguage::Schematron]
    );
    let positive = r
        .issues
        .iter()
        .filter(|i| i.constraint == "positive")
        .count();
    assert_eq!(positive, 1, "{r:?}");
}

#[test]
fn standalone_schematron_with_a_phase() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let three = letters(
        r#"<letter n="1"><to>A</to></letter><letter n="2"><to>Bo</to></letter><letter n="3"><to>Cy</to></letter>"#,
    );
    let all = check(
        &a,
        &format!(r#"<?xml-model href="../schemas/rules.sch"?>{three}"#),
    );
    assert_eq!(all.status, ValidationStatus::Invalid);
    assert_eq!(all.languages, [SchemaLanguage::Schematron]);
    let kinds: Vec<_> = all
        .issues
        .iter()
        .map(|i| (i.severity, i.message.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (IssueSeverity::Error, "at most two letters"),
            (IssueSeverity::Info, "a short name"),
        ]
    );
    assert_eq!(
        all.issues[1].path,
        "/Q{urn:example:letters}letters[1]/Q{urn:example:letters}letter[1]/Q{urn:example:letters}to[1]"
    );
    let quick = check(
        &a,
        &format!(r#"<?xml-model href="../schemas/rules.sch" phase="quick"?>{three}"#),
    );
    assert_eq!(quick.issues.len(), 1);
}

#[test]
fn dtd_from_the_doctype() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let doc = |body: &str| {
        format!(r#"<!DOCTYPE letters SYSTEM "../schemas/letters.dtd"><letters>{body}</letters>"#)
    };
    let ok = check(&a, &doc(r#"<letter n="1" id="a"><to>Ada</to></letter>"#));
    assert_eq!(ok.status, ValidationStatus::Valid, "{ok:?}");
    assert_eq!(ok.languages, [SchemaLanguage::Dtd]);
    assert_eq!(ok.schemas, ["/d/schemas/letters.dtd"]);

    // A reference to an ID that is not there, found by the server.
    let bad = check(
        &a,
        &doc(
            r#"<letter n="1" id="a"><to>A</to></letter><letter n="2" ref="b"><to>B</to></letter>"#,
        ),
    );
    assert_eq!(bad.status, ValidationStatus::Invalid);
    assert_eq!(bad.issues.len(), 1, "{bad:?}");
    assert_eq!(bad.issues[0].language, SchemaLanguage::Dtd);
    assert_eq!(bad.issues[0].path, "/letters[1]/letter[2]/@ref");

    // An internal subset that declares elements is a schema too.
    let internal = check(
        &a,
        "<!DOCTYPE a [<!ELEMENT a (b)><!ELEMENT b EMPTY>]><a><c/></a>",
    );
    assert_eq!(internal.status, ValidationStatus::Invalid);
    assert_eq!(internal.languages, [SchemaLanguage::Dtd]);

    // One that only declares entities is not.
    let entities = check(&a, r#"<!DOCTYPE a [<!ENTITY e "x">]><a>&e;</a>"#);
    assert_eq!(entities.status, ValidationStatus::NoSchema);

    let gone = check(&a, r#"<!DOCTYPE letters SYSTEM "gone.dtd"><letters/>"#);
    assert_eq!(gone.status, ValidationStatus::NoSchema);
    assert!(gone.note.contains("/d/letters/gone.dtd"), "{}", gone.note);
}

#[test]
fn compact_syntax_and_named_schemas() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let text = letters(r#"<letter n="x"><to>A</to></letter>"#);
    let compact = check(
        &a,
        &format!(
            r#"<?xml-model href="../schemas/letters.rnc" type="application/relax-ng-compact-syntax"?>{text}"#
        ),
    );
    assert_eq!(compact.status, ValidationStatus::Invalid, "{compact:?}");
    assert_eq!(compact.languages, [SchemaLanguage::RelaxNg]);
    assert_eq!(compact.schemas, ["/d/schemas/letters.rnc"]);

    let named = |schema: &str| {
        a.validate("d", "letters/one.xml", text.as_bytes(), schema)
            .unwrap()
    };
    assert_eq!(
        named("/d/schemas/letters.rng").languages[0],
        SchemaLanguage::RelaxNg
    );
    assert_eq!(
        named("../schemas/letters.dtd").languages,
        [SchemaLanguage::Dtd]
    );
    // No telling extension: the document element says.
    let detected = named("/d/schemas/rules");
    assert_eq!(detected.languages, [SchemaLanguage::Schematron]);
    assert_eq!(detected.schemas, ["/d/schemas/rules"]);
}

#[test]
fn hints_in_several_languages_and_what_is_left_out() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let r = check(
        &a,
        &format!(
            r#"{RNG_PI}<?xml-model href="../schemas/missing.sch"?><?xml-model href="x.nvdl" schematypens="http://purl.oclc.org/dsdl/nvdl/ns/structure/1.0"?>{}"#,
            letters(r#"<letter n="1"><to>Ada</to></letter>"#)
        ),
    );
    assert_eq!(r.status, ValidationStatus::Valid, "{r:?}");
    assert!(
        r.note.contains("/d/schemas/missing.sch is not stored"),
        "{}",
        r.note
    );
    assert!(r.note.contains("x.nvdl"), "{}", r.note);
}

#[test]
fn the_schema_s_own_element_wins_over_a_wrong_schematypens() {
    // The TEI fixture names tei_all.xsd with RELAX NG's namespace.
    let (_dir, e) = engine();
    let a = e.session("admin");
    let r = check(
        &a,
        r#"<?xml-model href="../schemas/to.xsd" schematypens="http://relaxng.org/ns/structure/1.0"?><to><b/></to>"#,
    );
    assert_eq!(r.status, ValidationStatus::Invalid, "{r:?}");
    assert_eq!(r.languages, [SchemaLanguage::Xsd]);
    assert_eq!(r.schemas, ["/d/schemas/to.xsd"]);
}
