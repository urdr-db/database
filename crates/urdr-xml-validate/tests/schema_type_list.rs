//! Compiling schemas again and again must not grow the process-wide list
//! of schema-defined atomic types that values link to (security review
//! finding L7): a user who can make the server compile many schemas, by
//! validating or by importing schemas in queries, could otherwise grow
//! its memory without end. A type's place is freed when the type is
//! dropped, and a validated document keeps the types its values use.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::{AtomicType, NodeHandle, NodeKind, SchemaTypeId};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd;

const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="size">
    <xs:restriction base="xs:decimal"><xs:maxInclusive value="10"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="colour">
    <xs:restriction base="xs:string"><xs:enumeration value="red"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="sizes"><xs:list itemType="size"/></xs:simpleType>
  <xs:simpleType name="either"><xs:union memberTypes="size colour"/></xs:simpleType>
  <xs:element name="item">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="sizes" type="sizes"/>
        <xs:element name="pick" type="either"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

fn doc(text: &str) -> NodeHandle {
    parse_tree(text.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

fn child(parent: &NodeHandle, local: &str) -> NodeHandle {
    parent
        .children()
        .find(|c| c.kind() == NodeKind::Element && c.name().unwrap().local_name() == local)
        .unwrap()
}

#[test]
fn compiling_again_and_again_does_not_grow_the_list() {
    let validate = || {
        let schema = xsd::load(&[doc(SCHEMA)]).unwrap();
        xsd::validate(
            &schema,
            &doc("<item><sizes>1 2</sizes><pick>red</pick></item>"),
        )
        .unwrap()
    };
    let first = validate();
    let warm = SchemaTypeId::places();
    for _ in 0..2_000 {
        drop(validate());
    }
    assert!(
        SchemaTypeId::places() <= warm + 10,
        "{warm} places grew to {}",
        SchemaTypeId::places()
    );

    // The schema is gone, but the validated document keeps the types its
    // values link to, through a list's item type and a union's members.
    let item = child(&first, "item");
    let sizes = child(&item, "sizes").typed_value().unwrap();
    assert_eq!(sizes[0].type_annotation(), AtomicType::Decimal);
    assert_eq!(sizes[0].annotation().name().unwrap().local_name(), "size");
    let pick = child(&item, "pick").typed_value().unwrap();
    let colour = pick[0].schema_type().unwrap().get().unwrap();
    assert_eq!(colour.name().unwrap().local_name(), "colour");

    // A value that outlives its document and schema falls back to its
    // built-in type.
    let value = sizes[0].clone();
    drop((item, sizes, pick, colour, first));
    assert!(value.schema_type().unwrap().get().is_none());
    assert_eq!(value.annotation().name().unwrap().local_name(), "decimal");
}
