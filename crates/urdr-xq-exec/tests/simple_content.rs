//! `urdr:simple-content`: the string XSLT makes of the content of an
//! attribute, text node, comment or processing instruction (XSLT 3.0,
//! section 5.7.2).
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
    let mut params = Params::for_method(Method::Text);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

#[test]
fn values_are_joined_with_the_separator() {
    assert_eq!(run("urdr:simple-content((), '-')").unwrap(), "");
    assert_eq!(
        run("urdr:simple-content((1, 2.5, 'a', true()), ' ')").unwrap(),
        "1 2.5 a true"
    );
    assert_eq!(
        run("urdr:simple-content(('a', '', 'b'), '|')").unwrap(),
        "a||b"
    );
    assert_eq!(run("urdr:simple-content(('a', 'b'), '')").unwrap(), "ab");
    // The result is one string, also for no items.
    assert_eq!(
        run("urdr:simple-content((), '-') instance of xs:string").unwrap(),
        "true"
    );
}

#[test]
fn adjacent_text_nodes_count_as_one_value() {
    assert_eq!(
        run(
            "urdr:simple-content((text { 'a' }, text { 'b' }, 1, text { 'c' }, text { 'd' }), '-')"
        )
        .unwrap(),
        "ab-1-cd"
    );
    // What counts is that the nodes follow one another as items, not
    // where they are in their tree.
    assert_eq!(
        run("let $t := <e>a<x/>b<x/></e> return urdr:simple-content(($t/text(), 2), '-')").unwrap(),
        "ab-2"
    );
    // An item that gives no value still parts the text nodes around it.
    assert_eq!(
        run("urdr:simple-content((text { 'a' }, [], text { 'b' }), '-')").unwrap(),
        "a-b"
    );
}

#[test]
fn other_nodes_and_arrays_are_atomized() {
    assert_eq!(
        run("urdr:simple-content((<a>x<b>y</b></a>, attribute c { 'z' }, comment { 'w' }), ' ')")
            .unwrap(),
        "xy z w"
    );
    assert_eq!(
        run("urdr:simple-content(([1, [2, 3]], 4), ',')").unwrap(),
        "1,2,3,4"
    );
}

#[test]
fn a_function_item_or_map_cannot_be_content() {
    assert_eq!(
        run("urdr:simple-content((1, map { 1: 2 }), ' ')"),
        Err("FOTY0013".to_owned())
    );
    assert_eq!(
        run("urdr:simple-content(true#0, ' ')"),
        Err("FOTY0013".to_owned())
    );
}
