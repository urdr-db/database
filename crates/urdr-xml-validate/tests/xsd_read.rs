//! SA-01: reading schema documents into components.
#![allow(clippy::unwrap_used, clippy::panic)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use urdr_xdm::{AtomicType, TypeAnnotation};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd::{
    self, Content, Schema, SchemaError, SchemaErrorKind, SimpleType, Term, TypeKind, TypeRef,
    Variety,
};

const TEST_NS: &str = "http://www.w3.org/XQueryTest";

fn load(texts: &[&str]) -> Result<Schema, SchemaError> {
    let roots: Vec<_> = texts
        .iter()
        .map(|t| {
            parse_tree(t.as_bytes(), ParseOptions::default())
                .unwrap()
                .root_handle()
        })
        .collect();
    xsd::load(&roots)
}

fn complex(schema: &Schema, t: TypeRef) -> &xsd::ComplexType {
    let TypeRef::Defined(id) = t else {
        panic!("{t:?} is not a defined type")
    };
    match &schema.type_def(id).kind {
        TypeKind::Complex(c) => c,
        TypeKind::Simple(s) => panic!("{s:?} is not complex"),
    }
}

/// The child element declarations of a sequence, by local name.
fn children(schema: &Schema, content: &Content) -> Vec<(String, TypeRef)> {
    let Content::Elements { particle, .. } = content else {
        panic!("{content:?} has no element content")
    };
    let Term::Sequence(particles) = &particle.term else {
        panic!("not a sequence")
    };
    particles
        .iter()
        .map(|p| match p.term {
            Term::Element(id) => {
                let d = schema.element_decl(id);
                (d.name.1.to_string(), d.type_def)
            }
            ref t => panic!("{t:?} is not an element"),
        })
        .collect()
}

const ATOMIC_LIKE: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="http://www.w3.org/XQueryTest"
    elementFormDefault="qualified" attributeFormDefault="qualified">
  <xs:element name="root">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="date" type="xs:date"/>
        <xs:element name="decimal">
          <xs:complexType>
            <xs:simpleContent>
              <xs:extension base="xs:decimal">
                <xs:attribute name="attr" type="xs:decimal" use="required"/>
              </xs:extension>
            </xs:simpleContent>
          </xs:complexType>
        </xs:element>
        <xs:element name="id1" type="xs:ID"/>
        <xs:element name="idrefs" type="xs:IDREFS"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

#[test]
fn reads_elements_simple_content_and_list_types() {
    let schema = load(&[ATOMIC_LIKE]).unwrap();
    let root = schema.element(TEST_NS, "root").expect("root is declared");
    let root = schema.element_decl(root);
    assert!(!root.nillable);
    let ct = complex(&schema, root.type_def);
    let kids = children(&schema, &ct.content);
    let names: Vec<&str> = kids.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["date", "decimal", "id1", "idrefs"]);
    assert_eq!(kids[0].1, TypeRef::Builtin(AtomicType::Date));
    assert_eq!(kids[2].1, TypeRef::Builtin(AtomicType::Id));

    // Simple content extending xs:decimal, with a qualified attribute.
    let decimal = complex(&schema, kids[1].1);
    assert!(matches!(
        decimal.content,
        Content::Simple(TypeRef::Builtin(AtomicType::Decimal))
    ));
    let [attr] = decimal.attributes.as_slice() else {
        panic!("one attribute expected")
    };
    assert!(attr.required);
    let decl = schema.attribute_decl(attr.declaration);
    assert_eq!((&*decl.name.0, &*decl.name.1), (TEST_NS, "attr"));
    assert_eq!(decl.type_def, TypeRef::Builtin(AtomicType::Decimal));
    let annotation = schema.annotation(kids[1].1);
    assert_eq!(annotation.name(), None, "an anonymous type has no name");
    assert_eq!(
        annotation.base(),
        Some(TypeAnnotation::Atomic(AtomicType::Decimal))
    );

    // xs:IDREFS is a list of xs:IDREF, named in the xs namespace.
    let TypeRef::Defined(idrefs) = kids[3].1 else {
        panic!("xs:IDREFS is a table type")
    };
    assert!(matches!(
        schema.type_def(idrefs).kind,
        TypeKind::Simple(SimpleType {
            variety: Variety::List(TypeRef::Builtin(AtomicType::IdRef)),
            ..
        })
    ));
    let name = schema.annotation(kids[3].1).name().unwrap();
    assert_eq!(name.local_name(), "IDREFS");
}

