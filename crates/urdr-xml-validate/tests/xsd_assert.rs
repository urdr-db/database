//! SA-09: XSD assertions and type alternatives, run with the query engine's XPath.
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

const ALTERNATIVES: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="doc">
    <xs:complexType>
      <xs:sequence>
        <xs:element ref="value" minOccurs="0" maxOccurs="unbounded"/>
        <xs:element name="group" minOccurs="0" maxOccurs="unbounded">
          <xs:complexType>
            <xs:sequence><xs:element ref="value" maxOccurs="unbounded"/></xs:sequence>
            <xs:attribute name="kind" type="xs:string" inheritable="true"/>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
  <xs:complexType name="tagged">
    <xs:simpleContent>
      <xs:extension base="xs:string">
        <xs:attribute name="kind" type="xs:string"/>
      </xs:extension>
    </xs:simpleContent>
  </xs:complexType>
  <xs:element name="value" type="xs:anyType">
    <xs:alternative test="@kind = 'int'" type="xs:integer"/>
    <xs:alternative test="@kind = 'date'" type="xs:date"/>
    <xs:alternative test="@kind = 'never' or exists(node())" type="xs:error"/>
    <xs:alternative type="tagged"/>
  </xs:element>
</xs:schema>"#;

#[test]
fn type_alternatives_pick_the_type_from_attributes() {
    let s = schema(ALTERNATIVES);
    let doc = |body: &str| format!("<doc>{body}</doc>");
    let group = |kind: &str, body: &str| doc(&format!(r#"<group kind="{kind}">{body}</group>"#));
    // The default alternative; the test sees no children, so
    // `exists(node())` is false.
    assert!(broken(&s, &doc(r#"<value kind="x">text</value>"#)).is_empty());
    // An inheritable attribute of an ancestor selects the type.
    assert!(broken(&s, &group("int", "<value>42</value>")).is_empty());
    assert!(broken(&s, &group("date", "<value>2026-11-23</value>")).is_empty());
    assert_eq!(
        broken(&s, &group("int", "<value>x</value>")),
        ["cvc-datatype-valid.1"]
    );
    // Unless the element has the attribute itself.
    assert!(broken(&s, &group("int", r#"<value kind="x">x</value>"#)).is_empty());
    // xs:error makes the element invalid.
    assert_eq!(
        broken(&s, &group("never", "<value>1</value>")),
        ["cvc-type.1"]
    );
    // The selected type gives the typed value.
    let v = xsd::validate(&s, &self::doc(&group("int", "<value>7</value>"))).unwrap();
    // document / doc / group / value
    let value = (0..3).fold(v, |n, _| n.children().next().unwrap());
    assert_eq!(
        value.typed_value(),
        Some(vec![urdr_xdm::AtomicValue::integer(7)])
    );
}

#[test]
fn type_alternatives_are_checked_when_the_schema_loads() {
    let load = |text: &str| xsd::load_with_xpath(&[doc(text)], &NoDocuments, Arc::new(SchemaXPath));
    // Each alternative's type must derive from the declared type.
    let e = load(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="e" type="xs:integer">
               <xs:alternative test="@a" type="xs:date"/>
             </xs:element>
           </xs:schema>"#,
    )
    .unwrap_err();
    assert_eq!(e.kind, SchemaErrorKind::Invalid("e-props-correct.7"));
    // Like-named element particles must have equivalent type tables.
    let e = load(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="r">
               <xs:complexType>
                 <xs:choice>
                   <xs:element name="e"><xs:alternative test="@a" type="xs:string"/></xs:element>
                   <xs:element name="e"><xs:alternative test="@b" type="xs:string"/></xs:element>
                 </xs:choice>
               </xs:complexType>
             </xs:element>
           </xs:schema>"#,
    )
    .unwrap_err();
    assert_eq!(e.kind, SchemaErrorKind::Invalid("cos-element-consistent"));
}
