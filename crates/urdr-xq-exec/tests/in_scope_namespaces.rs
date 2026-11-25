//! `urdr:in-scope-namespaces`: the namespace nodes `xsl:copy` gives the
//! copy of an element, in the order the element declares them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const DOC: &str = r#"<r xmlns:z="urn:z" xmlns="urn:d" xmlns:b="urn:b" xml:lang="en"><x xmlns:a="urn:a" xmlns:b="urn:b2"><y xmlns=""/></x></r>"#;

fn run(q: &str) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let doc = parse_tree(DOC.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    let dc = DynamicContext {
        context_item: Some(doc.into()),
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).map_err(|e| e.code.to_string())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

#[test]
fn namespaces_come_in_the_order_they_are_declared() {
    // The element's own declarations as written; `xml` is left out.
    assert_eq!(
        run("urdr:in-scope-namespaces(/*) ! (name() || '=' || string())").unwrap(),
        "z=urn:z =urn:d b=urn:b"
    );
    // Nearer declarations first, then the ancestors' that still hold.
    assert_eq!(
        run("urdr:in-scope-namespaces(/*/*) ! (name() || '=' || string())").unwrap(),
        "a=urn:a b=urn:b2 z=urn:z =urn:d"
    );
    // An undeclared default namespace is not in scope.
    assert_eq!(
        run("urdr:in-scope-namespaces(//*:y) ! name()").unwrap(),
        "a b z"
    );
    assert_eq!(run("count(urdr:in-scope-namespaces(<e/>))").unwrap(), "0");
}

#[test]
fn a_copy_declares_what_the_original_does() {
    // The constructor binds the namespace of the element's name first.
    assert_eq!(
        run("element { node-name(/*) } { urdr:in-scope-namespaces(/*), /*/@* }").unwrap(),
        r#"<r xmlns="urn:d" xmlns:z="urn:z" xmlns:b="urn:b" xml:lang="en"/>"#
    );
    // They are namespace nodes of the element, as on the namespace axis.
    assert_eq!(
        run("urdr:in-scope-namespaces(/*) ! (. instance of namespace-node() and .. is /*)")
            .unwrap(),
        "true true true"
    );
}

#[test]
fn the_argument_is_one_element() {
    assert!(run("urdr:in-scope-namespaces(/)").is_err());
    assert!(run("urdr:in-scope-namespaces(())").is_err());
    assert!(run("urdr:in-scope-namespaces((/*, /*/*))").is_err());
}
