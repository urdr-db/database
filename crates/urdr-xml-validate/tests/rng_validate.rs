//! RELAX NG validation (SA-11): schemas in XML syntax, documents checked
//! against them, and the errors reported. The specification's own tests
//! run in `rngtests.rs`.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::HashMap;

use urdr_xdm::NodeHandle;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::rng::{self, Resolver};

fn doc(xml: &str, base: Option<&str>) -> NodeHandle {
    let options = ParseOptions {
        base_uri: base,
        ..ParseOptions::default()
    };
    parse_tree(xml.as_bytes(), options).unwrap().root_handle()
}

fn schema(xml: &str) -> rng::Schema {
    rng::load(&doc(xml, None)).unwrap()
}

fn errors(s: &rng::Schema, xml: &str) -> Vec<String> {
    match rng::validate(s, &doc(xml, None)) {
        Ok(()) => Vec::new(),
        Err(e) => e.iter().map(ToString::to_string).collect(),
    }
}

const BOOK: &str = r#"
<grammar xmlns="http://relaxng.org/ns/structure/1.0"
         datatypeLibrary="http://www.w3.org/2001/XMLSchema-datatypes">
  <start><ref name="book"/></start>
  <define name="book">
    <element name="book">
      <attribute name="year"><data type="gYear"/></attribute>
      <optional><attribute name="lang"><choice><value>la</value><value>cs</value></choice></attribute></optional>
      <oneOrMore><ref name="chapter"/></oneOrMore>
    </element>
  </define>
  <define name="chapter">
    <element name="chapter">
      <interleave>
        <element name="title"><text/></element>
        <zeroOrMore><element name="note"><text/></element></zeroOrMore>
      </interleave>
      <mixed><zeroOrMore><element name="hi"><text/></element></zeroOrMore></mixed>
    </element>
  </define>
</grammar>"#;

#[test]
fn valid_documents_pass() {
    let s = schema(BOOK);
    assert_eq!(
        errors(
            &s,
            "<book year='1410' lang='la'><chapter><note>n</note><title>T</title>Some <hi>text</hi>.</chapter></book>"
        ),
        Vec::<String>::new()
    );
}

#[test]
fn every_error_is_reported_with_its_path() {
    let s = schema(BOOK);
    let e = errors(
        &s,
        "<book year='MCDX' lang='de'><chapter><title>T</title></chapter><preface/><chapter/></book>",
    );
    assert_eq!(e.len(), 4, "{e:#?}");
    assert_eq!(
        e[0],
        "/book/@year: the value 'MCDX' of attribute 'year' is not valid"
    );
    assert_eq!(
        e[1],
        "/book/@lang: the value 'de' of attribute 'lang' is not valid"
    );
    assert!(
        e[2].starts_with(
            "/book/preface[1]: element 'preface' is not allowed here; expected chapter"
        ),
        "{e:#?}"
    );
    assert!(
        e[3].starts_with("/book/chapter[2]: the content of element 'chapter' is incomplete"),
        "{e:#?}"
    );
}

#[test]
fn missing_attributes_are_named() {
    let s = schema(BOOK);
    let e = errors(&s, "<book><chapter><title>T</title></chapter></book>");
    assert_eq!(
        e,
        vec!["/book: element 'book' lacks required attributes: year".to_owned()]
    );
}

#[test]
fn incorrect_schemas_are_rejected_with_a_reason() {
    let bad = r#"<element name="a" xmlns="http://relaxng.org/ns/structure/1.0">
        <group><attribute name="x"/><attribute name="x"/></group></element>"#;
    let e = rng::load(&doc(bad, None)).unwrap_err();
    assert!(e.message.contains("7.3"), "{e}");
    let undefined = r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0">
        <start><ref name="nowhere"/></start></grammar>"#;
    let e = rng::load(&doc(undefined, None)).unwrap_err();
    assert!(e.message.contains("nowhere"), "{e}");
}

struct Files(HashMap<&'static str, NodeHandle>);

impl Resolver for Files {
    fn resolve(&self, uri: &str) -> Result<Option<NodeHandle>, String> {
        Ok(self.0.get(uri).cloned())
    }
}

#[test]
fn includes_are_found_through_the_resolver_and_can_be_overridden() {
    let base = "http://example.org/schemas/";
    let mut files = HashMap::new();
    files.insert(
        "http://example.org/schemas/common.rng",
        doc(
            r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0">
                 <start><ref name="doc"/></start>
                 <define name="doc"><element name="doc"><ref name="body"/></element></define>
                 <define name="body"><text/></define>
               </grammar>"#,
            Some("http://example.org/schemas/common.rng"),
        ),
    );
    let main = doc(
        r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0">
             <include href="common.rng">
               <define name="body"><element name="p"><empty/></element></define>
             </include>
           </grammar>"#,
        Some(&format!("{base}main.rng")),
    );
    let s = rng::load_with(&main, &Files(files)).unwrap();
    assert!(errors(&s, "<doc><p/></doc>").is_empty());
    assert!(!errors(&s, "<doc>text</doc>").is_empty());
    // Without the resolver the include cannot be found.
    let e = rng::load(&main).unwrap_err();
    assert!(e.message.contains("not found"), "{e}");
}

#[test]
fn namespaces_and_qname_values() {
    let s = schema(
        r#"<element name="r" ns="urn:x" xmlns="http://relaxng.org/ns/structure/1.0"
              datatypeLibrary="http://www.w3.org/2001/XMLSchema-datatypes">
             <attribute name="ref"><value type="QName" xmlns:y="urn:y">y:thing</value></attribute>
             <empty/>
           </element>"#,
    );
    assert!(errors(&s, "<r xmlns='urn:x' xmlns:z='urn:y' ref='z:thing'/>").is_empty());
    assert_eq!(
        errors(&s, "<r xmlns='urn:x' xmlns:z='urn:z' ref='z:thing'/>").len(),
        1
    );
    assert_eq!(errors(&s, "<r ref='thing'/>").len(), 1);
}

#[test]
fn a_schema_validates_many_documents() {
    let s = schema(BOOK);
    for _ in 0..3 {
        assert!(errors(&s, "<book year='2026'><chapter><title/></chapter></book>").is_empty());
        assert_eq!(errors(&s, "<book year='2026'/>").len(), 1);
    }
}
