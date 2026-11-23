//! Schema outlines (ST-11 part 2): what an editor may suggest, for XSD
//! and RELAX NG.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::NodeHandle;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::outline::{Outline, OutlineElement};
use urdr_xml_validate::{rng, xsd};

fn doc(xml: &str) -> NodeHandle {
    parse_tree(xml.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

fn element<'a>(o: &'a Outline, local: &str) -> &'a OutlineElement {
    o.elements
        .iter()
        .find(|e| e.name.1 == local)
        .unwrap_or_else(|| panic!("no {local} in {o:?}"))
}

fn locals(names: &[(String, String)]) -> Vec<&str> {
    names.iter().map(|n| n.1.as_str()).collect()
}

const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:letters" xmlns="urn:letters" elementFormDefault="qualified">
  <xs:element name="letters">
    <xs:complexType>
      <xs:sequence><xs:element ref="letter" maxOccurs="unbounded"/></xs:sequence>
    </xs:complexType>
  </xs:element>
  <xs:element name="letter">
    <xs:complexType mixed="true">
      <xs:choice minOccurs="0" maxOccurs="unbounded">
        <xs:element name="p" type="xs:string"/>
        <xs:element ref="name"/>
        <xs:element name="status">
          <xs:simpleType>
            <xs:restriction base="xs:token">
              <xs:enumeration value="draft"/>
              <xs:enumeration value="sent"/>
            </xs:restriction>
          </xs:simpleType>
        </xs:element>
      </xs:choice>
      <xs:attribute name="n" type="xs:integer" use="required"/>
      <xs:attribute name="type">
        <xs:simpleType>
          <xs:restriction base="xs:token">
            <xs:enumeration value="private"/>
            <xs:enumeration value="official"/>
          </xs:restriction>
        </xs:simpleType>
      </xs:attribute>
      <xs:attribute name="lang" type="xs:language" fixed="en"/>
    </xs:complexType>
  </xs:element>
  <xs:element name="name" abstract="true" type="xs:string"/>
  <xs:element name="persName" substitutionGroup="name" type="xs:string"/>
</xs:schema>"#;

#[test]
fn xsd_outline() {
    let schema = xsd::load(&[doc(XSD)]).unwrap();
    let o = schema.outline();
    let letters = element(&o, "letters");
    assert!(letters.top);
    assert_eq!(letters.name.0, "urn:letters");
    assert_eq!(locals(&letters.children), ["letter"]);
    assert!(!letters.text);

    let letter = element(&o, "letter");
    // A substitution group lists its members, not the abstract head.
    assert_eq!(locals(&letter.children), ["p", "persName", "status"]);
    assert!(letter.text, "mixed content holds text");
    let attrs: Vec<(&str, bool, Vec<&str>)> = letter
        .attributes
        .iter()
        .map(|a| {
            (
                a.name.1.as_str(),
                a.required,
                a.values.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        attrs,
        [
            ("lang", false, vec!["en"]),
            ("n", true, vec![]),
            ("type", false, vec!["official", "private"]),
        ]
    );
    assert_eq!(element(&o, "status").text_values, ["draft", "sent"]);
    assert!(
        !element(&o, "name").top,
        "abstract elements are not suggested as roots"
    );
    assert!(element(&o, "persName").top);
}

const RNG: &str = r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0"
    ns="http://www.tei-c.org/ns/1.0">
  <start><ref name="TEI"/></start>
  <define name="TEI">
    <element name="TEI">
      <optional><attribute name="version"><choice><value>4.0</value><value>4.1</value></choice></attribute></optional>
      <oneOrMore><ref name="div"/></oneOrMore>
    </element>
  </define>
  <define name="div">
    <element name="div">
      <attribute name="type"/>
      <zeroOrMore>
        <choice>
          <ref name="div"/>
          <element name="p"><text/></element>
          <element><anyName/><empty/></element>
        </choice>
      </zeroOrMore>
    </element>
  </define>
</grammar>"#;

#[test]
fn rng_outline() {
    let schema = rng::load(&doc(RNG)).unwrap();
    let o = schema.outline();
    let tei = element(&o, "TEI");
    assert!(tei.top);
    assert_eq!(tei.name.0, "http://www.tei-c.org/ns/1.0");
    assert_eq!(locals(&tei.children), ["div"]);
    assert_eq!(tei.attributes.len(), 1);
    assert!(!tei.attributes[0].required);
    assert_eq!(tei.attributes[0].values, ["4.0", "4.1"]);

    let div = element(&o, "div");
    assert!(!div.top);
    assert_eq!(locals(&div.children), ["div", "p"]);
    assert!(
        div.any_children,
        "anyName allows names the outline cannot list"
    );
    assert!(div.attributes[0].required);
    assert!(div.attributes[0].values.is_empty());
    assert!(element(&o, "p").text);
}
