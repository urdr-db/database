//! The browser's check gives what the server's `Validate` gives (decision
//! `offline-validation`): the same documents, checked against the same
//! schemas by the engine and by this crate, report the same status,
//! languages and issues. The browser's conversation (check, fetch what is
//! needed, check again) is played as Studio plays it.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::Arc;

use urdr_engine::{AccessControl, Engine, ScramCredential, StoreMode, ValidationReport};
use urdr_validate_wasm::{Report, Request, Status, validate};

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

const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:example:notes" xmlns="urn:example:notes"
    elementFormDefault="qualified">
  <xs:include schemaLocation="types.xsd"/>
  <xs:element name="note">
    <xs:complexType>
      <xs:sequence><xs:element name="day" type="day"/></xs:sequence>
      <xs:attribute name="n" type="xs:positiveInteger" use="required"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

const TYPES_XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:example:notes">
  <xs:simpleType name="day"><xs:restriction base="xs:date"/></xs:simpleType>
</xs:schema>"#;

const DTD: &str = r#"<!ELEMENT letters (letter+)>
<!ELEMENT letter (to)>
<!ATTLIST letter n CDATA #REQUIRED id ID #IMPLIED ref IDREF #IMPLIED>
<!ELEMENT to (#PCDATA)>
"#;

const XML_SCHEMAS: [(&str, &str); 5] = [
    ("letters.rng", RNG),
    ("rules.sch", SCH),
    ("rules", SCH),
    ("notes.xsd", XSD),
    ("types.xsd", TYPES_XSD),
];
const TEXT_SCHEMAS: [(&str, &str); 2] = [("letters.dtd", DTD), ("letters.rnc", RNC)];

/// Where the browser finds the schemas: a project's files.
const PROJECT: &str = "project:/";

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = e.session("admin");
    a.create_database("d").unwrap();
    for c in ["letters", "schemas"] {
        a.create_collection("d", c).unwrap();
    }
    for (name, s) in XML_SCHEMAS {
        a.store_document(
            "d",
            &format!("schemas/{name}"),
            StoreMode::Upsert,
            s.as_bytes().to_vec(),
        )
        .unwrap();
    }
    for (name, s) in TEXT_SCHEMAS {
        a.store_binary(
            "d",
            &format!("schemas/{name}"),
            StoreMode::Upsert,
            s.as_bytes().to_vec(),
        )
        .unwrap();
    }
    (dir, e)
}

/// The project's files by URI, as Studio would read them.
fn project() -> HashMap<String, String> {
    XML_SCHEMAS
        .iter()
        .chain(TEXT_SCHEMAS.iter())
        .map(|(n, s)| (format!("{PROJECT}schemas/{n}"), (*s).to_owned()))
        .collect()
}

/// Checks `text` in the browser's way: starting with no schema texts and
/// giving what each check needs, as Studio does.
fn offline(text: &str, schema: &str) -> (Report, usize) {
    let project = project();
    let mut request = Request {
        document: text.to_owned(),
        base: format!("{PROJECT}letters/one.xml"),
        schema: schema.to_owned(),
        files: HashMap::new(),
    };
    for rounds in 1..10 {
        let report = validate(&request).unwrap();
        let new: Vec<&String> = report
            .needed
            .iter()
            .filter(|u| !request.files.contains_key(*u) && project.contains_key(*u))
            .collect();
        if new.is_empty() {
            return (report, rounds);
        }
        for u in new {
            request.files.insert(u.clone(), project[u].clone());
        }
    }
    panic!("the check kept needing more");
}

type Found = Vec<(String, String, String, String, String)>;

fn server_issues(r: &ValidationReport) -> (String, Vec<String>, Found) {
    let status = format!("{:?}", r.status).to_lowercase();
    let languages = r.languages.iter().map(|l| l.name().to_owned()).collect();
    let issues = r
        .issues
        .iter()
        .map(|i| {
            (
                i.language.name().to_owned(),
                format!("{:?}", i.severity),
                i.constraint.clone(),
                i.path.clone(),
                i.message.clone(),
            )
        })
        .collect();
    (status, languages, issues)
}

fn browser_issues(r: &Report) -> (String, Vec<String>, Found) {
    let status = match r.status {
        Status::Valid => "valid",
        Status::Invalid => "invalid",
        Status::NoSchema => "noschema",
    }
    .to_owned();
    let languages = r.languages.iter().map(|l| l.name().to_owned()).collect();
    let issues = r
        .issues
        .iter()
        .map(|i| {
            (
                i.language.name().to_owned(),
                format!("{:?}", i.severity),
                i.constraint.clone(),
                i.path.clone(),
                i.message.clone(),
            )
        })
        .collect();
    (status, languages, issues)
}

