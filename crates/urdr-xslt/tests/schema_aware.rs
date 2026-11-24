//! Schema-aware XSLT (work package X-04): `xsl:import-schema`, the
//! `validation` and `type` attributes, typed patterns and typed modes.
#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap.

use urdr_xdm::Item;
use urdr_xml_parse::ParseOptions;
use urdr_xslt::{
    CompileOptions, SpaceRules, TransformOptions, parse_source, read_stylesheet, transform,
};

/// A schema for `<list>` with `<n>` (an integer) children, each with an
/// optional `id` (an `xs:ID`), and a global attribute `code`.
const SCHEMA: &str = r#"<xsl:import-schema>
  <xs:schema>
    <xs:element name="list">
      <xs:complexType><xs:sequence>
        <xs:element ref="n" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence></xs:complexType>
    </xs:element>
    <xs:element name="n">
      <xs:complexType><xs:simpleContent><xs:extension base="xs:integer">
        <xs:attribute name="id" type="xs:ID"/>
      </xs:extension></xs:simpleContent></xs:complexType>
    </xs:element>
    <xs:attribute name="code" type="xs:integer"/>
  </xs:schema>
</xsl:import-schema>"#;

/// Runs `body` (the children of `xsl:stylesheet`, after [`SCHEMA`]) on
/// `<doc/>` and serializes the result, or returns the error code.
fn run(body: &str) -> Result<String, String> {
    let text = format!(
        r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
             xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="xs"
             version="3.0" expand-text="yes">
           {SCHEMA}{body}</xsl:stylesheet>"#
    );
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .map_err(|e| e.code().to_owned())?;
    let tree = parse_source(b"<doc/>", ParseOptions::default(), &SpaceRules::of(&s)).unwrap();
    let options = TransformOptions {
        context_item: Some(Item::Node(tree.root_handle())),
        ..TransformOptions::default()
    };
    let result = transform(&s, options)
        .map_err(|e| e.code().to_owned())?
        .principal;
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    Ok(urdr_xml_serialize::serialize(&result, &params).unwrap())
}

#[test]
fn validation_gives_types() {
    let body = r#"<xsl:template match="/">
        <xsl:variable name="n" as="element()"><n xsl:validation="strict">5</n></xsl:variable>
        <xsl:variable name="e" as="element()"><xsl:element name="e" type="xs:date">2024-01-31</xsl:element></xsl:variable>
        <xsl:variable name="a" as="attribute()"><xsl:attribute name="code" validation="strict">7</xsl:attribute></xsl:variable>
        <out>{data($n) instance of xs:integer} {data($e) instance of xs:date} {data($a) + 1}
          {system-property('xsl:is-schema-aware')}</out>
      </xsl:template>"#;
    assert_eq!(run(body).unwrap(), "<out>true true 8\n          yes</out>");
}

#[test]
fn invalid_nodes_are_type_errors() {
    let strict = r#"<xsl:template match="/"><n xsl:validation="strict">five</n></xsl:template>"#;
    assert_eq!(run(strict).unwrap_err(), "XTTE1510");
    let undeclared = r#"<xsl:template match="/"><m xsl:validation="strict"/></xsl:template>"#;
    assert_eq!(run(undeclared).unwrap_err(), "XTTE1512");
    let typed = r#"<xsl:template match="/"><xsl:element name="e" type="xs:date">soon</xsl:element></xsl:template>"#;
    assert_eq!(run(typed).unwrap_err(), "XTTE1540");
    let lax = r#"<xsl:template match="/"><out><xsl:attribute name="code" validation="lax">x</xsl:attribute></out></xsl:template>"#;
    assert_eq!(run(lax).unwrap_err(), "XTTE1515");
    // IDs are checked against each other only in a document.
    let ids = r#"<xsl:template match="/">
        <xsl:variable name="l" as="element()"><list xsl:validation="strict"><n id="a">1</n><n id="a">2</n></list></xsl:variable>
        <xsl:document validation="strict"><xsl:copy-of select="$l"/></xsl:document>
      </xsl:template>"#;
    assert_eq!(run(ids).unwrap_err(), "XTTE1555");
}

#[test]
fn temporary_trees_keep_types() {
    // `id()` finds an attribute typed xs:ID in a temporary tree.
    let body = r#"<xsl:template match="/">
        <xsl:variable name="t"><e xsl:validation="preserve"><xsl:attribute name="id" type="xs:ID">A1</xsl:attribute></e></xsl:variable>
        <out>{count($t/id('A1'))}</out>
      </xsl:template>"#;
    assert_eq!(run(body).unwrap(), "<out>1</out>");
}

#[test]
fn typed_patterns_and_modes() {
    // schema-element() has priority 0.25, above element(*).
    let patterns = r#"<xsl:template match="/">
        <xsl:variable name="t"><list xsl:validation="strict"><n>1</n></list></xsl:variable>
        <out><xsl:apply-templates select="$t/list/n"/></out>
      </xsl:template>
      <xsl:template match="schema-element(n)">typed</xsl:template>
      <xsl:template match="element(*)">any</xsl:template>"#;
    assert_eq!(run(patterns).unwrap(), "<out>typed</out>");
    let untyped_only = r#"<xsl:mode name="m" typed="no"/>
      <xsl:template match="/">
        <xsl:variable name="n" as="element()"><n xsl:validation="strict">1</n></xsl:variable>
        <xsl:apply-templates select="$n" mode="m"/>
      </xsl:template>"#;
    assert_eq!(run(untyped_only).unwrap_err(), "XTTE3110");
    let typed_only = r#"<xsl:mode name="m" typed="yes"/>
      <xsl:template match="/"><xsl:apply-templates select="doc" mode="m"/></xsl:template>"#;
    assert_eq!(run(typed_only).unwrap_err(), "XTTE3100");
}

#[test]
fn static_errors() {
    let both = r#"<xsl:template match="/"><xsl:element name="e" type="xs:date" validation="strict"/></xsl:template>"#;
    assert_eq!(run(both).unwrap_err(), "XTSE1505");
    let unknown =
        r#"<xsl:template match="/"><xsl:element name="e" type="xs:nothing"/></xsl:template>"#;
    assert_eq!(run(unknown).unwrap_err(), "XTSE1520");
    let text = r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="3.0"
        xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <xsl:import-schema namespace="urn:a"><xs:schema targetNamespace="urn:b"/></xsl:import-schema>
      </xsl:stylesheet>"#;
    let e = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap_err();
    assert_eq!(e.code(), "XTSE0215");
}
