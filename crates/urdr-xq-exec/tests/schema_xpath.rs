//! The engine answers the validators' XPath trait (SA-09).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::{AtomicValue, Item, QName, Sequence};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xpath::{XPathCompiler, XPathLanguage, XPathStaticContext};
use urdr_xq_exec::SchemaXPath;

fn item(xml: &str) -> Item {
    let tree = parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap();
    Item::Node(tree.root_handle())
}

#[test]
fn an_assertion_runs_against_its_context_node() {
    let ctx = XPathStaticContext::default();
    let test = SchemaXPath
        .compile("count(*/b) eq 2 and */@n > 1", XPathLanguage::Xsd11, &ctx)
        .unwrap();
    assert!(
        test.evaluate_boolean(Some(&item("<a n='5'><b/><b/></a>")), &[])
            .unwrap()
    );
    assert!(
        !test
            .evaluate_boolean(Some(&item("<a n='0'><b/><b/></a>")), &[])
            .unwrap()
    );
}

#[test]
fn the_assertion_facet_binds_value_without_a_focus() {
    let value = QName::local("value");
    let ctx = XPathStaticContext {
        variables: vec![value.clone()],
        ..XPathStaticContext::default()
    };
    let test = SchemaXPath
        .compile("$value mod 2 eq 0", XPathLanguage::Xsd11, &ctx)
        .unwrap();
    let bind = |n: i64| {
        vec![(
            value.clone(),
            Sequence::from(Item::Atomic(AtomicValue::integer(n))),
        )]
    };
    assert!(test.evaluate_boolean(None, &bind(4)).unwrap());
    assert!(!test.evaluate_boolean(None, &bind(3)).unwrap());
    // With no focus, a path is a dynamic error.
    let path = SchemaXPath
        .compile("a", XPathLanguage::Xsd11, &ctx)
        .unwrap();
    assert_eq!(path.evaluate(None, &[]).unwrap_err().code, "XPDY0002");
}

#[test]
fn names_use_the_schema_namespaces() {
    let ctx = XPathStaticContext {
        namespaces: vec![("p".into(), "urn:p".into())],
        default_element_namespace: Some("urn:d".into()),
        ..XPathStaticContext::default()
    };
    let test = SchemaXPath
        .compile(
            "exists(x) and exists(p:y) and xs:QName('p:z') eq QName('urn:p', 'z')",
            XPathLanguage::XPath20,
            &ctx,
        )
        .unwrap();
    let doc = item("<r xmlns='urn:d' xmlns:q='urn:p'><x/><q:y/></r>");
    let Item::Node(n) = &doc else { unreachable!() };
    let root = Item::Node(n.children().next().unwrap());
    assert!(test.evaluate_boolean(Some(&root), &[]).unwrap());
}

#[test]
fn errors_carry_their_w3c_codes() {
    let ctx = XPathStaticContext::default();
    let err = SchemaXPath
        .compile("1 +", XPathLanguage::Xsd11, &ctx)
        .unwrap_err();
    assert_eq!(err.code, "XPST0003");
    let err = SchemaXPath
        .compile("$undeclared", XPathLanguage::Xsd11, &ctx)
        .unwrap_err();
    assert_eq!(err.code, "XPST0008");
    // XPath 2.0 has no `||` operator; 3.1 has.
    assert!(
        SchemaXPath
            .compile("'a' || 'b'", XPathLanguage::XPath20, &ctx)
            .is_err()
    );
    assert!(
        SchemaXPath
            .compile("'a' || 'b'", XPathLanguage::XPath31, &ctx)
            .is_ok()
    );
    let div = SchemaXPath
        .compile("1 idiv 0", XPathLanguage::Xsd11, &ctx)
        .unwrap();
    assert_eq!(div.evaluate(None, &[]).unwrap_err().code, "FOAR0001");
}

#[test]
fn schema_xpath_reads_no_documents() {
    let ctx = XPathStaticContext::default();
    let empty = SchemaXPath
        .compile("empty(collection())", XPathLanguage::Xsd11, &ctx)
        .unwrap();
    assert!(empty.evaluate_boolean(None, &[]).unwrap());
    let doc = SchemaXPath
        .compile("doc('a.xml')", XPathLanguage::Xsd11, &ctx)
        .unwrap();
    assert_eq!(doc.evaluate(None, &[]).unwrap_err().code, "FODC0002");
}
