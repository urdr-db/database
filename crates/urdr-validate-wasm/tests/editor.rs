//! What the browser's editor asks of the module besides validation: a
//! schema's outline for suggestions, which is the outline the server's
//! `DescribeSchema` gives for the same document and schema; and static
//! checks of queries and stylesheets, which find their errors without
//! running them and ask for the modules they import.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::Arc;

use urdr_engine::{AccessControl, Engine, ScramCredential, StoreMode};
use urdr_validate_wasm::Request;
use urdr_validate_wasm::outline::{OutlineReport, outline, outline_to_json};
use urdr_validate_wasm::static_check::{
    CheckRequest, check_report_to_json, check_request_from_json, check_xpath, check_xquery,
    check_xslt,
};

const RNG: &str = r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0" ns="urn:example:letters">
  <start>
    <element name="letters">
      <oneOrMore><ref name="letter"/></oneOrMore>
    </element>
  </start>
  <include href="letter.rng"/>
</grammar>"#;

const LETTER_RNG: &str = r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0" ns="urn:example:letters">
  <define name="letter">
    <element name="letter">
      <attribute name="n"/>
      <optional><attribute name="type"><choice><value>draft</value><value>sent</value></choice></attribute></optional>
      <element name="to"><text/></element>
    </element>
  </define>
</grammar>"#;

const RNC: &str = r#"default namespace = "urn:example:letters"
start = element letters { element letter { attribute n { text }, element to { text } }+ }
"#;

const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:example:notes" xmlns="urn:example:notes"
    elementFormDefault="qualified">
  <xs:element name="note">
    <xs:complexType>
      <xs:sequence><xs:element name="day" type="xs:date"/></xs:sequence>
      <xs:attribute name="n" type="xs:positiveInteger" use="required"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

const SCHEMAS: [(&str, &str); 4] = [
    ("letters.rng", RNG),
    ("letter.rng", LETTER_RNG),
    ("letters.rnc", RNC),
    ("notes.xsd", XSD),
];

const PROJECT: &str = "project:/";

fn letters(pi_href: &str) -> String {
    format!(
        r#"<?xml-model href="{pi_href}" schematypens="http://relaxng.org/ns/structure/1.0"?>
<letters xmlns="urn:example:letters"><letter n="1"><to>Ann</to></letter></letters>"#
    )
}

fn notes() -> String {
    r#"<note xmlns="urn:example:notes" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
    xsi:schemaLocation="urn:example:notes ../schemas/notes.xsd" n="1"><day>2026-01-01</day></note>"#
        .to_owned()
}

