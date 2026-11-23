//! SA-09: XSD assertions, run with the query engine's XPath.
#![allow(clippy::unwrap_used, clippy::panic)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xdm::NodeHandle;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd::{self, NoDocuments, Schema, SchemaErrorKind, ValidationErrorKind};
use urdr_xq_exec::SchemaXPath;

fn doc(text: &str) -> NodeHandle {
    parse_tree(text.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

fn schema(text: &str) -> Schema {
    xsd::load_with_xpath(&[doc(text)], &NoDocuments, Arc::new(SchemaXPath)).unwrap()
}

/// The constraints `text` breaks; empty when it is valid.
fn broken(schema: &Schema, text: &str) -> Vec<&'static str> {
    match xsd::validate(schema, &doc(text)) {
        Ok(_) => Vec::new(),
        Err(errors) => errors
            .iter()
            .map(|e| match e.kind {
                ValidationErrorKind::Invalid(c) => c,
                _ => panic!("{e:?}"),
            })
            .collect(),
    }
}

const SCHEMA: &str = r###"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:t" xmlns:t="urn:t" elementFormDefault="qualified">
  <xs:simpleType name="even">
    <xs:restriction base="xs:integer">
      <xs:assertion test="$value mod 2 eq 0"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="small-even">
    <xs:restriction base="t:even">
      <xs:maxInclusive value="10"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:complexType name="range">
    <xs:sequence>
      <xs:element name="min" type="xs:integer"/>
      <xs:element name="max" type="xs:integer"/>
    </xs:sequence>
    <xs:assert test="min le max" xpathDefaultNamespace="##targetNamespace"/>
  </xs:complexType>
  <xs:complexType name="named-range">
    <xs:complexContent>
      <xs:extension base="t:range">
        <xs:attribute name="name" type="xs:string"/>
        <xs:assert test="string-length(@name) gt 0"/>
      </xs:extension>
    </xs:complexContent>
  </xs:complexType>
  <xs:element name="root">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="n" type="t:small-even" minOccurs="0"/>
        <xs:element name="r" type="t:named-range" minOccurs="0"/>
        <xs:element name="price" minOccurs="0">
          <xs:complexType>
            <xs:simpleContent>
              <xs:extension base="xs:decimal">
                <xs:attribute name="currency" type="xs:string"/>
                <xs:assert test="$value gt 0 and not(.. or comment())"/>
              </xs:extension>
            </xs:simpleContent>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"###;

fn root(body: &str) -> String {
    format!(r#"<root xmlns="urn:t">{body}</root>"#)
}

#[test]
fn assertion_facets_check_every_value_and_are_inherited() {
    let s = schema(SCHEMA);
    assert!(broken(&s, &root("<n>4</n>")).is_empty());
    assert_eq!(broken(&s, &root("<n>3</n>")), ["cvc-assertions-valid"]);
    assert_eq!(broken(&s, &root("<n>12</n>")), ["cvc-maxInclusive-valid"]);
}

#[test]
fn assertions_see_the_typed_subtree_and_nothing_outside_it() {
    let s = schema(SCHEMA);
    // Typed comparison: as strings, "10" would sort before "9".
    assert!(broken(&s, &root(r#"<r name="a"><min>9</min><max>10</max></r>"#)).is_empty());
    assert_eq!(
        broken(&s, &root(r#"<r name="a"><min>10</min><max>9</max></r>"#)),
        ["cvc-assertion"]
    );
    // The extension's own assertion, besides its base's.
    assert_eq!(
        broken(&s, &root("<r><min>1</min><max>2</max></r>")),
        ["cvc-assertion"]
    );
    // $value is the typed value of simple content; the element has no
    // parent, and comments are left out.
    assert!(broken(&s, &root("<price>2.5<!-- c --></price>")).is_empty());
    assert_eq!(broken(&s, &root("<price>0</price>")), ["cvc-assertion"]);
}

#[test]
fn assertion_xpath_is_checked_when_the_schema_loads() {
    let bad = SCHEMA.replace("min le max", "min le");
    let e = xsd::load_with_xpath(&[doc(&bad)], &NoDocuments, Arc::new(SchemaXPath)).unwrap_err();
    assert_eq!(e.kind, SchemaErrorKind::Invalid("as-props-correct"));
    // Without an XPath implementation, assertions are not supported.
    let e = xsd::load(&[doc(SCHEMA)]).unwrap_err();
    assert_eq!(e.kind, SchemaErrorKind::Unsupported);
}
