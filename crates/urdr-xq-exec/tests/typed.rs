//! Queries over validated documents (SA-04): atomization gives typed
//! values, and the node properties validation sets reach the functions
//! that read them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Sequence;
use urdr_xdm::{AtomicType, Item, NodeHandle};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const SCHEMA: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="root">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="date" type="xs:date"/>
        <xs:element name="n" type="xs:integer"/>
        <xs:element name="nums" type="xs:NMTOKENS"/>
        <xs:element name="empty" nillable="true"/>
        <xs:element name="item" maxOccurs="unbounded">
          <xs:complexType>
            <xs:sequence>
              <xs:element name="key" type="xs:ID"/>
            </xs:sequence>
            <xs:attribute name="ref" type="xs:IDREFS"/>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
      <xs:attribute name="kind" type="xs:QName"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

const DOC: &str = r#"<root xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" kind="xsi:nil">
  <date>2026-11-21</date>
  <n>2</n>
  <nums>a b c</nums>
  <empty xsi:nil="true"/>
  <item ref="y"><key>x</key></item>
  <item><key>y</key></item>
</root>"#;

fn typed_doc() -> NodeHandle {
    let parse = |t: &str| {
        parse_tree(t.as_bytes(), ParseOptions::default())
            .unwrap()
            .root_handle()
    };
    let schema = xsd::load(&[parse(SCHEMA)]).unwrap();
    xsd::validate(&schema, &parse(DOC)).unwrap()
}

fn run(q: &str) -> Result<Sequence, DynamicError> {
    let sc = StaticContext::new(Language::XQuery, Version::V3_1);
    let op = lower(&analyze_query(q, &sc, &NoModules).unwrap()).unwrap();
    let dc = DynamicContext {
        context_item: Some(Item::Node(typed_doc())),
        ..DynamicContext::default()
    };
    evaluate_to_sequence(&op, &dc)
}

fn boolean(q: &str) -> bool {
    let r = run(q).unwrap();
    match r.as_singleton() {
        Some(Item::Atomic(a)) => *a == urdr_xdm::AtomicValue::boolean(true),
        other => panic!("{q}: {other:?}"),
    }
}

#[test]
fn atomization_gives_the_typed_value() {
    assert!(boolean("data(/root/date) instance of xs:date"));
    assert!(boolean(
        "/root/date + xs:dayTimeDuration('P1D') eq xs:date('2026-11-22')"
    ));
    // Integer arithmetic, not the double an untyped value would give.
    let r = run("/root/n + 1").unwrap();
    let Some(Item::Atomic(a)) = r.as_singleton() else {
        panic!("{r:?}")
    };
    assert_eq!(a.type_annotation(), AtomicType::Integer);
    // A list type atomizes to one value per item.
    assert!(boolean("count(data(/root/nums)) eq 3"));
    assert!(boolean("data(/root/nums)[1] instance of xs:NMTOKEN"));
}

#[test]
fn element_only_content_has_no_typed_value() {
    let e = run("data(/root)").unwrap_err();
    assert_eq!(e.code, "FOTY0012");
    // The string value is still there.
    assert!(boolean("string-length(string(/root)) gt 0"));
}

#[test]
fn string_functions_with_an_argument_atomize_it() {
    // With an argument, the argument is atomized, so element-only content
    // is an error; without one, they take `fn:string(.)`.
    for f in ["string-length", "normalize-space"] {
        let e = run(&format!("{f}(/root)")).unwrap_err();
        assert_eq!(e.code, "FOTY0012", "{f}");
        assert!(boolean(&format!("exists(/root/{f}())")), "{f}");
        assert!(boolean(&format!("exists(/root/{f}#0())")), "{f}#0");
    }
    assert!(boolean("string-length(/root/n) eq 1"));
}

#[test]
fn whitespace_in_element_only_content_is_not_in_the_tree() {
    // Construction from a PSVI leaves out the whitespace between the
    // children of element-only content (XDM 3.1, section 6.2.4).
    assert!(boolean("empty(/root/text())"));
    assert!(boolean("/root/node()[1] is /root/date"));
    assert!(boolean("string(/root/item[1]) eq 'x'"));
    assert!(boolean("starts-with(string(/root), '2026-11-212a b c')"));
}

#[test]
fn nilled_and_ids_come_from_validation() {
    assert!(boolean("nilled(/root/empty)"));
    assert!(boolean("not(nilled(/root/date))"));
    assert!(boolean("empty(data(/root/empty))"));
    // An element of type xs:ID identifies itself for fn:id and its parent
    // for fn:element-with-id.
    assert!(boolean("id('x') is /root/item[1]/key"));
    assert!(boolean("element-with-id('x') is /root/item[1]"));
    assert!(boolean("idref('y') is /root/item[1]/@ref"));
}

