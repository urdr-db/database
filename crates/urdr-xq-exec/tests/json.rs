//! The JSON functions (P1-05): `json-to-xml` and `xml-to-json`.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run(q: &str) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

fn xml(q: &str) -> String {
    run(q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

fn error(q: &str) -> String {
    match run(q) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

const NS: &str = "xmlns=\"http://www.w3.org/2005/xpath-functions\"";

#[test]
fn json_to_xml() {
    assert_eq!(
        xml(r#"json-to-xml('{"a": [1.50, true, null, "x"]}')"#),
        format!(
            "<map {NS}><array key=\"a\"><number>1.50</number><boolean>true</boolean>\
             <null/><string>x</string></array></map>"
        )
    );
    assert_eq!(xml("json-to-xml(())"), "");
    assert_eq!(
        xml(r#"json-to-xml('"\u005c"')"#),
        format!("<string {NS}>\\</string>")
    );
    assert_eq!(
        xml(r#"json-to-xml('"a\u0000"', map { 'escape': true() })"#),
        format!("<string {NS} escaped=\"true\">a\\u0000</string>")
    );
    assert_eq!(
        xml(
            r#"json-to-xml('"oh \uDEAD"', map { 'fallback': function($s) { upper-case($s) => substring(3) } })"#
        ),
        format!("<string {NS}>oh DEAD</string>")
    );
    assert_eq!(
        xml(r#"json-to-xml('{"a": 1, "a": 2}', map { 'duplicates': 'use-first' })"#),
        format!("<map {NS}><number key=\"a\">1</number></map>")
    );
    assert_eq!(
        error(r#"json-to-xml('{"a": 1, "a": 2}', map { 'duplicates': 'reject' })"#),
        "err:FOJS0003"
    );
    // Validation uses the built-in schema for JSON (see json_validate.rs).
    assert_eq!(
        xml("json-to-xml('1', map { 'validate': true() })"),
        format!("<number {NS}>1</number>")
    );
    assert_eq!(
        error("json-to-xml('1', map { 'validate': true(), 'duplicates': 'retain' })"),
        "err:FOJS0005"
    );
    assert_eq!(
        error("json-to-xml('1', map { 'duplicates': 'use-last' })"),
        "err:FOJS0005"
    );
}

#[test]
fn xml_to_json() {
    assert_eq!(
        xml(r#"xml-to-json(json-to-xml('{"a": [1, true, null, "x/\"y"], "b": {}}'))"#),
        r#"{"a":[1,true,null,"x\/\"y"],"b":{}}"#
    );
    assert_eq!(
        xml(&format!(
            "xml-to-json(<string {NS} escaped='true'>\\t/\"</string>)"
        )),
        // An unescaped solidus is escaped too (F&O 3.1, 17.5.4; QT3
        // xml-to-json-072).
        r#""\t\/\"""#
    );
    assert_eq!(
        xml(&format!("xml-to-json(<number {NS}>1e2</number>)")),
        "100"
    );
    assert_eq!(xml("xml-to-json(())"), "");
    // The key of the outermost element is ignored.
    assert_eq!(
        xml(r#"let $x := json-to-xml('{"a": [1]}') return xml-to-json($x//*[@key = 'a'])"#),
        "[1]"
    );
    assert_eq!(error("xml-to-json(<map/>)"), "err:FOJS0006");
    assert_eq!(
        error(&format!("xml-to-json(<map {NS}><number>1</number></map>)")),
        "err:FOJS0006"
    );
    assert_eq!(
        error(&format!(
            "xml-to-json(<map {NS}><null key='a'/><null key='a'/></map>)"
        )),
        "err:FOJS0006"
    );
    assert_eq!(
        error(&format!(
            "xml-to-json(<string {NS} escaped='1'>\\q</string>)"
        )),
        "err:FOJS0007"
    );
    assert_eq!(
        error(&format!("xml-to-json(<number {NS}>INF</number>)")),
        "err:FOJS0006"
    );
}

#[test]
fn json_to_xml_documents_have_the_static_base_uri() {
    assert_eq!(
        xml("declare base-uri 'http://example.org/q/';
             string(base-uri(json-to-xml('true'))), string(base-uri(json-to-xml('1', map { 'fallback': function($s) { $s } })))"),
        "http://example.org/q/ http://example.org/q/"
    );
}
