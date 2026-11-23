//! SA-06: `fn:json-to-xml` with `validate: true()` validates its result
//! against the in-scope schema for the XML representation of JSON.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xdm::Item;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

/// A small schema for part of the XML representation of JSON: maps,
/// arrays and numbers.
const SCHEMA: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="http://www.w3.org/2005/xpath-functions"
    xmlns:j="http://www.w3.org/2005/xpath-functions" elementFormDefault="qualified">
  <xs:complexType name="numberType">
    <xs:simpleContent>
      <xs:extension base="xs:double">
        <xs:attribute name="key" type="xs:string"/>
      </xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:complexType name="containerType">
    <xs:choice minOccurs="0" maxOccurs="unbounded">
      <xs:element ref="j:number"/>
      <xs:element ref="j:array"/>
      <xs:element ref="j:map"/>
    </xs:choice>
    <xs:attribute name="key" type="xs:string"/>
  </xs:complexType>
  <xs:element name="number" type="j:numberType"/>
  <xs:element name="array" type="j:containerType"/>
  <xs:element name="map" type="j:containerType"/>
</xs:schema>"#;

/// Runs `q`, with the schema in scope when `with_schema`, giving its
/// atomic result as text or its error code.
fn run(q: &str, with_schema: bool) -> String {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.namespaces
        .push(("j".into(), "http://www.w3.org/2005/xpath-functions".into()));
    if with_schema {
        let doc = parse_tree(SCHEMA.as_bytes(), ParseOptions::default())
            .unwrap()
            .root_handle();
        ctx.schema = Some(Arc::new(xsd::load(&[doc]).unwrap()));
    }
    let program = match analyze_program(q, &ctx, &NoModules) {
        Ok(p) => p,
        Err(e) => return e.code().to_owned(),
    };
    let namespaces = [(
        "j".to_owned(),
        "http://www.w3.org/2005/xpath-functions".to_owned(),
    )];
    let plan = lower_with(
        &program.main,
        &LowerOptions {
            namespaces: &namespaces,
            schemas: &program.schemas,
            ..LowerOptions::default()
        },
    )
    .unwrap();
    match evaluate_to_sequence(&plan, &DynamicContext::default()) {
        Ok(seq) => seq
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => e.prefixed_code().trim_start_matches("err:").to_owned(),
    }
}

const VALIDATE: &str = "map { 'validate': true() }";

#[test]
fn the_result_has_the_schema_types() {
    let q = format!(
        "data(json-to-xml('[1, 2]', {VALIDATE})/j:array/j:number[1]) instance of xs:double"
    );
    assert_eq!(run(&q, true), "true");
    let q = format!("json-to-xml('{{\"a\": [3]}}', {VALIDATE})//j:number + 1");
    assert_eq!(run(&q, true), "4");
    // Without validation the result stays untyped.
    let q = "data(json-to-xml('[1]')/j:array/j:number) instance of xs:untypedAtomic";
    assert_eq!(run(q, true), "true");
}

#[test]
fn duplicate_keys_are_rejected_when_validating() {
    let q = format!("json-to-xml('{{\"a\": 1, \"a\": 2}}', {VALIDATE})");
    assert_eq!(run(&q, true), "FOJS0003");
    let q = "json-to-xml('[1]', map { 'validate': true(), 'duplicates': 'retain' })";
    assert_eq!(run(q, true), "FOJS0005");
    let q = "count(json-to-xml('{\"a\": 1, \"a\": 2}', map { 'validate': true(), \
             'duplicates': 'use-first' })//j:number)";
    assert_eq!(run(q, true), "1");
}

#[test]
fn without_a_schema_in_scope_the_built_in_one_is_used() {
    // W3C's schema (Functions and Operators 3.1, section C.2) is built
    // in: numbers are finite doubles, strings have an `escaped` flag.
    let q = format!("data(json-to-xml('[1]', {VALIDATE})/j:array/j:number) instance of xs:double");
    assert_eq!(run(&q, false), "true");
    let q =
        format!("json-to-xml('{{\"a\": \"x\"}}', {VALIDATE})/j:map/j:string/@escaped => data()");
    assert_eq!(run(&q, false), "false");
    let q = format!("json-to-xml('{{\"a\": 1, \"a\": 2}}', {VALIDATE})");
    assert_eq!(run(&q, false), "FOJS0003");
}

#[test]
fn analyze_string_results_are_typed() {
    // Functions and Operators 3.1, section 5.6.6: the result has the
    // types of the schema in section C.1, built in.
    let q = "analyze-string('banana', '(b)(anana)')//@nr ! (. instance of attribute(nr, xs:positiveInteger))";
    assert_eq!(run(q, false), "true true");
    let q = "analyze-string('banana', 'a') instance of element(*, xs:untyped)";
    assert_eq!(run(q, false), "false");
    let q = "string(analyze-string('banana', 'n'))";
    assert_eq!(run(q, false), "banana");
}