fn pi(href: &str, ns: &str) -> String {
    format!(r#"<?xml-model href="{href}" type="application/xml" schematypens="{ns}"?>"#)
}

const RNG_NS: &str = "http://relaxng.org/ns/structure/1.0";
const SCH_NS: &str = "http://purl.oclc.org/dsdl/schematron";

fn letters(body: &str) -> String {
    format!(r#"<letters xmlns="urn:example:letters">{body}</letters>"#)
}

/// Documents in every language and mix of hints, valid and not.
fn documents() -> Vec<(String, &'static str)> {
    let rng = pi("../schemas/letters.rng", RNG_NS);
    let sch_on_rng = pi("../schemas/letters.rng", SCH_NS);
    let rnc = pi("../schemas/letters.rnc", RNG_NS);
    let sch = pi("../schemas/rules.sch", SCH_NS);
    let good = r#"<letter n="1"><to>Ada</to></letter>"#;
    let bad =
        r#"<letter n="0"><to>Sir</to></letter><letter n="x"/><letter n="2"><to>B</to></letter>"#;
    let mut out = Vec::new();
    for body in [good, bad] {
        for hints in [
            rng.clone(),
            format!("{rng}\n{sch_on_rng}"),
            rnc.clone(),
            sch.clone(),
            format!("{rnc}{sch}"),
        ] {
            out.push((format!("{hints}{}", letters(body)), ""));
        }
        let plain = format!(
            "<letters>{}</letters>",
            body.replace("<letter n=\"x\"/>", "<letter/>")
        );
        out.push((
            format!("<!DOCTYPE letters SYSTEM \"../schemas/letters.dtd\">{plain}"),
            "",
        ));
        out.push((plain.clone(), "../schemas/letters.dtd"));
        out.push((letters(body), "../schemas/rules"));
    }
    for note in [
        r#"<note xmlns="urn:example:notes" n="1"><day>2026-11-24</day></note>"#,
        r#"<note xmlns="urn:example:notes" n="0"><day>soon</day></note>"#,
    ] {
        let hinted = note.replacen(
            "<note ",
            r#"<note xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="urn:example:notes ../schemas/notes.xsd" "#,
            1,
        );
        out.push((hinted, ""));
        out.push((note.to_owned(), "../schemas/notes.xsd"));
    }
    // Nothing named, and a language nobody reads.
    out.push((letters(good), ""));
    out.push((
        format!(
            "{}{}",
            pi("x.nvdl", "http://purl.oclc.org/dsdl/nvdl/ns/structure/1.0"),
            letters(good)
        ),
        "",
    ));
    out
}

#[test]
fn the_browser_reports_what_the_server_reports() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    for (text, schema) in documents() {
        let schema_on_server = schema.replace("../schemas/", "/d/schemas/");
        let server = a
            .validate("d", "letters/one.xml", text.as_bytes(), &schema_on_server)
            .unwrap();
        let (browser, _) = offline(&text, schema);
        let mut s = server_issues(&server);
        s.0 = s.0.replace('_', "");
        assert_eq!(browser_issues(&browser), s, "for {text} with {schema:?}");
        assert!(browser.needed.is_empty() || browser.status == Status::NoSchema);
    }
}

#[test]
fn a_check_asks_for_what_it_needs() {
    let text = format!(
        "{}{}",
        pi("../schemas/letters.rng", RNG_NS),
        letters(r#"<letter n="1"><to>Ada</to></letter>"#)
    );
    let first = validate(&Request {
        document: text.clone(),
        base: format!("{PROJECT}letters/one.xml"),
        ..Request::default()
    })
    .unwrap();
    assert_eq!(first.status, Status::NoSchema);
    assert_eq!(first.needed, [format!("{PROJECT}schemas/letters.rng")]);
    assert!(first.note.contains("was not found"), "{}", first.note);

    // An XSD with an include takes two rounds: the schema, then its part.
    let note = r#"<note xmlns="urn:example:notes" n="1"><day>2026-11-24</day></note>"#;
    let (report, rounds) = offline(note, "../schemas/notes.xsd");
    assert_eq!(report.status, Status::Valid, "{report:?}");
    assert_eq!(rounds, 3);
    assert_eq!(
        report.schemas,
        [
            format!("{PROJECT}schemas/notes.xsd"),
            format!("{PROJECT}schemas/types.xsd")
        ]
    );
}

#[test]
fn a_kept_schema_is_read_again_when_its_text_changes() {
    let text = format!("{}{}", pi("s.rng", RNG_NS), "<a/>");
    let uri = format!("{PROJECT}s.rng");
    let schema = |name: &str| {
        format!(
            r#"<element name="{name}" xmlns="http://relaxng.org/ns/structure/1.0"><empty/></element>"#
        )
    };
    let check = |s: String| {
        validate(&Request {
            document: text.clone(),
            base: format!("{PROJECT}one.xml"),
            schema: String::new(),
            files: HashMap::from([(uri.clone(), s)]),
        })
        .unwrap()
        .status
    };
    assert_eq!(check(schema("a")), Status::Valid);
    assert_eq!(check(schema("b")), Status::Invalid);
    assert_eq!(check(schema("a")), Status::Valid);
}

#[test]
fn failures_carry_the_servers_codes() {
    let broken = validate(&Request {
        document: "<a>".to_owned(),
        base: format!("{PROJECT}one.xml"),
        ..Request::default()
    })
    .unwrap_err();
    assert_eq!(broken.code, "DOC0001");
    let unusable = validate(&Request {
        document: format!("{}<a/>", pi("s.rng", RNG_NS)),
        base: format!("{PROJECT}one.xml"),
        schema: String::new(),
        files: HashMap::from([(format!("{PROJECT}s.rng"), "<nonsense".to_owned())]),
    })
    .unwrap_err();
    assert_eq!(unusable.code, "SCHM0001");
}

#[test]
fn requests_and_reports_are_json() {
    let request = urdr_validate_wasm::request_from_json(
        r#"{"document": "<a/>", "base": "project:/one.xml", "files": {"project:/s.rng": "x"}}"#,
    )
    .unwrap();
    assert_eq!(request.files.len(), 1);
    let json = urdr_validate_wasm::result_to_json(&validate(&request));
    assert!(json.contains(r#""status":"no-schema""#), "{json}");
    assert!(urdr_validate_wasm::request_from_json("{}").is_err());
}