/// The outline in the browser's way: starting with no schema texts and
/// giving what each request needs, as Studio does.
fn offline(text: &str) -> (OutlineReport, usize) {
    let project: HashMap<String, String> = SCHEMAS
        .iter()
        .map(|(n, s)| (format!("{PROJECT}schemas/{n}"), (*s).to_owned()))
        .collect();
    let mut request = Request {
        document: text.to_owned(),
        base: format!("{PROJECT}letters/one.xml"),
        schema: String::new(),
        files: HashMap::new(),
    };
    for rounds in 1..10 {
        let report = outline(&request).unwrap();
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
    panic!("the outline kept needing more");
}

fn server(text: &str) -> urdr_engine::SchemaDescription {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = e.session("admin");
    a.create_database("d").unwrap();
    for c in ["letters", "schemas"] {
        a.create_collection("d", c).unwrap();
    }
    for (name, s) in SCHEMAS {
        a.store_document(
            "d",
            &format!("schemas/{name}"),
            StoreMode::Upsert,
            s.as_bytes().to_vec(),
        )
        .unwrap_or_else(|_| {
            a.store_binary(
                "d",
                &format!("schemas/{name}"),
                StoreMode::Upsert,
                s.as_bytes().to_vec(),
            )
            .unwrap()
        });
    }
    a.describe_schema("d", "letters/one.xml", text.as_bytes(), "")
        .unwrap()
}

#[test]
fn the_browser_outlines_what_the_server_outlines() {
    for doc in [letters("../schemas/letters.rng"), notes()] {
        let (browser, rounds) = offline(&doc);
        let server = server(&doc);
        assert!(server.found, "{}", server.note);
        assert!(browser.found, "{}", browser.note);
        assert!(rounds >= 2, "the schema texts are asked for");
        assert_eq!(browser.outline, server.outline, "{doc}");
    }
}

#[test]
fn an_outline_says_what_it_allows() {
    let (r, rounds) = offline(&letters("../schemas/letters.rng"));
    // letters.rng first, then the letter.rng it includes.
    assert_eq!(rounds, 3);
    assert_eq!(
        r.schemas,
        [
            "project:/schemas/letters.rng",
            "project:/schemas/letter.rng"
        ]
    );
    let ns = "urn:example:letters".to_owned();
    let letter = r
        .outline
        .elements
        .iter()
        .find(|e| e.name == (ns.clone(), "letter".to_owned()))
        .unwrap();
    assert_eq!(letter.children, [(ns.clone(), "to".to_owned())]);
    let n = letter.attributes.iter().find(|a| a.name.1 == "n").unwrap();
    assert!(n.required);
    let t = letter
        .attributes
        .iter()
        .find(|a| a.name.1 == "type")
        .unwrap();
    assert!(!t.required);
    assert_eq!(t.values, ["draft", "sent"]);
    let json = outline_to_json(&Ok(r));
    assert!(json.contains(r#""local":"letter""#), "{json}");
    assert!(json.contains(r#""values":["draft","sent"]"#), "{json}");
}

#[test]
fn compact_syntax_is_outlined_too() {
    // The server's DescribeSchema does not read compact syntax yet; the
    // browser does.
    let (r, _) = offline(&letters("../schemas/letters.rnc"));
    assert!(r.found, "{}", r.note);
    assert!(r.outline.elements.iter().any(|e| e.name.1 == "letter"));
}

#[test]
fn without_a_schema_the_note_says_why() {
    let (r, _) = offline("<letters/>");
    assert!(!r.found);
    assert!(
        r.note.contains("names no XSD or RELAX NG schema"),
        "{}",
        r.note
    );
    let (r, _) = offline(&letters("../schemas/missing.rng"));
    assert!(!r.found);
    assert_eq!(r.needed, ["project:/schemas/missing.rng"]);
    let e = outline(&Request {
        document: "<a>".to_owned(),
        ..Request::default()
    })
    .unwrap_err();
    assert_eq!(e.code, "DOC0001");
}

fn request(text: &str, uri: &str) -> CheckRequest {
    CheckRequest {
        text: text.to_owned(),
        uri: uri.to_owned(),
        files: HashMap::new(),
    }
}

#[test]
fn a_query_is_checked_without_running_it() {
    let r = check_xquery(&request("1 +", "project:/q.xq"));
    assert_eq!(r.problems.len(), 1);
    assert_eq!(r.problems[0].code, "XPST0003");
    assert!(r.problems[0].span.is_some());
    let r = check_xquery(&request("$undeclared", "project:/q.xq"));
    assert_eq!(r.problems[0].code, "XPST0008");
    let r = check_xquery(&request("for $x in 1 to 3 return $x * 2", "project:/q.xq"));
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    let r = check_xpath(&request("//p[", "project:/q.xpath"));
    assert_eq!(r.problems[0].code, "XPST0003");
}

#[test]
fn a_query_asks_for_the_modules_it_imports() {
    let main = r#"import module namespace l = "urn:lib" at "lib/l.xqm"; l:f()"#;
    let mut r = request(main, "project:/q/main.xq");
    let first = check_xquery(&r);
    assert!(first.problems.is_empty(), "{:?}", first.problems);
    assert_eq!(first.needed, ["project:/q/lib/l.xqm"]);
    r.files.insert(
        "project:/q/lib/l.xqm".to_owned(),
        r#"module namespace l = "urn:lib"; declare function l:f() { 1 };"#.to_owned(),
    );
    let second = check_xquery(&r);
    assert!(second.problems.is_empty(), "{:?}", second.problems);
    assert!(second.needed.is_empty());
    // A wrong arity is now found.
    r.text = main.replace("l:f()", "l:f(1)");
    assert_eq!(check_xquery(&r).problems[0].code, "XPST0017");
}

const XSL: &str =
    r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">"#;

#[test]
fn a_stylesheet_is_checked_without_running_it() {
    let ok = format!(r#"{XSL}<xsl:template match="/"><out/></xsl:template></xsl:stylesheet>"#);
    assert!(
        check_xslt(&request(&ok, "project:/s.xsl"))
            .problems
            .is_empty()
    );
    let bad = format!(
        r#"{XSL}<xsl:template match="/"><xsl:value-of select="1 +"/></xsl:template></xsl:stylesheet>"#
    );
    let r = check_xslt(&request(&bad, "project:/s.xsl"));
    assert_eq!(r.problems.len(), 1);
    assert_eq!(r.problems[0].code, "XPST0003");
    assert!(r.problems[0].line > 0);

    // An undeclared variable, found when the expressions are analysed.
    let undeclared = format!(
        r#"{XSL}<xsl:template match="/"><xsl:value-of select="$nope"/></xsl:template></xsl:stylesheet>"#
    );
    let r = check_xslt(&request(&undeclared, "project:/s.xsl"));
    assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
    assert_eq!(r.problems[0].code, "XPST0008");

    let main = format!(r#"{XSL}<xsl:include href="lib.xsl"/></xsl:stylesheet>"#);
    let mut r = request(&main, "project:/x/main.xsl");
    let first = check_xslt(&r);
    assert!(first.problems.is_empty(), "{:?}", first.problems);
    assert_eq!(first.needed, ["project:/x/lib.xsl"]);
    r.files.insert(
        "project:/x/lib.xsl".to_owned(),
        format!(r#"{XSL}<xsl:template match="/"><xsl:value-of select="1 +"/></xsl:template></xsl:stylesheet>"#),
    );
    let second = check_xslt(&r);
    assert!(second.needed.is_empty());
    assert_eq!(second.problems.len(), 1, "{:?}", second.problems);
    assert_eq!(second.problems[0].code, "XPST0003");
    assert_eq!(
        second.problems[0].uri.as_deref(),
        Some("project:/x/lib.xsl")
    );
}

#[test]
fn check_requests_and_reports_are_json() {
    let r = check_request_from_json(
        r#"{"text":"1 +","uri":"project:/q.xq","files":{"project:/a":"x"}}"#,
    )
    .unwrap();
    assert_eq!(r.files.len(), 1);
    let json = check_report_to_json(&check_xquery(&r));
    assert!(json.contains(r#""code":"XPST0003""#), "{json}");
    assert!(json.contains(r#""needed":[]"#), "{json}");
    assert!(check_request_from_json("{}").is_err());
}
