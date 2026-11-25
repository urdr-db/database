//! The namespace axis of XPath: an element's namespace nodes, with their
//! identity, document order and the axes that start from them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Item;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

/// The document every test reads, bound to `$d`.
const DOC: &str = r#"let $d := parse-xml('<r xmlns="urn:d" xmlns:p="urn:p"><c xmlns:q="urn:q" a="1"><g/></c></r>') return "#;

/// Runs the XPath expression `q` on [`DOC`], giving its result as text
/// (nodes as their string values) or its error code.
fn xp(q: &str) -> String {
    let ctx = StaticContext::new(Language::XPath, Version::V3_1);
    let program = match analyze_program(&format!("{DOC}{q}"), &ctx, &NoModules) {
        Ok(p) => p,
        Err(e) => return e.code().to_owned(),
    };
    let options = LowerOptions {
        libraries: &program.libraries,
        places: &[],
        schemas: &program.schemas,
        ..LowerOptions::default()
    };
    let plan = lower_with(&program.main, &options).unwrap();
    match evaluate_to_sequence(&plan, &DynamicContext::default()) {
        Ok(seq) => seq
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                Item::Node(n) => n.string_value(),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => e.prefixed_code().trim_start_matches("err:").to_owned(),
    }
}

#[test]
fn an_element_has_a_namespace_node_for_each_binding() {
    // Sorted by prefix: the default namespace first, `xml` always there.
    assert_eq!(
        xp("$d/*/namespace::*"),
        "urn:d urn:p http://www.w3.org/XML/1998/namespace"
    );
    assert_eq!(xp("count($d//*:c/namespace::*)"), "4");
    assert_eq!(xp("$d/*/namespace::p"), "urn:p");
    assert_eq!(xp("$d/*/namespace::*[not(name())]"), "urn:d");
    assert_eq!(xp("$d/*/namespace::Q{}*/name()"), "p xml");
    assert_eq!(xp("$d/*/namespace::Q{  }p"), "urn:p");
    // A braced URI is whitespace-collapsed in wildcards too.
    assert_eq!(xp("$d/*/namespace::Q{ \n }*/name()"), "p xml");
    assert_eq!(xp("count($d/*/namespace::node())"), "3");
    assert_eq!(xp("count($d/namespace::*)"), "0");
}

#[test]
fn namespace_nodes_have_names_values_and_parents() {
    assert_eq!(
        xp("$d/*/namespace::p ! (name(), local-name(), string())"),
        "p p urn:p"
    );
    assert_eq!(xp("namespace-uri($d/*/namespace::p)"), "");
    assert_eq!(xp("empty(node-name($d/*/namespace::*[1]))"), "true");
    assert_eq!(xp("$d/*/namespace::p/.. is $d/*"), "true");
    assert_eq!(xp("count($d/*/namespace::p/ancestor::node())"), "2");
    assert_eq!(xp("$d/*/namespace::p/root() is $d"), "true");
    assert_eq!(xp("has-children($d/*/namespace::p)"), "false");
    assert_eq!(xp("path($d/*/namespace::p)"), "/Q{urn:d}r[1]/namespace::p");
}

#[test]
fn namespace_nodes_keep_their_identity() {
    assert_eq!(xp("$d/*/namespace::p is $d/*/namespace::p"), "true");
    assert_eq!(xp("$d/*/namespace::p is $d/*/namespace::xml"), "false");
    assert_eq!(xp("$d/*/namespace::p is $d//*:c/namespace::p"), "false");
    assert_eq!(
        xp("count(($d/*/namespace::*, $d/*/namespace::*) | ())"),
        "3"
    );
    assert_eq!(
        xp("generate-id($d/*/namespace::p) eq generate-id($d/*/namespace::p)"),
        "true"
    );
    assert_eq!(
        xp("generate-id($d/*/namespace::p) eq generate-id($d/*/namespace::xml)"),
        "false"
    );
}

#[test]
fn namespace_nodes_come_after_their_element_and_before_its_content() {
    let c = "$d//*:c";
    assert_eq!(xp(&format!("{c} << {c}/namespace::q")), "true");
    assert_eq!(xp(&format!("{c}/namespace::q << {c}/@a")), "true");
    assert_eq!(xp(&format!("{c}/namespace::q << {c}/*")), "true");
    assert_eq!(xp(&format!("$d/*/namespace::p << {c}")), "true");
    assert_eq!(
        xp(&format!("(({c}/@a, {c}/namespace::q, {c}) / .) ! name()")),
        "c q a"
    );
    assert_eq!(xp(&format!("count({c}/namespace::q/following::*)")), "1");
    assert_eq!(
        xp(&format!("count({c}/namespace::q/preceding::node())")),
        "0"
    );
    assert_eq!(
        xp(&format!(
            "count({c}/namespace::q/following-sibling::node())"
        )),
        "0"
    );
}

#[test]
fn xquery_has_no_namespace_axis() {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let e = analyze_program("<a/>/namespace-node()", &ctx, &NoModules).unwrap_err();
    assert_eq!(e.code(), "XQST0134");
    assert!(analyze_program("<a/>/namespace::*", &ctx, &NoModules).is_err());
}
