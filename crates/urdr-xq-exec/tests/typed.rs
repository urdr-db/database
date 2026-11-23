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
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

const DOC: &str = r#"<root xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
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
