//! `urdr:unparsed-entity-uri` and `urdr:unparsed-entity-public-id`
//! (decision `unparsed-entity-functions`): the unparsed entities a document's DTD
//! declares.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const PROLOG: &str = r#"
declare base-uri "http://example.com/docs/a.xml";
declare variable $doc := parse-xml('<!DOCTYPE d [
  <!NOTATION gif SYSTEM "gif">
  <!ENTITY pic SYSTEM "../img/pic.gif" NDATA gif>
  <!ENTITY pic SYSTEM "other.gif" NDATA gif>
  <!ENTITY logo PUBLIC "-//Example//Logo//EN" "http://example.org/logo.gif" NDATA gif>
]><d><e/></d>');
"#;

fn value(q: &str) -> String {
    let q = format!("{PROLOG}{q}");
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(&q, &ctx, &NoModules).unwrap()).unwrap();
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())
        .unwrap_or_else(|e| panic!("{q}: {e}"));
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    serialize(&seq, &params).unwrap()
}

#[test]
fn gives_the_resolved_system_identifier_of_the_first_declaration() {
    assert_eq!(
        value("urdr:unparsed-entity-uri('pic', $doc//e)"),
        "http://example.com/img/pic.gif"
    );
    assert_eq!(
        value("urdr:unparsed-entity-uri('pic', $doc) instance of xs:anyURI"),
        "true"
    );
    assert_eq!(
        value("urdr:unparsed-entity-uri('logo', $doc)"),
        "http://example.org/logo.gif"
    );
}

#[test]
fn gives_the_public_identifier() {
    assert_eq!(
        value("urdr:unparsed-entity-public-id('logo', $doc)"),
        "-//Example//Logo//EN"
    );
    assert_eq!(value("urdr:unparsed-entity-public-id('pic', $doc)"), "");
}

#[test]
fn is_empty_for_unknown_entities_and_documents_without_them() {
    assert_eq!(value("string(urdr:unparsed-entity-uri('none', $doc))"), "");
    assert_eq!(
        value("string(urdr:unparsed-entity-uri('pic', parse-xml('<d/>')))"),
        ""
    );
    // A tree whose root is not a document node has none.
    assert_eq!(value("string(urdr:unparsed-entity-uri('pic', <d/>))"), "");
}
