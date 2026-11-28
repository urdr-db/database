//! SA-01: reading schema documents into components.
#![allow(clippy::unwrap_used, clippy::panic)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use urdr_xdm::{AtomicType, TypeAnnotation};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd::{
    self, Content, Namespaces, Process, Schema, SchemaError, SchemaErrorKind, SimpleType, Term,
    TypeKind, TypeRef, Variety,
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
fn the_schema_for_schema_documents_may_describe_built_in_types() {
    // The schema for schema documents defines `xs:anyType` as well as
    // XML can; the built-in type stands, and its own types are read.
    let xs = "http://www.w3.org/2001/XMLSchema";
    let s4s = |body: &str| {
        format!(
            r#"<xs:schema xmlns:xs="{xs}" targetNamespace="{xs}">
                 <xs:complexType name="anyType" mixed="true">
                   <xs:sequence>
                     <xs:any minOccurs="0" maxOccurs="unbounded" processContents="lax"/>
                   </xs:sequence>
                   <xs:anyAttribute processContents="lax"/>
                 </xs:complexType>
                 <xs:simpleType name="formChoice">
                   <xs:restriction base="xs:NMTOKEN">
                     <xs:enumeration value="qualified"/>
                     <xs:enumeration value="unqualified"/>
                   </xs:restriction>
                 </xs:simpleType>{body}
               </xs:schema>"#
        )
    };
    let schema = load(&[&s4s("")]).unwrap();
    assert_eq!(schema.type_named(xs, "anyType"), Some(TypeRef::AnyType));
    assert!(matches!(
        schema.type_named(xs, "formChoice"),
        Some(TypeRef::Defined(_))
    ));
    // A type that is not built in still cannot be defined twice.
    let twice = s4s(
        r#"<xs:simpleType name="formChoice"><xs:restriction base="xs:NMTOKEN"/></xs:simpleType>"#,
    );
    assert_eq!(
        load(&[&twice]).unwrap_err().kind,
        SchemaErrorKind::Invalid("sch-props-correct.2")
    );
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
        r#"<xs:simpleType name="s"><xs:restriction base="xs:int">
             <xs:assertion test="$value gt 0"/>
           </xs:restriction></xs:simpleType>"#,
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

/// Schema documents by location, parsed on first use and kept, as a
/// caller's resolver would.
struct Documents {
    texts: Vec<(&'static str, &'static str)>,
    parsed: std::cell::RefCell<std::collections::HashMap<&'static str, urdr_xdm::NodeHandle>>,
}

impl Documents {
    fn new(texts: Vec<(&'static str, &'static str)>) -> Self {
        Self {
            texts,
            parsed: std::cell::RefCell::default(),
        }
    }

    fn get(&self, location: &str) -> Option<urdr_xdm::NodeHandle> {
        let (name, text) = self.texts.iter().find(|(n, _)| *n == location)?;
        let mut parsed = self.parsed.borrow_mut();
        Some(
            parsed
                .entry(name)
                .or_insert_with(|| {
                    parse_tree(text.as_bytes(), ParseOptions::default())
                        .unwrap()
                        .root_handle()
                })
                .clone(),
        )
    }

    fn load(&self, first: &str) -> Result<Schema, SchemaError> {
        xsd::load_with(&[self.get(first).unwrap()], self)
    }
}

impl xsd::SchemaResolver for Documents {
    fn resolve(
        &self,
        _base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<urdr_xdm::NodeHandle>, String> {
        match location {
            Some("broken.xsd") => Err("not well-formed".into()),
            Some(l) => Ok(self.get(l)),
            None => Ok(None),
        }
    }
}

#[test]
fn includes_and_imports_bring_in_other_documents() {
    let docs = Documents::new(vec![
        (
            "main.xsd",
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
                 targetNamespace="urn:main" xmlns:m="urn:main" xmlns:o="urn:other">
                 <xs:include schemaLocation="chameleon.xsd"/>
                 <xs:include schemaLocation="main.xsd"/>
                 <xs:import namespace="urn:other" schemaLocation="other.xsd"/>
                 <xs:element name="root">
                   <xs:complexType><xs:sequence>
                     <xs:element ref="m:part"/>
                     <xs:element ref="o:note"/>
                   </xs:sequence></xs:complexType>
                 </xs:element>
               </xs:schema>"#,
        ),
        (
            "chameleon.xsd",
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                 <xs:element name="part" type="code"/>
                 <xs:simpleType name="code">
                   <xs:restriction base="xs:token"><xs:maxLength value="4"/></xs:restriction>
                 </xs:simpleType>
               </xs:schema>"#,
        ),
        (
            "other.xsd",
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
                 targetNamespace="urn:other">
                 <xs:import namespace="urn:main" schemaLocation="main.xsd"/>
                 <xs:element name="note" type="xs:string"/>
               </xs:schema>"#,
        ),
    ]);
    let schema = docs.load("main.xsd").unwrap();
    assert!(schema.element("urn:main", "root").is_some());
    // A document without a target namespace takes the includer's, and so
    // do the names it refers to.
    let part = schema.element("urn:main", "part").unwrap();
    let t = schema.element_decl(part).type_def;
    assert_eq!(
        schema.annotation(t).name().unwrap().namespace(),
        Some("urn:main")
    );
    assert!(schema.type_named("urn:main", "code").is_some());
    assert!(schema.element("urn:other", "note").is_some());

    // Without the documents, references into them do not resolve.
    let alone = xsd::load(&[docs.get("main.xsd").unwrap()]);
    assert_eq!(
        alone.unwrap_err().kind,
        SchemaErrorKind::Invalid("src-resolve")
    );
}

#[test]
fn include_and_import_rules() {
    let xs = |body: &'static str| -> &'static str { body };
    let cases: [(Vec<(&'static str, &'static str)>, &str); 4] = [
        (
            vec![
                (
                    "a.xsd",
                    xs(
                        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:a">
                         <xs:include schemaLocation="b.xsd"/></xs:schema>"#,
                    ),
                ),
                (
                    "b.xsd",
                    xs(
                        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:b"/>"#,
                    ),
                ),
            ],
            "src-include.2.1",
        ),
        (
            vec![(
                "a.xsd",
                xs(
                    r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:a">
                     <xs:import namespace="urn:a"/></xs:schema>"#,
                ),
            )],
            "src-import.1.1",
        ),
        (
            vec![
                (
                    "a.xsd",
                    xs(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                         <xs:import namespace="urn:x" schemaLocation="b.xsd"/></xs:schema>"#),
                ),
                (
                    "b.xsd",
                    xs(
                        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:y"/>"#,
                    ),
                ),
            ],
            "src-import.3.1",
        ),
        (
            vec![(
                "a.xsd",
                xs(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                     <xs:include schemaLocation="broken.xsd"/></xs:schema>"#),
            )],
            "src-include.1",
        ),
    ];
    for (texts, constraint) in cases {
        let docs = Documents::new(texts);
        assert_eq!(
            docs.load("a.xsd").unwrap_err().kind,
            SchemaErrorKind::Invalid(constraint),
            "{constraint}"
        );
    }
    // The XML namespace's attributes are known without its document.
    let docs = Documents::new(vec![(
        "a.xsd",
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:import namespace="http://www.w3.org/XML/1998/namespace"/>
             <xs:element name="e"><xs:complexType>
               <xs:attribute ref="xml:lang"/><xs:attribute ref="xml:space"/>
             </xs:complexType></xs:element>
           </xs:schema>"#,
    )]);
    let schema = docs.load("a.xsd").unwrap();
    let ok = parse_tree(
        br#"<e xml:lang="en" xml:space="preserve"/>"#,
        ParseOptions::default(),
    )
    .unwrap()
    .root_handle();
    assert!(xsd::validate(&schema, &ok).is_ok());
    let bad = parse_tree(br#"<e xml:space="keep"/>"#, ParseOptions::default())
        .unwrap()
        .root_handle();
    assert!(xsd::validate(&schema, &bad).is_err());
}

#[test]
fn named_groups_and_attribute_groups_are_read() {
    let xs = |body: &str| {
        format!(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{body}</xs:schema>"#)
    };
    // A group may hold an element whose type refers to the group again,
    // and attribute groups may refer to each other in a circle.
    let schema = load(&[&xs(r#"
        <xs:group name="list"><xs:sequence>
          <xs:element name="ul"><xs:complexType>
            <xs:group ref="list" minOccurs="0" maxOccurs="unbounded"/>
          </xs:complexType></xs:element>
        </xs:sequence></xs:group>
        <xs:attributeGroup name="a">
          <xs:attribute name="x"/><xs:attributeGroup ref="b"/>
        </xs:attributeGroup>
        <xs:attributeGroup name="b">
          <xs:attribute name="y" use="required"/><xs:attributeGroup ref="a"/>
        </xs:attributeGroup>
        <xs:complexType name="t">
          <xs:group ref="list"/>
          <xs:attributeGroup ref="a"/><xs:attributeGroup ref="b"/>
        </xs:complexType>"#)])
    .unwrap();
    let t = complex(&schema, schema.type_named("", "t").unwrap());
    let names: Vec<(String, bool)> = t
        .attributes
        .iter()
        .map(|u| {
            (
                schema.attribute_decl(u.declaration).name.1.to_string(),
                u.required,
            )
        })
        .collect();
    assert_eq!(names, [("x".to_owned(), false), ("y".to_owned(), true)]);
    assert_eq!(children(&schema, &t.content)[0].0, "ul");

    // Every complex type of the document takes the default attribute
    // group, unless it says otherwise.
    let schema = load(&[&xs(r#"
        <xs:attributeGroup name="d"><xs:attribute name="lang"/></xs:attributeGroup>
        <xs:complexType name="with"/>
        <xs:complexType name="without" defaultAttributesApply="false"/>"#)
    .replace("<xs:schema ", r#"<xs:schema defaultAttributes="d" "#)])
    .unwrap();
    let count = |n| {
        complex(&schema, schema.type_named("", n).unwrap())
            .attributes
            .len()
    };
    assert_eq!((count("with"), count("without")), (1, 0));

    let cases = [
        (
            r#"<xs:complexType name="t"><xs:group ref="g"/></xs:complexType>"#,
            "src-resolve",
        ),
        (
            r#"<xs:group name="g"><xs:sequence><xs:group ref="g"/></xs:sequence></xs:group>"#,
            "mg-props-correct.2",
        ),
        (
            r#"<xs:group name="g"><xs:all><xs:element name="a"/></xs:all></xs:group>
               <xs:complexType name="t"><xs:sequence><xs:group ref="g"/></xs:sequence></xs:complexType>"#,
            "cos-all-limited.1.2",
        ),
        (
            r#"<xs:group name="g"><xs:sequence><xs:element name="a"/></xs:sequence></xs:group>
               <xs:complexType name="t"><xs:all><xs:group ref="g"/></xs:all></xs:complexType>"#,
            "cos-all-limited.2",
        ),
        (
            r#"<xs:group name="g"><xs:sequence minOccurs="0"><xs:element name="a"/></xs:sequence></xs:group>"#,
            "s4s-att-not-allowed",
        ),
        (
            r#"<xs:group name="g"><xs:choice><xs:element name="a"/><xs:element name="a"/></xs:choice></xs:group>"#,
            "cos-nonambig",
        ),
        (
            r#"<xs:attributeGroup name="g"><xs:attribute name="a"/></xs:attributeGroup>
               <xs:complexType name="t"><xs:attribute name="a"/><xs:attributeGroup ref="g"/></xs:complexType>"#,
            "ct-props-correct.4",
        ),
        (
            r#"<xs:attributeGroup name="g"><xs:attribute name="xmlns"/></xs:attributeGroup>"#,
            "no-xmlns",
        ),
    ];
    for (body, constraint) in cases {
        assert_eq!(
            error(&[&xs(body)]),
            SchemaErrorKind::Invalid(constraint),
            "{body}"
        );
    }
    let missing = xs(r#"<xs:complexType name="t"/>"#)
        .replace("<xs:schema ", r#"<xs:schema defaultAttributes="none" "#);
    assert_eq!(error(&[&missing]), SchemaErrorKind::Invalid("src-resolve"));
}

#[test]
fn wildcards_are_read() {
    let xs = |body: &str| {
        format!(
            r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:t" xmlns:t="urn:t">{body}</xs:schema>"###
        )
    };
    let schema = load(&[&xs(r###"
        <xs:attributeGroup name="g"><xs:anyAttribute namespace="urn:a urn:b"/></xs:attributeGroup>
        <xs:complexType name="t">
          <xs:sequence><xs:any namespace="##other" processContents="lax" notQName="q:x" xmlns:q="urn:q"/></xs:sequence>
          <xs:attributeGroup ref="t:g"/>
          <xs:anyAttribute namespace="urn:b urn:c" processContents="skip"/>
        </xs:complexType>"###)])
    .unwrap();
    let t = complex(&schema, schema.type_named("urn:t", "t").unwrap());
    let Content::Elements { particle, .. } = &t.content else {
        panic!("element content expected")
    };
    let Term::Sequence(ps) = &particle.term else {
        panic!("a sequence expected")
    };
    let Term::Any(w) = ps[0].term else {
        panic!("a wildcard expected")
    };
    let w = schema.wildcard(w);
    assert_eq!(w.process, Process::Lax);
    assert!(!w.namespaces.allows("urn:t") && !w.namespaces.allows(""));
    assert!(w.namespaces.allows("urn:q"));
    assert_eq!(w.not_names.len(), 1);
    // The type's own wildcard and its group's intersect, keeping the
    // type's processContents.
    let a = t.attribute_wildcard.as_ref().unwrap();
    assert_eq!(a.namespaces, Namespaces::Only(vec!["urn:b".into()]));
    assert_eq!(a.process, Process::Skip);

    let cases = [
        (
            r###"<xs:complexType name="u"><xs:sequence><xs:any namespace="##local" notNamespace="urn:a"/></xs:sequence></xs:complexType>"###,
            "src-wildcard.1",
        ),
        (
            r###"<xs:complexType name="u"><xs:sequence><xs:any namespace="##local" notQName="t:x"/></xs:sequence></xs:complexType>"###,
            "wc-props-correct.4",
        ),
        (
            r###"<xs:complexType name="u"><xs:anyAttribute processContents="maybe"/></xs:complexType>"###,
            "s4s-att-invalid-value",
        ),
        (
            r###"<xs:complexType name="u"><xs:choice><xs:any namespace="##any"/><xs:any namespace="urn:a"/></xs:choice></xs:complexType>"###,
            "cos-nonambig",
        ),
    ];
    for (body, constraint) in cases {
        assert_eq!(
            error(&[&xs(body)]),
            SchemaErrorKind::Invalid(constraint),
            "{body}"
        );
    }
    // An element particle takes precedence over a wildcard that also
    // matches its name (XSD 1.1), so the two do not compete.
    load(&[&xs(
        r###"<xs:complexType name="u"><xs:choice><xs:element name="a"/><xs:any namespace="##any"/></xs:choice></xs:complexType>"###,
    )])
    .unwrap();
}

#[test]
fn default_and_fixed_values_are_checked_against_their_type() {
    let xs = |body: &str| {
        format!(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{body}</xs:schema>"#)
    };
    let schema = load(&[&xs(r#"
        <xs:attribute name="g" type="xs:int" fixed="+07"/>
        <xs:element name="e" type="xs:decimal" default="1.50"/>
        <xs:complexType name="t">
          <xs:attribute name="a" type="xs:token" default="  x   y "/>
          <xs:attribute ref="g"/>
        </xs:complexType>"#)])
    .unwrap();
    let e = schema.element_decl(schema.element("", "e").unwrap());
    let v = e.value.as_ref().unwrap();
    assert!(!v.fixed);
    assert_eq!(v.lexical, "1.50");
    let t = complex(&schema, schema.type_named("", "t").unwrap());
    let a = t.attributes[0].value.as_ref().unwrap();
    assert_eq!(
        a.lexical, "x y",
        "normalized by the type's whitespace facet"
    );
    let g = t.attributes[1].value.as_ref().unwrap();
    assert!(g.fixed, "a reference takes the declaration's fixed value");

    let cases = [
        (
            r#"<xs:attribute name="a" type="xs:int" default="x"/>"#,
            "a-props-correct.2",
        ),
        (
            r#"<xs:attribute name="a" default="1" fixed="1"/>"#,
            "src-attribute.1",
        ),
        (
            r#"<xs:element name="e" type="xs:int" fixed="x"/>"#,
            "e-props-correct.2",
        ),
        (
            r#"<xs:element name="e" default="1" fixed="1"/>"#,
            "src-element.1",
        ),
        (
            r#"<xs:complexType name="t"><xs:attribute name="a" use="required" default="1"/></xs:complexType>"#,
            "src-attribute.2",
        ),
        (
            r#"<xs:complexType name="t"><xs:attribute name="a" use="prohibited" fixed="1"/></xs:complexType>"#,
            "src-attribute.2",
        ),
        (
            r#"<xs:attribute name="g" fixed="1"/>
               <xs:complexType name="t"><xs:attribute ref="g" fixed="2"/></xs:complexType>"#,
            "au-props-correct.2",
        ),
        (
            r#"<xs:element name="e" default="x"><xs:complexType><xs:sequence><xs:element name="c"/></xs:sequence></xs:complexType></xs:element>"#,
            "cos-valid-default.2.1",
        ),
    ];
    for (body, constraint) in cases {
        assert_eq!(
            error(&[&xs(body)]),
            SchemaErrorKind::Invalid(constraint),
            "{body}"
        );
    }
}

#[test]
fn complex_types_derive_from_complex_types() {
    let xs = |body: &str| {
        format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:t" xmlns:t="urn:t">{body}</xs:schema>"#
        )
    };
    let schema = load(&[&xs(r#"
        <xs:complexType name="base">
          <xs:sequence><xs:element name="a" type="xs:string"/></xs:sequence>
          <xs:attribute name="x" type="xs:int"/>
          <xs:anyAttribute namespace="urn:a"/>
        </xs:complexType>
        <xs:complexType name="more">
          <xs:complexContent>
            <xs:extension base="t:base">
              <xs:sequence><xs:element name="b" type="xs:int"/></xs:sequence>
              <xs:attribute name="y" type="xs:int"/>
              <xs:anyAttribute namespace="urn:b"/>
            </xs:extension>
          </xs:complexContent>
        </xs:complexType>
        <xs:complexType name="less">
          <xs:complexContent>
            <xs:restriction base="t:more">
              <xs:sequence>
                <xs:sequence><xs:element name="a" type="xs:token"/></xs:sequence>
                <xs:sequence><xs:element name="b" type="xs:byte"/></xs:sequence>
              </xs:sequence>
              <xs:attribute name="y" use="prohibited"/>
            </xs:restriction>
          </xs:complexContent>
        </xs:complexType>
        <xs:complexType name="price">
          <xs:simpleContent>
            <xs:extension base="xs:decimal"><xs:attribute name="currency"/></xs:extension>
          </xs:simpleContent>
        </xs:complexType>
        <xs:complexType name="small-price">
          <xs:simpleContent>
            <xs:restriction base="t:price"><xs:maxInclusive value="10"/></xs:restriction>
          </xs:simpleContent>
        </xs:complexType>
        <!-- A base that contains an element of the type derived from it. -->
        <xs:complexType name="node">
          <xs:sequence><xs:element name="child" type="t:leaf" minOccurs="0"/></xs:sequence>
        </xs:complexType>
        <xs:complexType name="leaf">
          <xs:complexContent><xs:extension base="t:node"/></xs:complexContent>
        </xs:complexType>"#)])
    .unwrap();
    let named = |n: &str| schema.type_named("urn:t", n).unwrap();
    let attribute_names = |t: &xsd::ComplexType| -> Vec<String> {
        t.attributes
            .iter()
            .map(|u| schema.attribute_decl(u.declaration).name.1.to_string())
            .collect()
    };
    // An extension: the base's content, then its own, in a sequence; the
    // base's attributes and its own; the wildcards' union.
    let more = complex(&schema, named("more"));
    assert_eq!(more.base, named("base"));
    assert_eq!(more.derivation, xsd::Derivation::Extension);
    let Content::Elements { particle, .. } = &more.content else {
        panic!("element content expected")
    };
    let Term::Sequence(parts) = &particle.term else {
        panic!("a sequence expected")
    };
    assert_eq!(parts.len(), 2);
    assert_eq!(attribute_names(more), ["x", "y"]);
    assert_eq!(
        more.attribute_wildcard.as_ref().unwrap().namespaces,
        Namespaces::Only(vec!["urn:b".into(), "urn:a".into()])
    );
    // A restriction keeps the base's attributes it does not prohibit and
    // only its own wildcard.
    let less = complex(&schema, named("less"));
    assert_eq!(less.derivation, xsd::Derivation::Restriction);
    assert_eq!(attribute_names(less), ["x"]);
    assert!(less.attribute_wildcard.is_none());
    // Simple content restricted with a facet: a new simple type derived
    // from the base's.
    let small = complex(&schema, named("small-price"));
    let Content::Simple(t) = small.content else {
        panic!("simple content expected")
    };
    assert_ne!(t, TypeRef::Builtin(AtomicType::Decimal));
    assert!(
        schema
            .annotation(t)
            .derives_from(&TypeAnnotation::Atomic(AtomicType::Decimal))
    );
    assert_eq!(attribute_names(small), ["currency"]);
    // The derived type got its base's content although the base needed it
    // first.
    assert!(matches!(
        complex(&schema, named("leaf")).content,
        Content::Elements { .. }
    ));
    // Types may refer to each other in any order: here `t` needs `u`,
    // whose base `w` needs `u` too.
    let schema = load(&[&xs(r#"
        <xs:complexType name="t"><xs:sequence><xs:element name="a" type="t:u"/></xs:sequence></xs:complexType>
        <xs:complexType name="u"><xs:complexContent><xs:extension base="t:w">
          <xs:attribute name="x"/>
        </xs:extension></xs:complexContent></xs:complexType>
        <xs:complexType name="w"><xs:sequence><xs:element name="b" type="t:u" minOccurs="0"/></xs:sequence></xs:complexType>"#)])
    .unwrap();
    let u = complex(&schema, schema.type_named("urn:t", "u").unwrap());
    assert!(matches!(u.content, Content::Elements { .. }));
    assert_eq!(u.attributes.len(), 1);

    let cases = [
        (
            r#"<xs:complexType name="u"><xs:complexContent><xs:extension base="xs:int"/></xs:complexContent></xs:complexType>"#,
            "src-ct.1",
        ),
        (
            r#"<xs:complexType name="b" final="extension"/>
               <xs:complexType name="u"><xs:complexContent><xs:extension base="t:b"/></xs:complexContent></xs:complexType>"#,
            "cos-ct-extends.1.1",
        ),
        (
            r#"<xs:complexType name="b" mixed="true"><xs:sequence><xs:element name="a"/></xs:sequence></xs:complexType>
               <xs:complexType name="u"><xs:complexContent><xs:extension base="t:b">
                 <xs:sequence><xs:element name="c"/></xs:sequence>
               </xs:extension></xs:complexContent></xs:complexType>"#,
            "cos-ct-extends.1.4.3.2.2.1",
        ),
        (
            r#"<xs:complexType name="b"><xs:all><xs:element name="a"/></xs:all></xs:complexType>
               <xs:complexType name="u"><xs:complexContent><xs:extension base="t:b">
                 <xs:sequence><xs:element name="c"/></xs:sequence>
               </xs:extension></xs:complexContent></xs:complexType>"#,
            "cos-all-limited.1.2",
        ),
        (
            r#"<xs:complexType name="u"><xs:simpleContent><xs:restriction base="xs:int"/></xs:simpleContent></xs:complexType>"#,
            "src-ct.2.1",
        ),
        (
            r#"<xs:complexType name="b"><xs:sequence><xs:element name="a"/></xs:sequence></xs:complexType>
               <xs:complexType name="u"><xs:complexContent><xs:restriction base="t:b">
                 <xs:sequence><xs:element name="a"/><xs:element name="c"/></xs:sequence>
               </xs:restriction></xs:complexContent></xs:complexType>"#,
            "derivation-ok-restriction.5.4.2",
        ),
        (
            r#"<xs:complexType name="b"><xs:sequence><xs:element name="a" type="xs:int"/></xs:sequence></xs:complexType>
               <xs:complexType name="u"><xs:complexContent><xs:restriction base="t:b">
                 <xs:sequence><xs:element name="a" type="xs:string"/></xs:sequence>
               </xs:restriction></xs:complexContent></xs:complexType>"#,
            "derivation-ok-restriction.5.4.2",
        ),
        (
            r#"<xs:complexType name="b"><xs:sequence><xs:element name="a"/></xs:sequence></xs:complexType>
               <xs:complexType name="u"><xs:complexContent><xs:restriction base="t:b"/></xs:complexContent></xs:complexType>"#,
            "derivation-ok-restriction.5",
        ),
        (
            r#"<xs:complexType name="b"><xs:attribute name="x" use="required"/></xs:complexType>
               <xs:complexType name="u"><xs:complexContent><xs:restriction base="t:b">
                 <xs:attribute name="x"/>
               </xs:restriction></xs:complexContent></xs:complexType>"#,
            "derivation-ok-restriction.2.1.1",
        ),
        (
            r#"<xs:complexType name="b"/>
               <xs:complexType name="u"><xs:complexContent><xs:restriction base="t:b">
                 <xs:attribute name="x"/>
               </xs:restriction></xs:complexContent></xs:complexType>"#,
            "derivation-ok-restriction.2.2",
        ),
        (
            r#"<xs:complexType name="b"><xs:attribute name="x" use="required"/></xs:complexType>
               <xs:complexType name="u"><xs:complexContent><xs:restriction base="t:b">
                 <xs:attribute name="x" use="prohibited"/>
               </xs:restriction></xs:complexContent></xs:complexType>"#,
            "derivation-ok-restriction.3",
        ),
        (
            r#"<xs:complexType name="b"><xs:anyAttribute namespace="urn:a"/></xs:complexType>
               <xs:complexType name="u"><xs:complexContent><xs:restriction base="t:b">
                 <xs:anyAttribute/>
               </xs:restriction></xs:complexContent></xs:complexType>"#,
            "derivation-ok-restriction.4.2",
        ),
        (
            r#"<xs:complexType name="a"><xs:complexContent><xs:restriction base="t:b"/></xs:complexContent></xs:complexType>
               <xs:complexType name="b"><xs:complexContent><xs:restriction base="t:a"/></xs:complexContent></xs:complexType>"#,
            "ct-props-correct.3",
        ),
    ];
    for (body, constraint) in cases {
        assert_eq!(
            load(&[&xs(body)]).unwrap_err().kind,
            SchemaErrorKind::Invalid(constraint),
            "{body}"
        );
    }
}

#[test]
fn restrictions_are_checked_by_what_they_allow() {
    let xs = |body: &str| {
        format!(
            r##"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:t" xmlns:t="urn:t">{body}</xs:schema>"##
        )
    };
    let restriction = |base: &str, derived: &str| {
        load(&[&xs(&format!(
            r##"<xs:complexType name="b">{base}</xs:complexType>
               <xs:complexType name="r"><xs:complexContent><xs:restriction base="t:b">{derived}</xs:restriction></xs:complexContent></xs:complexType>"##
        ))])
        .map(|_| ())
        .map_err(|e| e.kind)
    };
    let invalid = Err(SchemaErrorKind::Invalid("derivation-ok-restriction.5.4.2"));
    // Fewer occurrences, one branch of a choice, a wildcard narrowed to an
    // element or to fewer namespaces: each allows less.
    assert_eq!(
        restriction(
            r##"<xs:sequence><xs:element name="a" maxOccurs="5"/></xs:sequence>"##,
            r##"<xs:sequence><xs:element name="a" minOccurs="2" maxOccurs="3"/></xs:sequence>"##
        ),
        Ok(())
    );
    assert_eq!(
        restriction(
            r##"<xs:choice><xs:element name="a"/><xs:element name="b"/></xs:choice>"##,
            r##"<xs:sequence><xs:element name="b"/></xs:sequence>"##
        ),
        Ok(())
    );
    assert_eq!(
        restriction(
            r###"<xs:sequence><xs:any namespace="##any" processContents="lax" maxOccurs="unbounded"/></xs:sequence>"###,
            r##"<xs:sequence><xs:element name="a"/><xs:any namespace="urn:x" processContents="strict"/></xs:sequence>"##
        ),
        Ok(())
    );
    // More occurrences, an element the base does not have, a wildcard for
    // an element, a weaker processContents: each allows more.
    assert_eq!(
        restriction(
            r##"<xs:sequence><xs:element name="a" maxOccurs="2"/></xs:sequence>"##,
            r##"<xs:sequence><xs:element name="a" maxOccurs="3"/></xs:sequence>"##
        ),
        invalid
    );
    assert_eq!(
        restriction(
            r##"<xs:sequence><xs:element name="a"/></xs:sequence>"##,
            r###"<xs:sequence><xs:any namespace="##local"/></xs:sequence>"###
        ),
        invalid
    );
    assert_eq!(
        restriction(
            r##"<xs:sequence><xs:any processContents="strict"/></xs:sequence>"##,
            r##"<xs:sequence><xs:any processContents="lax"/></xs:sequence>"##
        ),
        invalid
    );
    // All groups: by what they allow too, in any order.
    assert_eq!(
        restriction(
            r##"<xs:all><xs:element name="a" minOccurs="0"/><xs:element name="b"/></xs:all>"##,
            r##"<xs:all><xs:element name="b"/></xs:all>"##
        ),
        Ok(())
    );
    assert_eq!(
        restriction(
            r##"<xs:all><xs:element name="a" minOccurs="0"/><xs:element name="b"/></xs:all>"##,
            r##"<xs:all><xs:element name="a"/></xs:all>"##
        ),
        invalid
    );
    // A nillable element, or one that blocks less, does not restrict one
    // that is not nillable or blocks more.
    assert_eq!(
        restriction(
            r##"<xs:sequence><xs:element name="a"/></xs:sequence>"##,
            r##"<xs:sequence><xs:element name="a" nillable="true"/></xs:sequence>"##
        ),
        invalid
    );
    assert_eq!(
        restriction(
            r##"<xs:sequence><xs:element name="a" block="#all"/></xs:sequence>"##,
            r##"<xs:sequence><xs:element name="a" block="extension"/></xs:sequence>"##
        ),
        invalid
    );
}

#[test]
fn identity_constraints_are_read() {
    let xs = |body: &str| {
        format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:t" xmlns:t="urn:t" elementFormDefault="qualified">{body}</xs:schema>"#
        )
    };
    let schema = load(&[&xs(r###"
        <xs:element name="root">
          <xs:complexType><xs:sequence><xs:element name="a" maxOccurs="unbounded"/></xs:sequence></xs:complexType>
          <xs:key name="k">
            <xs:selector xpath=".//t:a | t:b" />
            <xs:field xpath="@id"/>
            <xs:field xpath="child::t:c/attribute::x"/>
          </xs:key>
          <xs:keyref name="r" refer="t:k">
            <xs:selector xpath="t:*"/>
            <xs:field xpath="ref" xpathDefaultNamespace="##targetNamespace"/>
            <xs:field xpath="."/>
          </xs:keyref>
        </xs:element>"###)])
    .unwrap();
    let root = schema.element_decl(schema.element("urn:t", "root").unwrap());
    let [k, r] = root.identity_constraints[..] else {
        panic!("two constraints expected")
    };
    let k = schema.identity_constraint(k);
    assert_eq!(k.category, xsd::Category::Key);
    assert_eq!(k.selector.len(), 2);
    assert!(k.selector[0].descendants);
    assert_eq!(k.fields.len(), 2);
    assert_eq!(
        k.fields[1][0].attribute,
        Some(xsd::NameTest::Name(("".into(), "x".into())))
    );
    let r = schema.identity_constraint(r);
    assert!(matches!(r.category, xsd::Category::KeyRef(_)));
    // An unprefixed element name is in the xpathDefaultNamespace.
    assert_eq!(
        r.fields[0][0].steps,
        [xsd::Step::Child(xsd::NameTest::Name((
            "urn:t".into(),
            "ref".into()
        )))]
    );

    let cases = [
        (
            r#"<xs:element name="e"><xs:unique name="u"><xs:selector xpath="@a"/><xs:field xpath="."/></xs:unique></xs:element>"#,
            "c-selector-xpath",
        ),
        (
            r#"<xs:element name="e"><xs:unique name="u"><xs:selector xpath="a"/><xs:field xpath="../b"/></xs:unique></xs:element>"#,
            "c-fields-xpaths",
        ),
        (
            r#"<xs:element name="e"><xs:keyref name="r" refer="t:none"><xs:selector xpath="a"/><xs:field xpath="."/></xs:keyref></xs:element>"#,
            "src-resolve",
        ),
        (
            r#"<xs:element name="e">
                 <xs:key name="k"><xs:selector xpath="a"/><xs:field xpath="."/><xs:field xpath="@b"/></xs:key>
                 <xs:keyref name="r" refer="t:k"><xs:selector xpath="a"/><xs:field xpath="."/></xs:keyref>
               </xs:element>"#,
            "c-props-correct.2",
        ),
        (
            r#"<xs:element name="e">
                 <xs:unique name="u"><xs:selector xpath="a"/><xs:field xpath="."/></xs:unique>
                 <xs:unique name="u"><xs:selector xpath="b"/><xs:field xpath="."/></xs:unique>
               </xs:element>"#,
            "sch-props-correct.2",
        ),
    ];
    for (body, constraint) in cases {
        assert_eq!(
            load(&[&xs(body)]).unwrap_err().kind,
            SchemaErrorKind::Invalid(constraint),
            "{body}"
        );
    }
}

#[test]
fn substitution_groups_check_their_members() {
    let xs = |body: &str| {
        format!(r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{body}</xs:schema>"#)
    };
    // A member takes its head's type when it names none.
    load(&[&xs(
        r#"<xs:element name="m" substitutionGroup="h"/><xs:element name="h" type="xs:int"/>"#,
    )])
    .unwrap();
    let cases = [
        (
            r#"<xs:element name="h" type="xs:int"/><xs:element name="m" type="xs:string" substitutionGroup="h"/>"#,
            "e-props-correct.4",
        ),
        (
            r#"<xs:element name="h" type="xs:decimal" final="restriction"/><xs:element name="m" type="xs:int" substitutionGroup="h"/>"#,
            "e-props-correct.4",
        ),
        (
            r#"<xs:element name="a" substitutionGroup="b"/><xs:element name="b" substitutionGroup="a"/>"#,
            "e-props-correct.6",
        ),
        // An abstract member still counts for Unique Particle Attribution
        // and Element Declarations Consistent (XSD 1.1).
        (
            r#"<xs:element name="h" type="xs:string"/><xs:element name="m" abstract="true" substitutionGroup="h"/>
               <xs:complexType name="t"><xs:sequence>
                 <xs:element ref="h"/><xs:element name="m" type="xs:int"/>
               </xs:sequence></xs:complexType>"#,
            "cos-element-consistent",
        ),
        (
            r#"<xs:element name="h"/><xs:element name="m" substitutionGroup="h"/>
               <xs:complexType name="t"><xs:choice>
                 <xs:element ref="h"/><xs:element ref="m"/>
               </xs:choice></xs:complexType>"#,
            "cos-nonambig",
        ),
    ];
    for (body, constraint) in cases {
        assert_eq!(
            error(&[&xs(body)]),
            SchemaErrorKind::Invalid(constraint),
            "{body}"
        );
    }
}

#[test]
fn redefine_and_override_replace_components() {
    let base = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
         <xs:complexType name="person"><xs:sequence>
           <xs:element name="name" type="xs:string"/>
         </xs:sequence></xs:complexType>
         <xs:simpleType name="code"><xs:restriction base="xs:string"/></xs:simpleType>
         <xs:element name="who" type="person"/>
       </xs:schema>"#;
    let docs = Documents::new(vec![
        ("base.xsd", base),
        (
            "redefine.xsd",
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                 <xs:redefine schemaLocation="base.xsd">
                   <xs:complexType name="person"><xs:complexContent>
                     <xs:extension base="person"><xs:sequence>
                       <xs:element name="born" type="xs:date"/>
                     </xs:sequence></xs:extension>
                   </xs:complexContent></xs:complexType>
                 </xs:redefine>
               </xs:schema>"#,
        ),
        (
            "override.xsd",
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                 <xs:override schemaLocation="base.xsd">
                   <xs:simpleType name="code"><xs:restriction base="xs:int"/></xs:simpleType>
                 </xs:override>
               </xs:schema>"#,
        ),
        (
            "bad-redefine.xsd",
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                 <xs:redefine schemaLocation="base.xsd">
                   <xs:simpleType name="code"><xs:restriction base="xs:int"/></xs:simpleType>
                 </xs:redefine>
               </xs:schema>"#,
        ),
    ]);
    // The element of the redefined document gets the redefined type,
    // whose content extends the original's.
    let schema = docs.load("redefine.xsd").unwrap();
    let instance = |text: &str| {
        parse_tree(text.as_bytes(), ParseOptions::default())
            .unwrap()
            .root_handle()
    };
    xsd::validate(
        &schema,
        &instance("<who><name>Ada</name><born>1815-12-10</born></who>"),
    )
    .unwrap();
    assert!(xsd::validate(&schema, &instance("<who><name>Ada</name></who>")).is_err());
    // An override replaces the definition outright.
    let schema = docs.load("override.xsd").unwrap();
    let code = schema.type_named("", "code").unwrap();
    let xsd::TypeRef::Defined(id) = code else {
        panic!("{code:?}")
    };
    assert!(matches!(
        &schema.type_def(id).kind,
        xsd::TypeKind::Simple(st) if matches!(st.variety, xsd::Variety::Atomic(urdr_xdm::AtomicType::Int))
    ));
    // A redefinition must be derived from its original.
    assert_eq!(
        docs.load("bad-redefine.xsd").unwrap_err().kind,
        SchemaErrorKind::Invalid("src-redefine.5")
    );
}

/// Schema documents `s0.xsd`, `s1.xsd`, … each including the next, up to
/// `last`, made as they are asked for.
struct Chain {
    last: usize,
    parsed: std::cell::RefCell<std::collections::HashMap<usize, urdr_xdm::NodeHandle>>,
}

impl Chain {
    fn doc(&self, n: usize) -> urdr_xdm::NodeHandle {
        self.parsed
            .borrow_mut()
            .entry(n)
            .or_insert_with(|| {
                let next = if n < self.last {
                    format!(r#"<xs:include schemaLocation="s{}.xsd"/>"#, n + 1)
                } else {
                    String::new()
                };
                let text = format!(
                    r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{next}
                         <xs:element name="e{n}"/></xs:schema>"#
                );
                parse_tree(text.as_bytes(), ParseOptions::default())
                    .unwrap()
                    .root_handle()
            })
            .clone()
    }
}

impl xsd::SchemaResolver for Chain {
    fn resolve(
        &self,
        _base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<urdr_xdm::NodeHandle>, String> {
        let n = location
            .and_then(|l| l.strip_prefix('s')?.strip_suffix(".xsd")?.parse().ok())
            .filter(|n| *n <= self.last);
        Ok(n.map(|n| self.doc(n)))
    }
}

#[test]
fn a_long_chain_of_includes_stops_at_the_limit() {
    // On a small stack, so that recursion without a limit would overflow
    // it rather than pass.
    let run = |last: usize| {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || {
                let chain = Chain {
                    last,
                    parsed: std::cell::RefCell::default(),
                };
                xsd::load_with(&[chain.doc(0)], &chain).map(|s| s.element("", "e0").is_some())
            })
            .unwrap()
            .join()
            .unwrap()
    };
    assert_eq!(run(xsd::MAX_DEPTH - 1), Ok(true));
    let e = run(100_000).unwrap_err();
    assert!(e.to_string().contains("more than 64"), "{e}");
}

/// Finds `w1.xsd`, `w2.xsd` and so on, each declaring one element.
struct Fan;

impl xsd::SchemaResolver for Fan {
    fn resolve(
        &self,
        _base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<urdr_xdm::NodeHandle>, String> {
        let Some(n) = location.and_then(|l| l.strip_prefix('w')?.strip_suffix(".xsd")) else {
            return Ok(None);
        };
        let text = format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="w{n}"/></xs:schema>"#
        );
        Ok(Some(
            parse_tree(text.as_bytes(), ParseOptions::default())
                .unwrap()
                .root_handle(),
        ))
    }
}

#[test]
fn too_many_schema_documents_are_refused() {
    let main = |n: usize| {
        let includes: String = (1..=n)
            .map(|i| format!(r#"<xs:include schemaLocation="w{i}.xsd"/>"#))
            .collect();
        let text = format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">{includes}</xs:schema>"#
        );
        parse_tree(text.as_bytes(), ParseOptions::default())
            .unwrap()
            .root_handle()
    };
    let n = xsd::MAX_DOCUMENTS - 1;
    let schema = xsd::load_with(&[main(n)], &Fan).unwrap();
    assert!(schema.element("", &format!("w{n}")).is_some());
    let e = xsd::load_with(&[main(n + 1)], &Fan).unwrap_err();
    assert!(e.to_string().contains("more than 1024"), "{e}");
}

/// The TEI's `tei_all.xsd` in miniature, with the shape of the real
/// schema's imports: the TEI namespace imports the TEI examples namespace
/// (`teix.xsd`), which imports the TEI namespace back, and both import
/// the XML namespace (`xml.xsd`).
const TEI_ALL: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    elementFormDefault="qualified" targetNamespace="http://www.tei-c.org/ns/1.0"
    xmlns:tei="http://www.tei-c.org/ns/1.0" xmlns:teix="http://www.tei-c.org/ns/Examples"
    xmlns:xml="http://www.w3.org/XML/1998/namespace">
  <xs:import namespace="http://www.tei-c.org/ns/Examples" schemaLocation="teix.xsd"/>
  <xs:import namespace="http://www.w3.org/XML/1998/namespace" schemaLocation="xml.xsd"/>
  <xs:element name="TEI">
    <xs:complexType>
      <xs:sequence>
        <xs:element ref="tei:p" maxOccurs="unbounded"/>
        <xs:element ref="teix:egXML" minOccurs="0"/>
      </xs:sequence>
      <xs:attribute ref="xml:id"/>
    </xs:complexType>
  </xs:element>
  <xs:element name="p" type="xs:string"/>
</xs:schema>"#;

const TEIX: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    elementFormDefault="qualified" targetNamespace="http://www.tei-c.org/ns/Examples"
    xmlns:tei="http://www.tei-c.org/ns/1.0" xmlns:xml="http://www.w3.org/XML/1998/namespace">
  <xs:import namespace="http://www.tei-c.org/ns/1.0" schemaLocation="tei_all.xsd"/>
  <xs:import namespace="http://www.w3.org/XML/1998/namespace" schemaLocation="xml.xsd"/>
  <xs:element name="egXML">
    <xs:complexType>
      <xs:sequence><xs:element ref="tei:p" minOccurs="0"/></xs:sequence>
      <xs:attribute ref="xml:lang"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

const TEI_XML: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="http://www.w3.org/XML/1998/namespace">
  <xs:attribute name="id" type="xs:ID"/>
  <xs:attribute name="lang" type="xs:language"/>
</xs:schema>"#;

/// Parses a document again each time it is named, as a resolver that
/// keeps nothing does (the browser's and the editor's), so that each
/// reading is a new tree with the document's URI as its base.
struct Reparse {
    reads: std::cell::Cell<usize>,
}

impl xsd::SchemaResolver for Reparse {
    fn resolve(
        &self,
        _base: Option<&str>,
        location: Option<&str>,
        _namespace: Option<&str>,
    ) -> Result<Option<urdr_xdm::NodeHandle>, String> {
        let text = match location {
            Some("tei_all.xsd") => TEI_ALL,
            Some("teix.xsd") => TEIX,
            Some("xml.xsd") => TEI_XML,
            _ => return Ok(None),
        };
        self.reads.set(self.reads.get() + 1);
        Ok(Some(reparse(location.unwrap(), text)))
    }
}

fn reparse(name: &str, text: &str) -> urdr_xdm::NodeHandle {
    let uri = format!("file:///tei/{name}");
    let options = ParseOptions {
        base_uri: Some(&uri),
        ..ParseOptions::default()
    };
    parse_tree(text.as_bytes(), options).unwrap().root_handle()
}

#[test]
fn an_import_cycle_is_read_once_when_each_reading_is_a_new_tree() {
    let resolver = Reparse {
        reads: std::cell::Cell::new(0),
    };
    let schema = xsd::load_with(&[reparse("tei_all.xsd", TEI_ALL)], &resolver).unwrap();
    let tei = "http://www.tei-c.org/ns/1.0";
    assert!(schema.element(tei, "TEI").is_some());
    assert!(
        schema
            .element("http://www.tei-c.org/ns/Examples", "egXML")
            .is_some()
    );
    // teix.xsd, xml.xsd, tei_all.xsd again from teix.xsd, xml.xsd again:
    // each named once more is recognised by its URI and not followed.
    assert_eq!(resolver.reads.get(), 4);
}
