//! `urdr:attributes-first`: XSLT's rules for the attributes in the
//! content of an element (XSLT 3.0, section 11.1.3).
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
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

#[test]
fn a_later_attribute_replaces_an_earlier_one_of_its_name() {
    assert_eq!(
        run("<e>{urdr:attributes-first((attribute a { 1 }, attribute b { 2 }, attribute a { 3 }, <c/>, 'x'))}</e>")
            .unwrap(),
        r#"<e b="2" a="3"><c/>x</e>"#
    );
    // Names are compared as QNames: the same local name in another
    // namespace is another attribute.
    assert_eq!(
        run("count(urdr:attributes-first((attribute a { 1 }, attribute Q{urn:n}a { 2 }, attribute a { 3 })))")
            .unwrap(),
        "2"
    );
}

#[test]
fn content_without_repeated_attributes_is_returned_as_it_is() {
    assert_eq!(run("count(urdr:attributes-first(()))").unwrap(), "0");
    assert_eq!(
        run("<e>{urdr:attributes-first((attribute a { 1 }, namespace p { 'urn:p' }, attribute b { 2 }, 1, 2, <c/>, 'x'))}</e>")
            .unwrap(),
        r#"<e xmlns:p="urn:p" a="1" b="2">1 2<c/>x</e>"#
    );
    // Other items keep their order, attributes of other elements too.
    assert_eq!(
        run("urdr:attributes-first((1, 'a', 2.5)) ! string(.)").unwrap(),
        "1 a 2.5"
    );
}

#[test]
fn an_attribute_after_other_content_is_an_error() {
    assert_eq!(
        run("urdr:attributes-first((<c/>, attribute a { 1 }))"),
        Err("XTDE0410".to_owned())
    );
    assert_eq!(
        run("urdr:attributes-first((attribute a { 1 }, 'x', attribute a { 2 }))"),
        Err("XTDE0410".to_owned())
    );
}