#[test]
fn ids_of_a_preserved_copy_are_looked_up_in_the_copy() {
    // A copy keeps the `is-id` property of its typed nodes, so fn:id finds
    // them in the new tree, and repeated calls give the same answer.
    assert!(boolean(
        "let $d := document { /root/item } return \
         id('x', $d) is $d/item[1]/key and element-with-id('y', $d) is $d/item[2] \
         and id('x', $d) is id('x', $d) and empty(id('z', $d))"
    ));
    // The first element in document order wins when an ID repeats, and
    // xml:id identifies a constructed element.
    assert!(boolean(
        "let $d := document { /root/item, /root/item[1], <c xml:id='w'/> } return \
         id('x', $d) is $d/item[1]/key and id('w', $d) is $d/c"
    ));
}

#[test]
fn construction_preserve_keeps_the_types_of_copies() {
    // The default construction mode is preserve (XQuery 3.1, section C.1).
    assert!(boolean(
        "<e>{/root/n}</e>/n instance of element(*, xs:integer)"
    ));
    assert!(boolean("<e>{/root/n}</e>/n + 1 eq 3"));
    assert!(boolean(
        "<e>{/root/item[1]/@ref}</e>/@ref instance of attribute(*, xs:IDREFS)"
    ));
    assert!(boolean("nilled(<e>{/root/empty}</e>/empty)"));
    assert!(boolean("document { /root/item } ! exists(id('y'))"));
    // A constructed element is xs:anyType, not xs:untyped.
    assert!(boolean("<e/> instance of element(*, xs:anyType)"));
    assert!(boolean("not(<e/> instance of element(*, xs:untyped))"));
    assert!(boolean(
        "data(<e>{/root/n}</e>) instance of xs:untypedAtomic"
    ));
}

#[test]
fn construction_strip_makes_untyped_copies() {
    let strip = "declare construction strip; ";
    for q in [
        "<e/> instance of element(*, xs:untyped)",
        "<e>{/root/n}</e>/n instance of element(*, xs:untyped)",
        "<e>{/root/item[1]/@ref}</e>/@ref instance of attribute(*, xs:untypedAtomic)",
        "not(nilled(<e>{/root/empty}</e>/empty))",
        "document { /root/item } ! empty(id('y'))",
        "exists(<e>{/root/@kind}</e>)",
    ] {
        assert!(boolean(&format!("{strip}{q}")), "{q}");
    }
}

#[test]
fn copies_that_would_lose_the_namespaces_of_a_qname_are_errors() {
    // XQTY0086: under construction preserve, a copied attribute on its
    // own, or any copy under copy-namespaces no-preserve, whose typed
    // value holds a QName.
    let e = run("<e>{/root/@kind}</e>").unwrap_err();
    assert_eq!(e.code, "XQTY0086");
    let e = run("declare copy-namespaces no-preserve, inherit; <e>{/root}</e>").unwrap_err();
    assert_eq!(e.code, "XQTY0086");
    // Copied with its element, under copy-namespaces preserve, the QName
    // keeps its namespaces.
    assert!(boolean(
        "<e>{/root}</e>/root/@kind instance of attribute(*, xs:QName)"
    ));
    assert!(boolean(
        "declare copy-namespaces no-preserve, inherit; exists(<e>{/root/n}</e>)"
    ));
}

#[test]
fn deep_equal_compares_typed_values_and_content_varieties() {
    // Simple content: the typed values (F&O 3.1, section 14.2.1).
    assert!(!boolean(
        "deep-equal(validate type xs:integer {<e>2012</e>}, validate type xs:gYear {<e>2012</e>})"
    ));
    assert!(boolean(
        "deep-equal(validate type xs:integer {<e>1</e>}, validate type xs:decimal {<e> 1.0</e>})"
    ));
    assert!(boolean("deep-equal(/root/n, /root/n)"));
    // An untyped element has mixed content, unlike either of these.
    assert!(!boolean(
        "deep-equal(validate type xs:integer {<e>1</e>}, parse-xml('<e>1</e>')/e)"
    ));
    assert!(!boolean(
        "deep-equal(/root/item[2], parse-xml('<item><key>y</key></item>')/item)"
    ));
    assert!(boolean("deep-equal(/root/item[2], /root/item[2])"));
    // Attributes compare typed values too: an xs:IDREF value and an
    // untyped one compare as strings.
    assert!(boolean(
        "deep-equal(/root/item[1]/@ref, parse-xml('<i ref=\"y\"/>')/i/@ref)"
    ));
}

#[test]
fn every_type_derives_from_any_type_in_function_types() {
    // element(e) is element(e, xs:anyType?): it allows nilled elements.
    let f = "declare function local:f() as element(e)? { <e/> }; \
             declare function local:g() as element(e, xs:anyAtomicType) { error() }; ";
    for (t, expected) in [
        (
            "local:f#0 instance of function() as element(e, xs:anyType?)?",
            true,
        ),
        (
            "local:f#0 instance of function() as element(*, xs:anyType?)*",
            true,
        ),
        (
            "local:f#0 instance of function() as element(*, xs:anyType)?",
            false,
        ),
        (
            "local:f#0 instance of function() as element(*, xs:untyped)?",
            false,
        ),
        (
            "local:g#0 instance of function() as element(*, xs:anyType)",
            true,
        ),
        (
            "local:g#0 instance of function() as element(e, xs:anyType)+",
            true,
        ),
    ] {
        assert_eq!(boolean(&format!("{f}{t}")), expected, "{t}");
    }
}
