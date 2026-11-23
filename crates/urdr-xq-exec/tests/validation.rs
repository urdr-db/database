//! SA-13: `validate:rng`, `validate:schematron` and their `-report`
//! forms, with schemas given as nodes (or compact syntax as a string).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const SETUP: &str = r#"
let $rng := document { <grammar xmlns="http://relaxng.org/ns/structure/1.0"
    datatypeLibrary="http://www.w3.org/2001/XMLSchema-datatypes">
  <start><element name="book">
    <attribute name="year"><data type="gYear"/></attribute>
    <oneOrMore><element name="chapter"><optional><element name="title"><text/></element></optional></element></oneOrMore>
  </element></start>
</grammar> }
let $sch := <sch:schema xmlns:sch="http://purl.oclc.org/dsdl/schematron">
  <sch:phase id="titles"><sch:active pattern="t"/></sch:phase>
  <sch:pattern id="t"><sch:rule context="chapter">
    <sch:assert test="title">chapter <sch:value-of select="count(preceding-sibling::chapter) + 1"/> has no title</sch:assert>
  </sch:rule></sch:pattern>
  <sch:pattern id="n"><sch:rule context="book">
    <sch:report test="count(chapter) gt 2" role="warning">a long book</sch:report>
  </sch:rule></sch:pattern>
</sch:schema>
let $good := document { <book year="1410"><chapter><title>A</title></chapter></book> }
let $bad := document { <book year="MCDX"><chapter/><chapter><title>B</title></chapter><chapter/></book> }
return "#;

fn run(q: &str) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

fn value(q: &str) -> String {
    let q = format!("{SETUP}{q}");
    run(&q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

fn error(q: &str) -> String {
    match run(&format!("{SETUP}{q}")) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

#[test]
fn relax_ng_answers_valid_or_not() {
    assert_eq!(value("validate:rng($good, $rng)"), "true");
    assert_eq!(value("validate:rng($bad, $rng)"), "false");
    // An element can be checked too, and the schema can be an element.
    assert_eq!(value("validate:rng($good/book, $rng/*)"), "true");
}

#[test]
fn relax_ng_reports_list_the_errors() {
    assert_eq!(
        value("validate:rng-report($bad, $rng)"),
        "<validate:report xmlns:validate=\"urn:urdr:validate\" valid=\"false\">\
         <validate:error path=\"/book/@year\">the value 'MCDX' of attribute 'year' is not valid</validate:error>\
         </validate:report>"
    );
    assert_eq!(
        value("validate:rng-report($good, $rng)/@valid/string()"),
        "true"
    );
    assert_eq!(
        value("count(validate:rng-report($bad, $rng)/validate:error)"),
        "1"
    );
}

#[test]
fn relax_ng_compact_syntax_is_a_string() {
    let rnc = "'element book { attribute year { text }, element chapter { empty }+ }'";
    assert_eq!(
        value(&format!(
            "validate:rng($good, {rnc}, map {{ 'syntax': 'compact' }})"
        )),
        "false"
    );
    assert_eq!(
        value(&format!(
            "validate:rng(document {{ <book year='1'><chapter/></book> }}, {rnc}, map {{ 'syntax': 'compact' }})"
        )),
        "true"
    );
}

#[test]
fn schematron_answers_valid_or_not() {
    assert_eq!(value("validate:schematron($good, $sch)"), "true");
    assert_eq!(value("validate:schematron($bad, $sch)"), "false");
    // A warning alone does not make a document invalid.
    assert_eq!(
        value(
            "validate:schematron(document { <book><chapter><title/></chapter><chapter><title/></chapter><chapter><title/></chapter></book> }, $sch)"
        ),
        "true"
    );
}

#[test]
fn schematron_reports_are_svrl() {
    let svrl = value(
        "validate:schematron-report($bad, $sch)//Q{http://purl.oclc.org/dsdl/svrl}text ! string()",
    );
    assert_eq!(
        svrl,
        "chapter 1 has no title chapter 3 has no title a long book"
    );
    let phase = value(
        "validate:schematron-report($bad, $sch, map { 'phase': 'titles' })//Q{http://purl.oclc.org/dsdl/svrl}text ! string()",
    );
    assert_eq!(phase, "chapter 1 has no title chapter 3 has no title");
}

#[test]
fn bad_schemas_and_arguments_are_errors() {
    assert_eq!(
        error("validate:rng($good, <grammar xmlns='http://relaxng.org/ns/structure/1.0'/>)"),
        "urdr:VALS0001"
    );
    assert_eq!(
        error(
            "validate:schematron($good, <sch:schema xmlns:sch='http://purl.oclc.org/dsdl/schematron'><sch:pattern><sch:rule context='('/></sch:pattern></sch:schema>)"
        ),
        "urdr:VALS0001"
    );
    assert_eq!(
        error("validate:schematron($good, $sch, map { 'phase': 'nope' })"),
        "urdr:VALS0002"
    );
    assert_eq!(error("validate:rng('x', $rng)"), "err:XPTY0004");
    assert_eq!(error("validate:rng($good, 'tei_all')"), "urdr:NIMP0001");
}
