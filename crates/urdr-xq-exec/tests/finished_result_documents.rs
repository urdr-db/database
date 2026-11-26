//! `urdr:result-document` and `urdr:result-documents`: the result
//! documents a run has finished, known beyond a caught error.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run(q: &str) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let seq =
        evaluate_to_sequence(&plan, &DynamicContext::default()).map_err(|e| e.code.to_string())?;
    let mut params = Params::for_method(Method::Adaptive);
    params.item_separator = Some(" ".into());
    Ok(serialize(&seq, &params).unwrap())
}

#[test]
fn the_call_gives_its_second_argument() {
    assert_eq!(run("urdr:result-document('a.xml', 7)").unwrap(), "7");
    assert_eq!(
        run("urdr:result-document('a.xml', map { 'k': 1 })?k").unwrap(),
        "1"
    );
}

#[test]
fn every_finished_one_is_listed_in_order() {
    assert_eq!(run("urdr:result-documents()").unwrap(), "");
    assert_eq!(
        run("(urdr:result-document('a', 1), urdr:result-document('b', 2), 0, urdr:result-documents())")
            .unwrap(),
        "1 2 0 1 2"
    );
    // A loop finishes one on each turn.
    assert_eq!(
        run("((1 to 3) ! urdr:result-document('u' || ., . * 10), urdr:result-documents())")
            .unwrap(),
        "10 20 30 10 20 30"
    );
}

#[test]
fn a_uri_used_twice_fails_where_the_second_call_stands() {
    assert_eq!(
        run("(urdr:result-document('a', 1), urdr:result-document('a', 2))").unwrap_err(),
        "XTDE1490"
    );
    // A catch around the second call sees the error, and the first one
    // stays finished.
    assert_eq!(
        run("(urdr:result-document('a', 1), \
             try { urdr:result-document('a', 2) } catch * { local-name-from-QName($err:code) }, \
             urdr:result-documents())")
        .unwrap(),
        "1 \"XTDE1490\" 1"
    );
    // Inside a loop, as two `xsl:result-document` with the same `href`
    // in an `xsl:for-each`.
    assert_eq!(
        run("try { (1 to 2) ! urdr:result-document('same', .) } \
             catch * { local-name-from-QName($err:code) }")
        .unwrap(),
        "\"XTDE1490\""
    );
}

#[test]
fn a_caught_error_drops_the_value_but_not_what_was_finished() {
    // The body of the try finishes one result document and then fails:
    // its value is gone, the note is not.
    assert_eq!(
        run(
            "(try { (urdr:result-document('a', 1), error()) } catch * { 'caught' }, \
             urdr:result-documents())"
        )
        .unwrap(),
        "\"caught\" 1"
    );
    // The one that was being evaluated when the error came is not
    // finished: its second argument never had a value.
    assert_eq!(
        run(
            "(try { urdr:result-document('a', xs:integer('x')) } catch * { 'caught' }, \
             urdr:result-documents())"
        )
        .unwrap(),
        "\"caught\""
    );
}

#[test]
fn a_function_that_finishes_one_runs_on_every_call() {
    // A kept result would skip the note; the second call must fail.
    assert_eq!(
        run(
            "declare %Q{urn:urdr:internal}memo-unobserved function local:f($u) { \
               urdr:result-document($u, 1) }; \
             (local:f('a'), try { local:f('a') } catch * { 'again' })"
        )
        .unwrap(),
        "1 \"again\""
    );
}

#[test]
fn the_arguments_are_one_string_and_one_item() {
    assert_eq!(
        run("urdr:result-document('a', ())").unwrap_err(),
        "XPTY0004"
    );
    assert_eq!(
        run("urdr:result-document('a', (1, 2))").unwrap_err(),
        "XPTY0004"
    );
    assert_eq!(run("urdr:result-document((), 1)").unwrap_err(), "XPTY0004");
}

#[test]
fn a_bound_call_runs_once_however_often_its_variable_is_read() {
    // Stylesheets bind the call's value and read it more than once: a
    // second run of the call would be `XTDE1490`.
    assert_eq!(
        run("let $x := urdr:result-document('u', 1) return ($x, $x, count($x))").unwrap(),
        "1 1 1"
    );
    // In the content of an element, and with a `where` after the `let`.
    assert_eq!(
        run("string(<e>{ let $x := urdr:result-document('u', 1) return ($x, $x) }</e>)").unwrap(),
        "\"1 1\""
    );
    assert_eq!(
        run(
            "(let $x := urdr:result-document('u', 1) where $x eq 1 return ($x, $x), \
             count(urdr:result-documents()))"
        )
        .unwrap(),
        "1 1 1"
    );
}