#[test]
fn reads_the_qt3_atomic_schema() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/qt3/docs/atomic.xsd");
    let Ok(text) = std::fs::read_to_string(&path) else {
        eprintln!("SKIPPED: {} not found", path.display());
        return;
    };
    let schema = load(&[&text]).unwrap();
    let root = schema.element(TEST_NS, "root").unwrap();
    let ct = complex(&schema, schema.element_decl(root).type_def);
    let kids = children(&schema, &ct.content);
    assert_eq!(kids.len(), 37);
    assert!(kids.iter().any(|(n, _)| n == "QName"));
}

#[test]
fn names_resolve_across_documents_and_recursion_is_allowed() {
    let schema = load(&[
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="list" type="List"/>
           </xs:schema>"#,
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:complexType name="List">
               <xs:sequence>
                 <xs:element ref="list" minOccurs="0" maxOccurs="unbounded"/>
               </xs:sequence>
               <xs:attribute ref="xsi:type" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"/>
             </xs:complexType>
           </xs:schema>"#,
    ])
    .unwrap();
    let list = schema.element("", "list").unwrap();
    let t = schema.element_decl(list).type_def;
    assert_eq!(schema.type_named("", "List"), Some(t));
    let ct = complex(&schema, t);
    let Content::Elements { particle, .. } = &ct.content else {
        panic!()
    };
    let Term::Sequence(ps) = &particle.term else {
        panic!()
    };
    assert!(matches!(ps[0].term, Term::Element(id) if id == list));
    assert_eq!(ps[0].max, None);
    assert_eq!(ct.attributes.len(), 1, "xsi:type is built in");
}

