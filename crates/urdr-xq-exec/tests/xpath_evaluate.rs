//! `xpath:evaluate` (decision `xsl-evaluate`): XPath compiled while the
//! query runs, with the static context its options give.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const PROLOG: &str = r#"
declare namespace xpath = "urn:urdr:xpath";
declare namespace f = "urn:f";
declare function f:twice($x) { 2 * $x };
declare function f:twice($x, $y) { 2 * ($x + $y) };
"#;

fn run(q: &str) -> Result<String, DynamicError> {
    let q = format!("{PROLOG}{q}");
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(&q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

fn value(q: &str) -> String {
    run(q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

fn error(q: &str) -> String {
    match run(q) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

#[test]
fn evaluates_an_expression_with_variables() {
    assert_eq!(value("xpath:evaluate('1 + 2')"), "3");
    assert_eq!(
        value(
            "xpath:evaluate('$a * $Q{urn:x}b', map { 'variables': map { xs:QName('a'): 6, QName('urn:x', 'b'): 7 } })"
        ),
        "42"
    );
    // The same expression with other values, from the compiled plan.
    assert_eq!(
        value(
            "for $i in 1 to 3 return xpath:evaluate('$i * $i', map { 'variables': map { xs:QName('i'): $i } })"
        ),
        "1 4 9"
    );
}

#[test]
fn the_context_item_is_given_or_absent() {
    assert_eq!(
        value(
            "xpath:evaluate('b/@n || position() || last()', map { 'context-item': <a><b n='x'/></a> })"
        ),
        "x11"
    );
    assert_eq!(error("xpath:evaluate('.')"), "err:XPDY0002");
}

#[test]
fn names_resolve_in_the_given_namespaces() {
    assert_eq!(
        value(
            "xpath:evaluate('p:b/c', map { 'namespaces': map { 'p': 'urn:p', '': 'urn:d' }, 'context-item': <a><b xmlns='urn:p'><c xmlns='urn:d'>ok</c></b></a> })"
        ),
        "<c xmlns=\"urn:d\">ok</c>"
    );
    assert_eq!(
        value("xpath:evaluate('static-base-uri()', map { 'base-uri': 'http://example.com/a' })"),
        "http://example.com/a"
    );
}

#[test]
fn function_items_are_called_by_name() {
    let functions =
        "map { 'namespaces': map { 'g': 'urn:f' }, 'functions': (f:twice#1, f:twice#2) }";
    assert_eq!(
        value(&format!("xpath:evaluate('g:twice(4)', {functions})")),
        "8"
    );
    assert_eq!(
        value(&format!("xpath:evaluate('g:twice(1, 2)', {functions})")),
        "6"
    );
    assert_eq!(
        value(&format!(
            "xpath:evaluate('(1, 2) ! g:twice#1(.)', {functions})"
        )),
        "2 4"
    );
    // A function not given is not there.
    assert_eq!(error("xpath:evaluate('f:twice(4)')"), "err:XPST0081");
    assert_eq!(
        error("xpath:evaluate('g:twice(4)', map { 'namespaces': map { 'g': 'urn:f' } })"),
        "err:XPST0017"
    );
}

#[test]
fn static_errors_keep_their_codes() {
    assert_eq!(error("xpath:evaluate('1 +')"), "err:XPST0003");
    assert_eq!(error("xpath:evaluate('$v')"), "err:XPST0008");
    assert_eq!(error("xpath:evaluate('nope()')"), "err:XPST0017");
    // Options of the wrong type.
    assert_eq!(
        error("xpath:evaluate('1', map { 'variables': map { 'a': 1 } })"),
        "err:XPTY0004"
    );
}
