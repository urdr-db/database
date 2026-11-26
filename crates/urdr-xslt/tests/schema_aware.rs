//! Schema-aware XSLT (work package X-04): `xsl:import-schema`, the
//! `validation` and `type` attributes, typed patterns and typed modes.
#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap.

use urdr_xdm::Item;
use urdr_xml_parse::ParseOptions;
use urdr_xslt::{
    CompileOptions, SimpleContent, SpaceRules, TransformOptions, parse_source,
    parse_validated_source, read_stylesheet, transform,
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
    run_on(body, "", "<doc/>")
}

/// Runs `body` with the `xsl:stylesheet` attributes `attrs` on the source
/// `source`, validated against the imported schema unless it is `<doc/>`.
fn run_on(body: &str, attrs: &str, source: &str) -> Result<String, String> {
    let text = format!(
        r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
             xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="xs"
             version="3.0" expand-text="yes" {attrs}>
           {SCHEMA}{body}</xsl:stylesheet>"#
    );
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .map_err(|e| e.code().to_owned())?;
    let tree = parse_source(
        source.as_bytes(),
        ParseOptions::default(),
        &SpaceRules::of(&s),
    )
    .unwrap();
    let mut root = tree.root_handle();
    if source != "<doc/>" {
        root = urdr_xml_validate::xsd::validate(s.schema.as_ref().unwrap(), &root).unwrap();
    }
    let options = TransformOptions {
        context_item: Some(Item::Node(root)),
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

#[test]
fn constructed_attributes_and_types() {
    // A parentless attribute cannot hold a QName: XTTE1545.
    let qname = r#"<xsl:template match="/"><out><xsl:attribute name="q" type="xs:QName">xs:date</xsl:attribute></out></xsl:template>"#;
    assert_eq!(run(qname).unwrap_err(), "XTTE1545");
    // xsl:attribute with a complex type: XTSE1530.
    let complex = r#"<xsl:template match="/"><out><xsl:attribute name="q" type="xs:anyType">1</xsl:attribute></out></xsl:template>"#;
    assert_eq!(run(complex).unwrap_err(), "XTSE1530");
    // type="xs:untyped" makes an untyped element; xs:untypedAtomic one
    // without element children.
    let untyped = r#"<xsl:template match="/">
        <xsl:variable name="e" as="element()"><e xsl:type="xs:untyped" a="1"/></xsl:variable>
        <out>{$e instance of element(*, xs:untyped)} {$e/@a instance of attribute(*, xs:untypedAtomic)}</out>
      </xsl:template>"#;
    assert_eq!(run(untyped).unwrap(), "<out>true true</out>");
    let atomic =
        r#"<xsl:template match="/"><e xsl:type="xs:untypedAtomic"><f/></e></xsl:template>"#;
    assert_eq!(run(atomic).unwrap_err(), "XTTE1540");
    // An element validated as xs:untypedAtomic is annotated with it, and
    // its typed value is untyped atomic.
    let annotated = r#"<xsl:template match="/">
        <xsl:variable name="e" as="element()"><e xsl:type="xs:untypedAtomic">abcd</e></xsl:variable>
        <out>{$e instance of element(*, xs:untypedAtomic)} {$e instance of element(*, xs:untyped)} {data($e) instance of xs:untypedAtomic}</out>
      </xsl:template>"#;
    assert_eq!(run(annotated).unwrap(), "<out>true false true</out>");
    // It is validated as an xs:string, which has no attributes.
    let attribute =
        r#"<xsl:template match="/"><e xsl:type="xs:untypedAtomic" a="1">abcd</e></xsl:template>"#;
    assert_eq!(run(attribute).unwrap_err(), "XTTE1540");
}

#[test]
fn input_type_annotations_strip() {
    let body = r#"<xsl:template match="/"><out>{list/n[1] instance of element(*, xs:untyped)}</out></xsl:template>"#;
    let source = "<list><n>1</n></list>";
    assert_eq!(run_on(body, "", source).unwrap(), "<out>false</out>");
    assert_eq!(
        run_on(body, r#"input-type-annotations="strip""#, source).unwrap(),
        "<out>true</out>"
    );
}

#[test]
fn typed_modes_and_attribute_patterns() {
    let source = r#"<list><n id="a">1</n><n>2</n></list>"#;
    // typed="strict": an element name begins a pattern as
    // schema-element(name); an undeclared one is XTSE3105.
    let strict = r#"<xsl:mode typed="strict"/>
      <xsl:template match="list"><out><xsl:apply-templates select="n"/></out></xsl:template>
      <xsl:template match="n">{. + 1}</xsl:template>"#;
    assert_eq!(run_on(strict, "", source).unwrap(), "<out>23</out>");
    let undeclared = r#"<xsl:mode typed="strict"/><xsl:template match="m"/>"#;
    assert_eq!(run(undeclared).unwrap_err(), "XTSE3105");
    // schema-attribute() matches a validated attribute.
    let attribute = r#"<xsl:template match="/">
        <xsl:variable name="a" as="attribute()"><xsl:attribute name="code" validation="strict">7</xsl:attribute></xsl:variable>
        <out><xsl:apply-templates select="$a, //@*"/></out>
      </xsl:template>
      <xsl:template match="schema-attribute(code)">code </xsl:template>
      <xsl:template match="@*">other</xsl:template>"#;
    assert_eq!(
        run_on(attribute, "", r#"<list><n id="a">1</n></list>"#).unwrap(),
        "<out>code other</out>"
    );
}

#[test]
fn result_documents_are_validated() {
    let doc = |content: &str, attrs: &str| {
        format!(
            r#"<xsl:template match="/"><xsl:result-document {attrs}>{content}</xsl:result-document></xsl:template>"#
        )
    };
    let strict = r#"validation="strict""#;
    assert_eq!(
        run(&doc("<list><n>5</n></list>", strict)).unwrap(),
        "<list><n>5</n></list>"
    );
    // Not an integer; no declaration; IDs that clash; not one element.
    assert_eq!(
        run(&doc("<list><n>x</n></list>", strict)).unwrap_err(),
        "XTTE1510"
    );
    assert_eq!(run(&doc("<other/>", strict)).unwrap_err(), "XTTE1512");
    assert_eq!(
        run(&doc(
            r#"<list><n id="a">1</n><n id="a">2</n></list>"#,
            strict
        ))
        .unwrap_err(),
        "XTTE1555"
    );
    assert_eq!(run(&doc("<list/><list/>", strict)).unwrap_err(), "XTTE1550");
    assert_eq!(
        run(&doc("<list><n>x</n></list>", r#"validation="lax""#)).unwrap_err(),
        "XTTE1515"
    );
}

#[test]
fn an_invalid_result_document_is_caught_where_it_is_made() {
    let body = |content: &str| {
        format!(
            r#"<xsl:template match="/"><out><xsl:try>
                 <xsl:result-document href="two.xml" validation="strict">{content}</xsl:result-document>
                 <xsl:catch errors="*" xmlns:err="http://www.w3.org/2005/xqt-errors"><xsl:value-of select="local-name-from-QName($err:code)"/></xsl:catch>
               </xsl:try></out></xsl:template>"#
        )
    };
    assert_eq!(run(&body("<other/>")).unwrap(), "<out>XTTE1512</out>");
    assert_eq!(
        run(&body("<list><n>x</n></list>")).unwrap(),
        "<out>XTTE1510</out>"
    );
    assert_eq!(run(&body("<list><n>5</n></list>")).unwrap(), "<out/>");
}

#[test]
fn copies_and_their_types() {
    let source = r#"<list><n id="a">1</n></list>"#;
    // Under validation="strip" a copy is untyped but keeps its IDs;
    // fn:copy-of keeps the types.
    let body = r#"<xsl:template match="/">
        <xsl:variable name="v"><z><xsl:copy-of select="list" validation="strip"/></z></xsl:variable>
        <xsl:variable name="t"><xsl:copy-of select="list" validation="strip"/></xsl:variable>
        <out>{count(id('a', $v))} {data($v//n) instance of xs:integer} {data($t//n) instance of xs:integer} {data(copy-of(list/n)) instance of xs:integer}</out>
      </xsl:template>"#;
    assert_eq!(
        run_on(body, "", source).unwrap(),
        "<out>1 false false true</out>"
    );
    // xsl:copy validates its copy.
    let copy = |content: &str| {
        format!(
            r#"<xsl:template match="/">
              <xsl:variable name="u" as="element()"><n/></xsl:variable>
              <xsl:variable name="c" as="element()"><xsl:for-each select="$u"><xsl:copy validation="strict">{content}</xsl:copy></xsl:for-each></xsl:variable>
              <out>{{data($c) + 1}}</out>
            </xsl:template>"#
        )
    };
    assert_eq!(run(&copy("7")).unwrap(), "<out>8</out>");
    assert_eq!(run(&copy("x")).unwrap_err(), "XTTE1510");
}

#[test]
fn type_available_knows_schema_types() {
    let body = r#"<xsl:template match="/">
        <out>{type-available('xs:anyType')} {type-available('xs:IDREFS')} {type-available('xs:untyped')} {type-available('xs:nope')}</out>
      </xsl:template>"#;
    assert_eq!(run(body).unwrap(), "<out>true true true false</out>");
}

#[test]
fn snapshots_keep_types() {
    // As a copy made by fn:copy-of, the node of a snapshot keeps its
    // type; so do the items of a streamable merge source, which are
    // snapshots.
    let source = r#"<list><n id="a">1</n></list>"#;
    let body = r#"<xsl:template match="/">
        <out>{snapshot(list/n) instance of schema-element(n)} {data(snapshot(list/n)) instance of xs:integer} {name(snapshot(list/n)/..)}</out>
      </xsl:template>"#;
    assert_eq!(
        run_on(body, "", source).unwrap(),
        "<out>true true list</out>"
    );
}

/// Modules and schema documents in memory, and the schema documents the
/// host knows by target namespace.
struct Files {
    files: Vec<(&'static str, String)>,
    known: Vec<(&'static str, String)>,
}

impl urdr_xslt::ModuleLoader for Files {
    fn load(&self, uri: &str) -> Result<Vec<u8>, String> {
        self.files
            .iter()
            .find(|(u, _)| *u == uri)
            .map(|(_, text)| text.as_bytes().to_vec())
            .ok_or_else(|| format!("there is no {uri}"))
    }

    fn schema_documents(&self, namespace: &str) -> Vec<(String, Vec<u8>)> {
        self.known
            .iter()
            .filter(|(ns, _)| *ns == namespace)
            .map(|(ns, text)| (format!("urn:known:{ns}"), text.as_bytes().to_vec()))
            .collect()
    }
}

/// A schema document for `namespace` that declares the element `e` with
/// the type `ty`.
fn schema_of(namespace: &str, ty: &str) -> String {
    format!(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="{namespace}">
             <xs:element name="e" type="xs:{ty}"/>
           </xs:schema>"#
    )
}

/// Runs the initial template of the stylesheet with the top-level
/// declarations `body`, read with `files`, or returns the error code.
fn run_with(files: &Files, body: &str) -> Result<String, String> {
    let text = format!(
        r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
             xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:a="urn:a"
             exclude-result-prefixes="xs a" version="3.0" expand-text="yes">
           {body}
           <xsl:template name="xsl:initial-template">
             <xsl:variable name="e" as="element()"><a:e xsl:validation="strict">5</a:e></xsl:variable>
             <out>{{data($e) instance of xs:integer}}</out>
           </xsl:template>
         </xsl:stylesheet>"#
    );
    let options = CompileOptions {
        loader: Some(files),
        ..CompileOptions::default()
    };
    let s = read_stylesheet(text.as_bytes(), "file:///s/main.xsl", &options)
        .map_err(|e| e.code().to_owned())?;
    let result = transform(&s, TransformOptions::default())
        .map_err(|e| e.code().to_owned())?
        .principal;
    let params = urdr_xml_serialize::Params {
        omit_xml_declaration: true,
        ..urdr_xml_serialize::Params::default()
    };
    Ok(urdr_xml_serialize::serialize(&result, &params).unwrap())
}

#[test]
fn schema_imports_by_precedence_namespace_and_location() {
    let import = |location: &str| {
        format!(r#"<xsl:import-schema namespace="urn:a" schema-location="{location}"/>"#)
    };
    let files = Files {
        files: vec![
            ("file:///s/a.xsd", schema_of("urn:a", "integer")),
            ("file:///s/date.xsd", schema_of("urn:a", "date")),
            (
                "file:///s/low.xsl",
                format!(
                    r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
                         version="3.0">{}</xsl:stylesheet>"#,
                    import("date.xsd")
                ),
            ),
        ],
        known: Vec::new(),
    };
    // The same document imported twice is one document.
    let twice = format!("{}{}", import("a.xsd"), import("a.xsd"));
    assert_eq!(run_with(&files, &twice).unwrap(), "<out>true</out>");
    // Two documents that declare the same element are a conflict.
    let both = format!("{}{}", import("a.xsd"), import("date.xsd"));
    assert_eq!(run_with(&files, &both).unwrap_err(), "XTSE0220");
    // Unless the other one has lower import precedence: it is not used.
    let over = format!(r#"<xsl:import href="low.xsl"/>{}"#, import("a.xsd"));
    assert_eq!(run_with(&files, &over).unwrap(), "<out>true</out>");
    // The document at the location must have the namespace asked for.
    for wrong in [
        r#"<xsl:import-schema namespace="urn:other" schema-location="a.xsd"/>"#,
        r#"<xsl:import-schema schema-location="a.xsd"/>"#,
    ] {
        assert_eq!(run_with(&files, wrong).unwrap_err(), "XTSE0220");
    }
    assert_eq!(
        run_with(&files, &import("missing.xsd")).unwrap_err(),
        "XTSE0220"
    );
}

#[test]
fn a_schema_the_host_knows_is_used_whatever_the_location_says() {
    let files = Files {
        files: vec![("file:///s/date.xsd", schema_of("urn:a", "date"))],
        known: vec![("urn:a", schema_of("urn:a", "integer"))],
    };
    for location in ["missing.xsd", "date.xsd"] {
        let import =
            format!(r#"<xsl:import-schema namespace="urn:a" schema-location="{location}"/>"#);
        assert_eq!(run_with(&files, &import).unwrap(), "<out>true</out>");
    }
    assert_eq!(
        run_with(&files, r#"<xsl:import-schema namespace="urn:a"/>"#).unwrap(),
        "<out>true</out>"
    );
}

#[test]
fn whitespace_stays_in_validated_simple_content() {
    // `s` has a simple type, `c` a complex type with simple content, `e`
    // element-only content and `m` is mixed.
    let text = r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
             xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="xs" version="3.0">
           <xsl:import-schema><xs:schema>
             <xs:element name="doc"><xs:complexType><xs:sequence>
               <xs:element name="s" type="xs:string" maxOccurs="2"/>
               <xs:element name="c"><xs:complexType><xs:simpleContent>
                 <xs:extension base="xs:string"><xs:attribute name="a"/></xs:extension>
               </xs:simpleContent></xs:complexType></xs:element>
               <xs:element name="e"><xs:complexType><xs:sequence>
                 <xs:element name="s" type="xs:string"/>
               </xs:sequence></xs:complexType></xs:element>
               <xs:element name="m"><xs:complexType mixed="true"/></xs:element>
             </xs:sequence></xs:complexType></xs:element>
           </xs:schema></xsl:import-schema>
           <xsl:strip-space elements="*"/>
           <xsl:template match="/">
             <out><xsl:for-each select="//text()">[<xsl:value-of select="."/>]</xsl:for-each></out>
           </xsl:template>
         </xsl:stylesheet>"#;
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let schema = s.schema.as_ref().unwrap();
    let source = b"<doc> <s> </s><s>x</s> <c a='1'>  </c> <e> <s> </s> </e> <m> </m> </doc>";
    let run = |keep: &SimpleContent| {
        let tree =
            parse_validated_source(source, ParseOptions::default(), &SpaceRules::of(&s), keep)
                .unwrap();
        let root = urdr_xml_validate::xsd::validate(schema, &tree.root_handle()).unwrap();
        let options = TransformOptions {
            context_item: Some(Item::Node(root)),
            ..TransformOptions::default()
        };
        let params = urdr_xml_serialize::Params {
            omit_xml_declaration: true,
            ..urdr_xml_serialize::Params::default()
        };
        urdr_xml_serialize::serialize(&transform(&s, options).unwrap().principal, &params).unwrap()
    };
    // The document as written, validated, says which elements have simple
    // content: both `s` in `doc`, `c`, and the `s` in `e`.
    let whole = parse_source(source, ParseOptions::default(), &SpaceRules::default()).unwrap();
    let typed = urdr_xml_validate::xsd::validate(schema, &whole.root_handle()).unwrap();
    let keep = SimpleContent::of(&typed);
    assert!(!keep.is_empty());
    assert_eq!(run(&keep), "<out>[ ][x][  ][ ]</out>");
    // Without that, as for a document that is not validated, the
    // stylesheet's rules strip them all.
    assert_eq!(run(&SimpleContent::default()), "<out>[x]</out>");
    assert!(SimpleContent::of(&whole.root_handle()).is_empty());
}

#[test]
fn validation_finds_declarations_in_the_schemas_the_host_has_loaded() {
    // The stylesheet imports no schema; the host has one for `stock`.
    let text = r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
             xmlns:xs="http://www.w3.org/2001/XMLSchema" exclude-result-prefixes="xs"
             version="3.0" expand-text="yes">
           <xsl:template match="/">
             <xsl:variable name="v"><xsl:copy-of select="." validation="strict"/></xsl:variable>
             <out>{data($v/stock) instance of xs:integer}</out>
           </xsl:template>
         </xsl:stylesheet>"#;
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let parse = |text: &str| {
        parse_source(
            text.as_bytes(),
            ParseOptions::default(),
            &SpaceRules::default(),
        )
        .unwrap()
        .root_handle()
    };
    let schema = urdr_xml_validate::xsd::load(&[parse(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="stock" type="xs:integer"/>
           </xs:schema>"#,
    )])
    .unwrap();
    let run = |source: &str, schemas: Vec<std::sync::Arc<urdr_xml_validate::xsd::Schema>>| {
        let options = TransformOptions {
            context_item: Some(Item::Node(parse(source))),
            validation_schemas: schemas,
            ..TransformOptions::default()
        };
        let result = transform(&s, options)
            .map_err(|e| e.code().to_owned())?
            .principal;
        let params = urdr_xml_serialize::Params {
            omit_xml_declaration: true,
            ..urdr_xml_serialize::Params::default()
        };
        Ok::<_, String>(urdr_xml_serialize::serialize(&result, &params).unwrap())
    };
    let loaded = vec![std::sync::Arc::new(schema)];
    assert_eq!(
        run("<stock>12</stock>", loaded.clone()).unwrap(),
        "<out>true</out>"
    );
    assert_eq!(
        run("<stock>twelve</stock>", loaded.clone()).unwrap_err(),
        "XTTE1510"
    );
    // An element no schema declares, and a host with no schemas.
    assert_eq!(run("<other/>", loaded).unwrap_err(), "XTTE1512");
    assert_eq!(
        run("<stock>12</stock>", Vec::new()).unwrap_err(),
        "XTTE1512"
    );
}