#[test]
fn conditional_inclusion_drops_elements_for_other_versions() {
    let schema = load(&[r#"
        <xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
                   xmlns:vc="http://www.w3.org/2007/XMLSchema-versioning">
          <xs:element name="a" type="xs:string" vc:minVersion="1.1"/>
          <xs:element name="a" type="xs:int" vc:maxVersion="1.1"/>
          <xs:element name="b" type="xs:int" vc:minVersion="2.0"/>
          <xs:element name="c" type="xs:int" vc:typeAvailable="xs:int"/>
          <xs:element name="d" vc:typeUnavailable="xs:int"/>
          <xs:element name="e" vc:facetAvailable="xs:explicitTimezone"/>
        </xs:schema>"#])
    .unwrap();
    let a = schema.element("", "a").unwrap();
    assert_eq!(
        schema.element_decl(a).type_def,
        TypeRef::Builtin(AtomicType::String)
    );
    assert!(schema.element("", "b").is_none());
    assert!(schema.element("", "c").is_some());
    assert!(schema.element("", "d").is_none());
    assert!(schema.element("", "e").is_some());
}

fn error(texts: &[&str]) -> SchemaErrorKind {
    load(texts).unwrap_err().kind
}

#[test]
fn invalid_schemas_name_the_broken_constraint() {
    let xs = |body: &str| {
        format!(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{body}</xs:schema>"#)
    };
    let cases = [
        (
            xs(r#"<xs:element name="a" type="nothing"/>"#),
            "src-resolve",
        ),
        (
            xs(r#"<xs:element name="a"/><xs:element name="a"/>"#),
            "sch-props-correct.2",
        ),
        (
            xs(r#"<xs:complexType name="t"><xs:sequence>
                    <xs:element name="a" minOccurs="2" maxOccurs="1"/>
                  </xs:sequence></xs:complexType>"#),
            "p-props-correct.2.1",
        ),
        (
            xs(r#"<xs:complexType name="t">
                    <xs:attribute name="a"/><xs:attribute name="a"/>
                  </xs:complexType>"#),
            "ct-props-correct.4",
        ),
        (xs(r#"<xs:elephant/>"#), "s4s-elt-invalid-content"),
        ("<schema/>".to_owned(), "schema_reference"),
    ];
    for (text, constraint) in cases {
        assert_eq!(
            error(&[&text]),
            SchemaErrorKind::Invalid(constraint),
            "{text}"
        );
    }
}

#[test]
fn constructs_not_read_yet_are_reported_not_ignored() {
    let xs = |body: &str| {
        format!(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{body}</xs:schema>"#)
    };
    for body in [
        r#"<xs:import namespace="urn:x"/>"#,
        r#"<xs:simpleType name="s"><xs:restriction base="xs:int">
             <xs:assertion test="$value gt 0"/>
           </xs:restriction></xs:simpleType>"#,
        r#"<xs:element name="a" default="1"/>"#,
        r#"<xs:complexType name="t"><xs:sequence><xs:any/></xs:sequence></xs:complexType>"#,
        r#"<xs:complexType name="t"><xs:sequence>
             <xs:element name="a" maxOccurs="99999999999999"/>
           </xs:sequence></xs:complexType>"#,
    ] {
        assert_eq!(error(&[&xs(body)]), SchemaErrorKind::Unsupported, "{body}");
    }
}

#[test]
fn schema_documents_are_checked_against_the_schema_for_schemas() {
    let xs = |body: &str| {
        format!(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{body}</xs:schema>"#)
    };
    let cases = [
        (r#"<xs:element name="a" bogus="1"/>"#, "s4s-att-not-allowed"),
        (
            r#"<xs:element name="a" minOccurs="1"/>"#,
            "s4s-att-not-allowed",
        ),
        (r#"<xs:element name="foo:"/>"#, "s4s-att-invalid-value"),
        (
            r#"<xs:element name="a" id="x"/><xs:element name="b" id="x"/>"#,
            "s4s-att-invalid-value",
        ),
        (
            r#"<xs:complexType name="t"><xs:all maxOccurs="2"><xs:element name="a"/></xs:all></xs:complexType>"#,
            "s4s-att-invalid-value",
        ),
        (
            r#"<xs:complexType name="t"><xs:attribute name="a"/><xs:sequence/></xs:complexType>"#,
            "s4s-elt-invalid-content",
        ),
        (
            r#"<xs:element name="a"><xs:complexType/><xs:annotation/></xs:element>"#,
            "s4s-elt-invalid-content",
        ),
        (
            r#"<xs:element name="a">text</xs:element>"#,
            "s4s-elt-character",
        ),
        (
            r#"<xs:element name="a" xmlns:vc="http://www.w3.org/2007/XMLSchema-versioning" vc:minVersion="10g"/>"#,
            "s4s-att-invalid-value",
        ),
    ];
    for (body, constraint) in cases {
        assert_eq!(
            error(&[&xs(body)]),
            SchemaErrorKind::Invalid(constraint),
            "{body}"
        );
    }
    // Anything goes inside xs:appinfo and xs:documentation.
    load(&[&xs(
        r#"<xs:annotation><xs:appinfo><any thing="1">text</any></xs:appinfo></xs:annotation>"#,
    )])
    .unwrap();
}

#[test]
fn content_models_must_be_unambiguous_and_consistent() {
    let xs = |body: &str| {
        format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:complexType name="t">{body}</xs:complexType></xs:schema>"#
        )
    };
    let cases = [
        // (a, (b, c | b, d)): after a, a b could start either branch.
        (
            r#"<xs:sequence><xs:element name="a"/><xs:choice>
                 <xs:sequence><xs:element name="b"/><xs:element name="c"/></xs:sequence>
                 <xs:sequence><xs:element name="b"/><xs:element name="d"/></xs:sequence>
               </xs:choice></xs:sequence>"#,
            "cos-nonambig",
        ),
        (
            r#"<xs:sequence><xs:element name="a" maxOccurs="2"/><xs:element name="a"/></xs:sequence>"#,
            "cos-nonambig",
        ),
        (
            r#"<xs:all><xs:element name="a"/><xs:element name="a"/></xs:all>"#,
            "cos-nonambig",
        ),
        (
            r#"<xs:sequence><xs:element name="a" type="xs:int"/><xs:element name="b"/><xs:element name="a" type="xs:string"/></xs:sequence>"#,
            "cos-element-consistent",
        ),
    ];
    for (body, constraint) in cases {
        assert_eq!(
            error(&[&xs(body)]),
            SchemaErrorKind::Invalid(constraint),
            "{body}"
        );
    }
    // Repetitions of one particle are not ambiguous.
    load(&[&xs(
        r#"<xs:sequence maxOccurs="3"><xs:element name="a" minOccurs="0" maxOccurs="2"/><xs:element name="b"/></xs:sequence>"#,
    )])
    .unwrap();
}

#[test]
fn names_in_other_namespaces_need_an_import() {
    let text = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
                     targetNamespace="urn:a" xmlns:b="urn:b">
                    <xs:element name="a" type="b:t"/>
                  </xs:schema>"#;
    assert_eq!(error(&[text]), SchemaErrorKind::Invalid("src-resolve.4.2"));
}

#[test]
fn simple_types_must_restrict_their_base() {
    let st = |body: &str| {
        format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                 <xs:simpleType name="s">{body}</xs:simpleType>
               </xs:schema>"#
        )
    };
    let cases = [
        (
            r#"<xs:restriction base="xs:string"><xs:minInclusive value="1"/></xs:restriction>"#,
            "cos-applicable-facets",
        ),
        (
            r#"<xs:restriction base="xs:byte"><xs:maxInclusive value="200"/></xs:restriction>"#,
            "maxInclusive-valid-restriction",
        ),
        (
            r#"<xs:restriction base="xs:int">
                 <xs:minInclusive value="5"/><xs:maxInclusive value="4"/>
               </xs:restriction>"#,
            "minInclusive-less-than-equal-to-maxInclusive",
        ),
        (
            r#"<xs:restriction base="xs:token"><xs:whiteSpace value="preserve"/></xs:restriction>"#,
            "whiteSpace-valid-restriction",
        ),
        (
            r#"<xs:restriction base="xs:int"><xs:enumeration value="x"/></xs:restriction>"#,
            "enumeration-valid-restriction",
        ),
        (
            r#"<xs:restriction base="xs:string"><xs:pattern value="(?:a)"/></xs:restriction>"#,
            "cos-pattern-valid",
        ),
        (
            r#"<xs:restriction base="xs:anySimpleType"/>"#,
            "st-props-correct.1",
        ),
        (r#"<xs:restriction base="s"/>"#, "st-props-correct.2"),
        (r#"<xs:list itemType="xs:IDREFS"/>"#, "cos-st-restricts.2.1"),
        (
            r#"<xs:restriction base="xs:string">
                 <xs:length value="2"/><xs:maxLength value="3"/>
               </xs:restriction>"#,
            "length-minLength-maxLength",
        ),
    ];
    for (body, constraint) in cases {
        assert_eq!(
            error(&[&st(body)]),
            SchemaErrorKind::Invalid(constraint),
            "{body}"
        );
    }
    // A fixed facet cannot change, and final forbids the derivation.
    let fixed = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <xs:simpleType name="a" final="list">
          <xs:restriction base="xs:string"><xs:maxLength value="5" fixed="true"/></xs:restriction>
        </xs:simpleType>
        <xs:simpleType name="b">
          <xs:restriction base="a"><xs:maxLength value="4"/></xs:restriction>
        </xs:simpleType>
      </xs:schema>"#;
    assert_eq!(
        error(&[fixed]),
        SchemaErrorKind::Invalid("maxLength-valid-restriction")
    );
    let final_list = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
        <xs:simpleType name="a" final="list"><xs:restriction base="xs:string"/></xs:simpleType>
        <xs:simpleType name="b"><xs:list itemType="a"/></xs:simpleType>
      </xs:schema>"#;
    assert_eq!(
        error(&[final_list]),
        SchemaErrorKind::Invalid("st-props-correct.3")
    );
}
