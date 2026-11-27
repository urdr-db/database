//! SA-03: validating documents and the typed tree validation gives.
#![allow(clippy::unwrap_used, clippy::panic)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use urdr_xdm::{AtomicType, NodeHandle, NodeKind, Payload, TypeAnnotation};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd::{self, Schema, ValidationErrorKind};

fn doc(text: &str) -> NodeHandle {
    parse_tree(text.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

fn schema(text: &str) -> Schema {
    xsd::load(&[doc(text)]).unwrap()
}

fn element(parent: &NodeHandle, local: &str) -> NodeHandle {
    parent
        .children()
        .find(|c| c.kind() == NodeKind::Element && c.name().unwrap().local_name() == local)
        .unwrap_or_else(|| panic!("no {local}"))
}

fn attribute(parent: &NodeHandle, local: &str) -> NodeHandle {
    parent
        .attributes()
        .find(|c| c.name().unwrap().local_name() == local)
        .unwrap_or_else(|| panic!("no @{local}"))
}

const SCHEMA: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:t" xmlns:t="urn:t"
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
        <xs:element name="qname" type="xs:QName"/>
        <xs:element name="id" type="xs:ID" minOccurs="0" maxOccurs="unbounded"/>
        <xs:element name="idrefs" type="xs:IDREFS" minOccurs="0"/>
        <xs:element name="any" minOccurs="0" nillable="true"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

fn instance(body: &str) -> String {
    format!(
        r#"<t:root xmlns:t="urn:t" xmlns:p="urn:p" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">{body}</t:root>"#
    )
}

const VALID: &str = r#"
  <t:date>2000-01-01+05:00</t:date>
  <t:decimal t:attr=" 1.50 ">12.5</t:decimal>
  <t:qname>p:local</t:qname>
  <t:id>a</t:id>
  <t:id>b</t:id>
  <t:idrefs>a b</t:idrefs>
  <t:any xsi:nil="true"/>
"#;

#[test]
fn validation_gives_a_typed_tree() {
    let schema = schema(SCHEMA);
    let input = doc(&instance(VALID));
    let typed = xsd::validate(&schema, &input).unwrap();
    assert_ne!(typed, input, "validation makes new nodes");
    assert_eq!(typed.kind(), NodeKind::Document);
    assert_eq!(typed.type_annotation(), None);

    let root = element(&typed, "root");
    let annotation = root.type_annotation().unwrap();
    assert!(matches!(annotation, TypeAnnotation::Schema(_)));
    assert_eq!(annotation.name(), None, "the root's type is anonymous");
    assert_eq!(root.typed_value(), None, "element-only content has none");
    assert_eq!(root.nilled(), Some(false));

    let date = element(&root, "date");
    assert_eq!(
        date.type_annotation(),
        Some(TypeAnnotation::Atomic(AtomicType::Date))
    );
    let values = date.typed_value().unwrap();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].type_annotation(), AtomicType::Date);
    assert_eq!(urdr_xsd_types::to_string(&values[0]), "2000-01-01+05:00");

    // Simple content, and an attribute of its own type.
    let decimal = element(&root, "decimal");
    let values = decimal.typed_value().unwrap();
    assert_eq!(values[0].type_annotation(), AtomicType::Decimal);
    let attr = attribute(&decimal, "attr");
    assert_eq!(
        attr.type_annotation(),
        Some(TypeAnnotation::Atomic(AtomicType::Decimal))
    );
    let values = attr.typed_value().unwrap();
    assert_eq!(urdr_xsd_types::to_string(&values[0]), "1.5");

    // QNames resolve against the element's namespaces.
    let qname = element(&root, "qname").typed_value().unwrap();
    let Payload::QName(q) = qname[0].payload() else {
        panic!("not a QName")
    };
    assert_eq!(q.namespace(), Some("urn:p"));
    assert_eq!(q.local_name(), "local");

    // IDs and IDREFS.
    let id = element(&root, "id");
    assert!(id.is_id());
    assert!(!id.is_idrefs());
    let idrefs = element(&root, "idrefs");
    assert!(idrefs.is_idrefs());
    assert_eq!(idrefs.typed_value().unwrap().len(), 2);
    assert_eq!(
        idrefs
            .type_annotation()
            .unwrap()
            .name()
            .unwrap()
            .local_name(),
        "IDREFS"
    );

    // A nilled element of xs:anyType.
    let any = element(&root, "any");
    assert_eq!(any.nilled(), Some(true));
    assert_eq!(any.typed_value(), Some(Vec::new()));
    assert_eq!(any.type_annotation(), Some(TypeAnnotation::AnyType));

    // Text keeps xs:untypedAtomic.
    let text = date.children().next().unwrap();
    assert_eq!(
        text.type_annotation(),
        Some(TypeAnnotation::Atomic(AtomicType::UntypedAtomic))
    );
}

#[test]
fn the_qt3_atomic_document_is_valid() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/qt3/docs");
    let (Ok(xsd), Ok(xml)) = (
        std::fs::read_to_string(dir.join("atomic.xsd")),
        std::fs::read_to_string(dir.join("atomic.xml")),
    ) else {
        eprintln!("SKIPPED: QT3 test data not found in {}", dir.display());
        return;
    };
    let schema = schema(&xsd);
    let typed = xsd::validate(&schema, &doc(&xml)).unwrap();
    let root = element(&typed, "root");
    for (local, ty) in [
        ("duration", AtomicType::Duration),
        ("gMonthDay", AtomicType::GMonthDay),
        ("hexBinary", AtomicType::HexBinary),
        ("unsignedByte", AtomicType::UnsignedByte),
        ("NCName", AtomicType::NcName),
    ] {
        let values = element(&root, local).typed_value().unwrap();
        assert_eq!(values[0].type_annotation(), ty, "{local}");
    }
    assert!(element(&root, "id1").is_id());
    let idrefs = element(&root, "idrefs");
    assert!(idrefs.is_idrefs());
    assert!(attribute(&idrefs, "attr").is_idrefs());
}

fn errors(body: &str) -> Vec<ValidationErrorKind> {
    let schema = schema(SCHEMA);
    match xsd::validate(&schema, &doc(&instance(body))) {
        Ok(_) => Vec::new(),
        Err(es) => es.into_iter().map(|e| e.kind).collect(),
    }
}

#[test]
fn invalid_documents_name_the_broken_constraint() {
    let head =
        r#"<t:date>2000-01-01</t:date><t:decimal t:attr="1">1</t:decimal><t:qname>a</t:qname>"#;
    let cases = [
        (
            r#"<t:date>yesterday</t:date><t:decimal t:attr="1">1</t:decimal><t:qname>a</t:qname>"#.to_owned(),
            "cvc-datatype-valid.1",
        ),
        (
            r#"<t:date>2000-01-01</t:date><t:decimal>1</t:decimal><t:qname>a</t:qname>"#.to_owned(),
            "cvc-complex-type.4",
        ),
        (
            r#"<t:date>2000-01-01</t:date><t:decimal t:attr="1" t:other="2">1</t:decimal><t:qname>a</t:qname>"#.to_owned(),
            "cvc-complex-type.3.2.2",
        ),
        (format!("{head}<t:qname>b</t:qname>"), "cvc-complex-type.2.4"),
        (
            r#"<t:date>2000-01-01</t:date><t:decimal t:attr="1">1</t:decimal>"#.to_owned(),
            "cvc-complex-type.2.4",
        ),
        (format!("text{head}"), "cvc-complex-type.2.3"),
        (format!("{head}<t:idrefs>nowhere</t:idrefs>"), "cvc-id.1"),
        (
            r#"<t:date xsi:nil="true"/><t:decimal t:attr="1">1</t:decimal><t:qname>a</t:qname>"#.to_owned(),
            "cvc-elt.3.1",
        ),
        (format!("{head}<t:any xsi:nil='true'>x</t:any>"), "cvc-elt.3.2.1"),
    ];
    for (body, constraint) in cases {
        let found = errors(&body);
        assert!(
            found.contains(&ValidationErrorKind::Invalid(constraint)),
            "{body}: {found:?}"
        );
    }
    assert_eq!(errors(head), Vec::new());
}

#[test]
fn a_misfit_child_does_not_hide_the_problems_of_its_siblings() {
    // Elements declared globally and referenced, as many editions write
    // their schemas.
    let s = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="form">
    <xs:complexType>
      <xs:choice maxOccurs="unbounded">
        <xs:element ref="lemma"/>
        <xs:element name="note" type="xs:string"/>
      </xs:choice>
    </xs:complexType>
  </xs:element>
  <xs:element name="lemma">
    <xs:complexType mixed="true">
      <xs:attribute name="ant" type="xs:integer"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#,
    );
    let problems = |text: &str| -> Vec<(&'static str, String)> {
        xsd::validate(&s, &doc(text))
            .unwrap_err()
            .into_iter()
            .map(|e| match e.kind {
                ValidationErrorKind::Invalid(c) => (c, e.path),
                k => panic!("{k:?}"),
            })
            .collect()
    };
    // Before the misfit (by its local declaration too), in it, and after
    // it: every problem in one check.
    assert_eq!(
        problems(
            r#"<form><lemma ant="x">a</lemma><note><b/></note><bogus><lemma ant="y"/></bogus><lemma ant="z">b</lemma></form>"#
        ),
        [
            ("cvc-complex-type.2.4", "/form[1]/bogus[1]".to_owned()),
            ("cvc-datatype-valid.1", "/form[1]/lemma[1]/@ant".to_owned()),
            ("cvc-type.3.1.2", "/form[1]/note[1]/b[1]".to_owned()),
            (
                "cvc-datatype-valid.1",
                "/form[1]/bogus[1]/lemma[1]/@ant".to_owned()
            ),
            ("cvc-datatype-valid.1", "/form[1]/lemma[2]/@ant".to_owned()),
        ]
    );
    // Content that ends too soon still checks what is there.
    let s2 = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="entry">
    <xs:complexType>
      <xs:sequence><xs:element ref="num"/><xs:element ref="num"/></xs:sequence>
    </xs:complexType>
  </xs:element>
  <xs:element name="num" type="xs:integer"/>
</xs:schema>"#,
    );
    let found: Vec<_> = xsd::validate(&s2, &doc("<entry><num>one</num></entry>"))
        .unwrap_err()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert_eq!(
        found,
        [
            ValidationErrorKind::Invalid("cvc-complex-type.2.4"),
            ValidationErrorKind::Invalid("cvc-datatype-valid.1"),
        ]
    );
}

#[test]
fn an_id_may_repeat_on_one_element_but_not_on_two() {
    // XSD 1.1: an ID belongs to the element whose attributes or children
    // hold it, so two t:id children of one t:root bind one element.
    let head =
        r#"<t:date>2000-01-01</t:date><t:decimal t:attr="1">1</t:decimal><t:qname>a</t:qname>"#;
    assert_eq!(
        errors(&format!("{head}<t:id>a</t:id><t:id>a</t:id>")),
        Vec::new()
    );

    let schema = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="list">
               <xs:complexType>
                 <xs:sequence>
                   <xs:element name="item" maxOccurs="unbounded">
                     <xs:complexType>
                       <xs:attribute name="id" type="xs:ID"/>
                       <xs:attribute name="other" type="xs:ID"/>
                     </xs:complexType>
                   </xs:element>
                 </xs:sequence>
               </xs:complexType>
             </xs:element>
           </xs:schema>"#,
    );
    let ok = doc(r#"<list><item id="a" other="a"/><item id="b"/></list>"#);
    let typed = xsd::validate(&schema, &ok).unwrap();
    let item = element(&element(&typed, "list"), "item");
    assert!(attribute(&item, "id").is_id());
    let twice = doc(r#"<list><item id="a"/><item id="a"/></list>"#);
    let kinds: Vec<_> = xsd::validate(&schema, &twice)
        .unwrap_err()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert_eq!(kinds, vec![ValidationErrorKind::Invalid("cvc-id.2")]);
}

#[test]
fn xsi_type_must_name_a_type_derived_from_the_declared_one() {
    let ok = r#"<t:date xsi:type="xs:date" xmlns:xs="http://www.w3.org/2001/XMLSchema">2000-01-01</t:date><t:decimal t:attr="1">1</t:decimal><t:qname>a</t:qname>"#;
    assert!(errors(ok).is_empty(), "{:?}", errors(ok));
    let unknown = r#"<t:date xsi:type="t:nothing">2000-01-01</t:date><t:decimal t:attr="1">1</t:decimal><t:qname>a</t:qname>"#;
    assert_eq!(
        errors(unknown),
        vec![ValidationErrorKind::Invalid("cvc-elt.4.2")]
    );
    let unrelated = r#"<t:date xsi:type="xs:int" xmlns:xs="http://www.w3.org/2001/XMLSchema">1</t:date><t:decimal t:attr="1">1</t:decimal><t:qname>a</t:qname>"#;
    assert_eq!(
        errors(unrelated),
        vec![ValidationErrorKind::Invalid("cvc-elt.4.3")]
    );
}

const SUBSTITUTION: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="list">
    <xs:complexType>
      <xs:sequence>
        <xs:element ref="item" maxOccurs="unbounded"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
  <xs:element name="item" type="xs:decimal" abstract="true"/>
  <xs:element name="count" type="xs:integer" substitutionGroup="item"/>
  <xs:element name="price" substitutionGroup="item"/>
  <xs:element name="limited" type="limitedType"/>
  <xs:complexType name="base">
    <xs:sequence><xs:element name="a" minOccurs="0"/></xs:sequence>
  </xs:complexType>
  <xs:complexType name="limitedType" block="extension">
    <xs:complexContent><xs:extension base="base"/></xs:complexContent>
  </xs:complexType>
  <xs:complexType name="extended">
    <xs:complexContent>
      <xs:extension base="limitedType">
        <xs:sequence><xs:element name="b"/></xs:sequence>
      </xs:extension>
    </xs:complexContent>
  </xs:complexType>
</xs:schema>"#;

#[test]
fn members_of_a_substitution_group_stand_in_for_their_head() {
    let schema = schema(SUBSTITUTION);
    let input = doc("<list><count>3</count><price>2.50</price></list>");
    let typed = xsd::validate(&schema, &input).unwrap();
    let list = element(&typed, "list");
    let count = element(&list, "count");
    assert_eq!(
        count.type_annotation(),
        Some(TypeAnnotation::Atomic(AtomicType::Integer))
    );
    // A member without a type of its own has its head's.
    let price = element(&list, "price");
    assert_eq!(
        price.type_annotation(),
        Some(TypeAnnotation::Atomic(AtomicType::Decimal))
    );
    // The head is abstract: it cannot appear itself.
    let kinds = |text: &str| -> Vec<_> {
        xsd::validate(&schema, &doc(text))
            .unwrap_err()
            .into_iter()
            .map(|e| e.kind)
            .collect()
    };
    assert_eq!(
        kinds("<list><item>1</item></list>"),
        vec![ValidationErrorKind::Invalid("cvc-complex-type.2.4")]
    );
    assert_eq!(
        kinds("<item>1</item>"),
        vec![ValidationErrorKind::Invalid("cvc-elt.2")]
    );
}

#[test]
fn a_type_blocks_the_derivations_it_names() {
    let schema = schema(SUBSTITUTION);
    let kinds: Vec<_> = xsd::validate(
        &schema,
        &doc(r#"<limited xsi:type="extended" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><b/></limited>"#),
    )
    .unwrap_err()
    .into_iter()
    .map(|e| e.kind)
    .collect();
    assert_eq!(kinds, vec![ValidationErrorKind::Invalid("cvc-elt.4.3")]);
}

#[test]
fn long_repetitions_validate_in_linear_time() {
    let schema = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="list">
               <xs:complexType>
                 <xs:sequence maxOccurs="unbounded">
                   <xs:choice minOccurs="0" maxOccurs="unbounded">
                     <xs:element name="a" minOccurs="0" maxOccurs="unbounded"/>
                     <xs:element name="b" minOccurs="0"/>
                   </xs:choice>
                 </xs:sequence>
               </xs:complexType>
             </xs:element>
           </xs:schema>"#,
    );
    let body = "<a/><b/>".repeat(20_000);
    let start = std::time::Instant::now();
    xsd::validate(&schema, &doc(&format!("<list>{body}</list>"))).unwrap();
    assert!(start.elapsed().as_secs() < 10, "took {:?}", start.elapsed());
}

const SIMPLE: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="code">
    <xs:restriction base="xs:token">
      <xs:pattern value="[A-Z]{2}\d"/>
      <xs:maxLength value="3"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="size">
    <xs:restriction base="xs:decimal">
      <xs:minExclusive value="0"/>
      <xs:maxInclusive value="99.5"/>
      <xs:fractionDigits value="1"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="colour">
    <xs:restriction base="xs:string">
      <xs:enumeration value="red"/>
      <xs:enumeration value="green"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="sizes">
    <xs:restriction>
      <xs:simpleType><xs:list itemType="size"/></xs:simpleType>
      <xs:maxLength value="2"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="sizeOrColour">
    <xs:union memberTypes="size colour"/>
  </xs:simpleType>
  <xs:element name="item">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="code" type="code"/>
        <xs:element name="sizes" type="sizes"/>
        <xs:element name="pick" type="sizeOrColour"/>
      </xs:sequence>
      <xs:attribute name="colour" type="colour"/>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

fn simple_errors(body: &str) -> Vec<ValidationErrorKind> {
    match xsd::validate(&schema(SIMPLE), &doc(body)) {
        Ok(_) => Vec::new(),
        Err(es) => es.into_iter().map(|e| e.kind).collect(),
    }
}

#[test]
fn user_defined_simple_types_check_their_facets() {
    let typed = xsd::validate(
        &schema(SIMPLE),
        &doc(
            r#"<item colour="red"><code> AB1 </code><sizes>1.5 2</sizes><pick>green</pick></item>"#,
        ),
    )
    .unwrap();
    let item = element(&typed, "item");
    let code = element(&item, "code");
    let annotation = code.type_annotation().unwrap();
    assert_eq!(annotation.name().unwrap().local_name(), "code");
    let values = code.typed_value().unwrap();
    // Values link to their schema-defined type, and keep their nearest
    // built-in type.
    assert_eq!(values[0].type_annotation(), AtomicType::Token);
    assert_eq!(values[0].annotation(), annotation);
    assert!(
        values[0]
            .annotation()
            .derives_from(&TypeAnnotation::Atomic(AtomicType::Token))
    );
    assert_eq!(urdr_xsd_types::to_string(&values[0]), "AB1");
    let sizes = element(&item, "sizes").typed_value().unwrap();
    assert_eq!(sizes.len(), 2);
    assert_eq!(sizes[0].type_annotation(), AtomicType::Decimal);
    let pick = element(&item, "pick").typed_value().unwrap();
    assert_eq!(
        pick[0].type_annotation(),
        AtomicType::String,
        "the union's second member"
    );
    let colour = pick[0].schema_type().unwrap().get().unwrap();
    assert_eq!(colour.name().unwrap().local_name(), "colour");
    // A list gives values of its item type.
    assert_eq!(sizes[0].annotation().name().unwrap().local_name(), "size");

    let cases = [
        (
            "<code>AB12</code><sizes>1</sizes><pick>1</pick>",
            "cvc-pattern-valid",
        ),
        (
            "<code>ab1</code><sizes>1</sizes><pick>1</pick>",
            "cvc-pattern-valid",
        ),
        (
            "<code>AB1</code><sizes>0</sizes><pick>1</pick>",
            "cvc-minExclusive-valid",
        ),
        (
            "<code>AB1</code><sizes>100</sizes><pick>1</pick>",
            "cvc-maxInclusive-valid",
        ),
        (
            "<code>AB1</code><sizes>1.25</sizes><pick>1</pick>",
            "cvc-fractionDigits-valid",
        ),
        (
            "<code>AB1</code><sizes>1 2 3</sizes><pick>1</pick>",
            "cvc-maxLength-valid",
        ),
        (
            "<code>AB1</code><sizes>1</sizes><pick>blue</pick>",
            "cvc-datatype-valid.1.2.3",
        ),
    ];
    for (body, constraint) in cases {
        let found = simple_errors(&format!("<item>{body}</item>"));
        assert!(
            found.contains(&ValidationErrorKind::Invalid(constraint)),
            "{body}: {found:?}"
        );
    }
    let found = simple_errors(
        r#"<item colour="blue"><code>AB1</code><sizes>1</sizes><pick>1</pick></item>"#,
    );
    assert_eq!(
        found,
        vec![ValidationErrorKind::Invalid("cvc-enumeration-valid")]
    );
}

#[test]
fn named_groups_validate_like_their_content() {
    let schema = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:group name="pair"><xs:sequence>
               <xs:element name="k"/><xs:element name="v" type="xs:int"/>
             </xs:sequence></xs:group>
             <xs:attributeGroup name="common"><xs:attribute name="id" type="xs:ID" use="required"/></xs:attributeGroup>
             <xs:element name="map">
               <xs:complexType>
                 <xs:group ref="pair" maxOccurs="unbounded"/>
                 <xs:attributeGroup ref="common"/>
               </xs:complexType>
             </xs:element>
           </xs:schema>"#,
    );
    let check = |text: &str| xsd::validate(&schema, &doc(text)).is_ok();
    assert!(check(r#"<map id="m"><k/><v>1</v><k/><v>2</v></map>"#));
    assert!(!check(r#"<map id="m"><k/><v>x</v></map>"#), "v is an int");
    assert!(
        !check(r#"<map id="m"><k/><k/></map>"#),
        "pairs stay in order"
    );
    assert!(!check(r#"<map><k/><v>1</v></map>"#), "id is required");
}

#[test]
fn wildcards_check_what_they_match_as_they_say() {
    let schema = schema(
        r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="n" type="xs:int"/>
             <xs:attribute name="at" type="xs:int"/>
             <xs:element name="root">
               <xs:complexType>
                 <xs:sequence>
                   <xs:element name="n" type="xs:integer" minOccurs="0"/>
                   <xs:any namespace="##local" processContents="strict" minOccurs="0"/>
                   <xs:any namespace="urn:lax" processContents="lax" minOccurs="0"/>
                   <xs:any namespace="urn:skip" processContents="skip" minOccurs="0"/>
                 </xs:sequence>
                 <xs:anyAttribute processContents="lax"/>
               </xs:complexType>
             </xs:element>
           </xs:schema>"###,
    );
    let check = |body: &str| {
        let text = format!(r###"<root xmlns:l="urn:lax" xmlns:s="urn:skip">{body}</root>"###);
        xsd::validate(&schema, &doc(&text)).is_ok()
    };
    // The element particle n comes first; a second n goes to the strict
    // wildcard, against its global declaration (an xs:int, derived from
    // the particle's xs:integer).
    assert!(check("<n>1</n><n>2</n>"));
    assert!(!check("<n>1</n><n>x</n>"), "the global n is an int");
    assert!(!check("<n>1</n><m/>"), "strict: m has no declaration");
    assert!(check("<l:x><anything/></l:x><s:y>whatever</s:y>"));
    assert!(!check("<s:y/><l:x/>"), "the wildcards stay in order");
    assert!(!check(r###"<n at="1">1</n>"###), "n has no attributes");
    let typed = xsd::validate(
        &schema,
        &doc(r###"<root xmlns:s="urn:skip" at="5" free="x"><s:y><z/></s:y></root>"###),
    )
    .unwrap();
    let root = element(&typed, "root");
    assert_eq!(
        attribute(&root, "at").type_annotation(),
        Some(TypeAnnotation::Atomic(AtomicType::Int)),
        "a lax wildcard validates an attribute with a global declaration"
    );
    assert!(
        xsd::validate(&schema, &doc(r###"<root at="x"/>"###)).is_err(),
        "the global at is an int"
    );
    let skipped = element(&element(&root, "y"), "z");
    assert_eq!(skipped.type_annotation(), Some(TypeAnnotation::AnyType));
}

#[test]
fn defaults_fill_in_and_fixed_values_must_match() {
    let schema = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="root">
               <xs:complexType>
                 <xs:sequence>
                   <xs:element name="n" type="xs:int" default="7" minOccurs="0"/>
                   <xs:element name="f" type="xs:decimal" fixed="1.5" minOccurs="0"/>
                 </xs:sequence>
                 <xs:attribute name="escaped" type="xs:boolean" default="false"/>
                 <xs:attribute name="v" type="xs:int" fixed="3"/>
               </xs:complexType>
             </xs:element>
           </xs:schema>"#,
    );
    let typed = xsd::validate(&schema, &doc(r#"<root><n/><f>1.50</f></root>"#)).unwrap();
    let typed = element(&typed, "root");
    // The absent attributes are added, after the element's own, with
    // their types.
    let names: Vec<String> = typed
        .attributes()
        .map(|a| a.name().unwrap().local_name().to_owned())
        .collect();
    assert_eq!(names, ["escaped", "v"]);
    let escaped = attribute(&typed, "escaped");
    assert_eq!(escaped.string_value(), "false");
    assert_eq!(
        escaped.type_annotation(),
        Some(TypeAnnotation::Atomic(AtomicType::Boolean))
    );
    assert_eq!(escaped.parent().unwrap(), typed);
    let n = element(&typed, "n");
    assert!(escaped < n, "added attributes come before the children");
    assert_eq!(
        n.typed_value().unwrap()[0].type_annotation(),
        AtomicType::Int,
        "an empty element takes its default"
    );

    let check = |text: &str| xsd::validate(&schema, &doc(text)).is_ok();
    assert!(check(r#"<root v="03"/>"#), "03 equals 3");
    assert!(!check(r#"<root v="4"/>"#));
    assert!(!check(r#"<root><f>2</f></root>"#));
}

#[test]
fn a_default_in_a_namespace_brings_its_binding() {
    let schema = xsd::load(&[
        doc(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" xmlns:p="urn:p">
                 <xs:import namespace="urn:p"/>
                 <xs:element name="doc">
                   <xs:complexType><xs:sequence>
                     <xs:element name="e" maxOccurs="unbounded">
                       <xs:complexType>
                         <xs:sequence><xs:element name="c" minOccurs="0"/></xs:sequence>
                         <xs:attribute ref="p:foo" default="fred"/>
                       </xs:complexType>
                     </xs:element>
                   </xs:sequence></xs:complexType>
                 </xs:element>
               </xs:schema>"#,
        ),
        doc(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:p">
                 <xs:attribute name="foo" type="xs:string"/>
               </xs:schema>"#,
        ),
    ])
    .unwrap();
    let typed = xsd::validate(
        &schema,
        &doc(r#"<doc><e><c/></e><e xmlns:ns0="urn:other"/><e xmlns:q="urn:p"/></doc>"#),
    )
    .unwrap();
    let es: Vec<NodeHandle> = element(&typed, "doc")
        .children()
        .filter(|c| c.kind() == NodeKind::Element)
        .collect();
    let prefix = |e: &NodeHandle| {
        let name = attribute(e, "foo").name().unwrap();
        assert_eq!(name.namespace(), Some("urn:p"));
        name.prefix().unwrap().to_owned()
    };
    let bound = |e: &NodeHandle, prefix: &str| {
        e.tree()
            .in_scope_namespaces(e.key())
            .into_iter()
            .find(|(p, _)| &**p == prefix)
            .map(|(_, uri)| uri.to_string())
    };
    // No prefix for the namespace: the element gets one with the
    // attribute (XSD 1.1, namespace fixup), and its children inherit it.
    assert_eq!(prefix(&es[0]), "ns0");
    assert_eq!(bound(&es[0], "ns0").as_deref(), Some("urn:p"));
    assert_eq!(
        bound(&element(&es[0], "c"), "ns0").as_deref(),
        Some("urn:p")
    );
    // A prefix the element uses for another namespace is not taken.
    assert_eq!(prefix(&es[1]), "ns1");
    assert_eq!(bound(&es[1], "ns0").as_deref(), Some("urn:other"));
    assert_eq!(bound(&es[1], "ns1").as_deref(), Some("urn:p"));
    // A prefix the element has for the namespace is used as it is.
    assert_eq!(prefix(&es[2]), "q");
    assert_eq!(bound(&es[2], "ns0"), None);
}

#[test]
fn derived_complex_types_validate_their_whole_content() {
    let schema = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:complexType name="person">
               <xs:sequence><xs:element name="name" type="xs:string"/></xs:sequence>
               <xs:attribute name="id" type="xs:int" use="required"/>
             </xs:complexType>
             <xs:complexType name="employee">
               <xs:complexContent>
                 <xs:extension base="person">
                   <xs:sequence><xs:element name="salary" type="xs:decimal"/></xs:sequence>
                   <xs:attribute name="grade" type="xs:int" default="1"/>
                 </xs:extension>
               </xs:complexContent>
             </xs:complexType>
             <xs:complexType name="price">
               <xs:simpleContent>
                 <xs:extension base="xs:decimal"><xs:attribute name="currency"/></xs:extension>
               </xs:simpleContent>
             </xs:complexType>
             <xs:complexType name="small-price">
               <xs:simpleContent>
                 <xs:restriction base="price"><xs:maxInclusive value="10"/></xs:restriction>
               </xs:simpleContent>
             </xs:complexType>
             <xs:element name="employee" type="employee"/>
             <xs:element name="small" type="small-price"/>
           </xs:schema>"#,
    );
    let check = |text: &str| xsd::validate(&schema, &doc(text)).is_ok();
    // The base's content comes first, then the extension's; the base's
    // attributes still apply.
    assert!(check(
        r#"<employee id="1"><name>A</name><salary>10</salary></employee>"#
    ));
    assert!(!check(
        r#"<employee id="1"><salary>10</salary><name>A</name></employee>"#
    ));
    assert!(!check(
        r#"<employee><name>A</name><salary>10</salary></employee>"#
    ));
    let typed = xsd::validate(
        &schema,
        &doc(r#"<employee id="1"><name>A</name><salary>10</salary></employee>"#),
    )
    .unwrap();
    let e = element(&typed, "employee");
    let Some(TypeAnnotation::Schema(t)) = e.type_annotation() else {
        panic!("a schema type expected")
    };
    assert_eq!(t.name().unwrap().local_name(), "employee");
    assert_eq!(t.base().name().unwrap().local_name(), "person");
    assert_eq!(attribute(&e, "grade").string_value(), "1");
    // A restriction's facet applies to the simple content.
    assert!(check(r#"<small currency="EUR">9.5</small>"#));
    assert!(!check(r#"<small>11</small>"#));
}

#[test]
fn identity_constraints_check_keys_and_references() {
    let schema = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="library">
               <xs:complexType>
                 <xs:sequence>
                   <xs:element name="book" minOccurs="0" maxOccurs="unbounded">
                     <xs:complexType>
                       <xs:sequence><xs:element name="isbn" type="xs:integer" minOccurs="0"/></xs:sequence>
                       <xs:attribute name="shelf" type="xs:string" default="main"/>
                     </xs:complexType>
                   </xs:element>
                   <xs:element name="loan" minOccurs="0" maxOccurs="unbounded">
                     <xs:complexType><xs:attribute name="book" type="xs:decimal"/></xs:complexType>
                   </xs:element>
                 </xs:sequence>
               </xs:complexType>
               <xs:key name="isbn">
                 <xs:selector xpath="book"/>
                 <xs:field xpath="isbn"/>
                 <xs:field xpath="@shelf"/>
               </xs:key>
               <xs:unique name="loaned">
                 <xs:selector xpath="loan"/>
                 <xs:field xpath="@book"/>
               </xs:unique>
             </xs:element>
           </xs:schema>"#,
    );
    let kinds =
        |body: &str| match xsd::validate(&schema, &doc(&format!("<library>{body}</library>"))) {
            Ok(_) => Vec::new(),
            Err(e) => e.into_iter().map(|e| e.kind).collect(),
        };
    // Values compare in their value space; a defaulted attribute counts.
    assert_eq!(
        kinds("<book><isbn>1</isbn></book><book><isbn>2</isbn></book>"),
        []
    );
    assert_eq!(
        kinds("<book><isbn>1</isbn></book><book><isbn>01</isbn></book>"),
        [ValidationErrorKind::Invalid(
            "cvc-identity-constraint.4.2.2"
        )]
    );
    assert_eq!(
        kinds(r#"<book><isbn>1</isbn></book><book shelf="other"><isbn>1</isbn></book>"#),
        []
    );
    assert_eq!(
        kinds("<book/>"),
        [ValidationErrorKind::Invalid(
            "cvc-identity-constraint.4.2.1"
        )]
    );
    // A unique constraint ignores elements without the field.
    assert_eq!(kinds(r#"<loan book="1.0"/><loan/><loan/>"#), []);
    assert_eq!(
        kinds(r#"<loan book="1.0"/><loan book="1"/>"#),
        [ValidationErrorKind::Invalid("cvc-identity-constraint.4.1")]
    );

    let refs = schema_with_keyref();
    let check = |body: &str| xsd::validate(&refs, &doc(&format!("<r>{body}</r>"))).is_ok();
    // A keyref finds the keys of elements below it, of the constraint it
    // refers to only.
    assert!(check(
        r#"<group><k id="b"/></group><ref to="b"/><group><k id="c"/></group>"#
    ));
    assert!(!check(r#"<k id="a"/><ref to="a"/>"#));
    // A key-sequence two elements below have does not count.
    assert!(!check(
        r#"<group><k id="b"/></group><group><k id="b"/></group><ref to="b"/>"#
    ));
}

fn schema_with_keyref() -> Schema {
    schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:complexType name="k"><xs:attribute name="id" type="xs:string"/></xs:complexType>
             <xs:element name="r">
               <xs:complexType>
                 <xs:choice maxOccurs="unbounded">
                   <xs:element name="k" type="k"/>
                   <xs:element name="ref"><xs:complexType><xs:attribute name="to" type="xs:string"/></xs:complexType></xs:element>
                   <xs:element name="group">
                     <xs:complexType><xs:sequence><xs:element name="k" type="k"/></xs:sequence></xs:complexType>
                     <xs:key name="inner"><xs:selector xpath="k"/><xs:field xpath="@id"/></xs:key>
                   </xs:element>
                 </xs:choice>
               </xs:complexType>
               <xs:unique name="ids"><xs:selector xpath="k"/><xs:field xpath="@id"/></xs:unique>
               <xs:keyref name="refs" refer="inner"><xs:selector xpath="ref"/><xs:field xpath="@to"/></xs:keyref>
             </xs:element>
           </xs:schema>"#,
    )
}

#[test]
fn open_content_admits_elements_its_wildcard_allows() {
    let schema = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:element name="interleave">
               <xs:complexType>
                 <xs:openContent><xs:any namespace="urn:x" processContents="skip"/></xs:openContent>
                 <xs:sequence><xs:element name="a"/><xs:element name="b"/></xs:sequence>
               </xs:complexType>
             </xs:element>
             <xs:element name="suffix">
               <xs:complexType>
                 <xs:openContent mode="suffix"><xs:any namespace="urn:x" processContents="skip"/></xs:openContent>
                 <xs:sequence><xs:element name="a"/><xs:element name="b"/></xs:sequence>
               </xs:complexType>
             </xs:element>
           </xs:schema>"#,
    );
    let ok = |text: &str| xsd::validate(&schema, &doc(text)).is_ok();
    assert!(ok(
        r#"<interleave><a/><x:e xmlns:x="urn:x"/><b/></interleave>"#
    ));
    assert!(ok(r#"<suffix><a/><b/><x:e xmlns:x="urn:x"/></suffix>"#));
    assert!(!ok(r#"<suffix><a/><x:e xmlns:x="urn:x"/><b/></suffix>"#));
    assert!(!ok(r#"<interleave><a/><e/><b/></interleave>"#));
}

#[test]
fn notation_values_name_declared_notations() {
    let schema = schema(
        r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
             <xs:notation name="jpeg" public="image/jpeg"/>
             <xs:notation name="png" system="viewer.exe"/>
             <xs:simpleType name="image">
               <xs:restriction base="xs:NOTATION">
                 <xs:enumeration value="jpeg"/>
                 <xs:enumeration value="png"/>
               </xs:restriction>
             </xs:simpleType>
             <xs:element name="picture">
               <xs:complexType><xs:attribute name="format" type="image"/></xs:complexType>
             </xs:element>
           </xs:schema>"#,
    );
    let ok = |text: &str| xsd::validate(&schema, &doc(text)).is_ok();
    assert!(ok(r#"<picture format="png"/>"#));
    assert!(!ok(r#"<picture format="gif"/>"#));
    let load = |body: &str| {
        xsd::load(&[doc(&format!(
            r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
                 <xs:notation name="jpeg" public="image/jpeg"/>{body}</xs:schema>"#
        ))])
        .map(|_| ())
        .map_err(|e| e.kind)
    };
    // An enumeration value must name a declared notation.
    assert!(
        load(
            r#"<xs:simpleType name="t"><xs:restriction base="xs:NOTATION">
                 <xs:enumeration value="gif"/></xs:restriction></xs:simpleType>"#
        )
        .is_err()
    );
    // xs:NOTATION itself cannot be the type of an attribute or element.
    assert_eq!(
        load(r#"<xs:attribute name="a" type="xs:NOTATION"/>"#),
        Err(xsd::SchemaErrorKind::Invalid(
            "enumeration-required-notation"
        ))
    );
    // A notation needs a public or a system identifier.
    assert_eq!(
        load(r#"<xs:notation name="n"/>"#),
        Err(xsd::SchemaErrorKind::Invalid("src-notation"))
    );
}

const ID_KINDS: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="ids"><xs:list itemType="xs:ID"/></xs:simpleType>
  <xs:simpleType name="id-or-int"><xs:union memberTypes="xs:ID xs:integer"/></xs:simpleType>
  <xs:simpleType name="name-or-ref"><xs:union memberTypes="xs:integer xs:IDREF"/></xs:simpleType>
  <xs:simpleType name="names-or-refs"><xs:list itemType="name-or-ref"/></xs:simpleType>
  <xs:element name="root">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="list" type="ids" maxOccurs="unbounded"/>
        <xs:element name="union" type="id-or-int" maxOccurs="unbounded"/>
        <xs:element name="refs" type="names-or-refs"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

#[test]
fn is_id_and_is_idrefs_follow_the_typed_value() {
    let s = schema(ID_KINDS);
    let root = xsd::validate(
        &s,
        &doc(
            "<root><list>a</list><list>b c</list><union>d</union><union>7</union>\
              <refs>1 a</refs></root>",
        ),
    )
    .unwrap();
    let root = element(&root, "root");
    let kids: Vec<NodeHandle> = root.children().collect();
    // A list of xs:ID is an ID only when it holds exactly one value.
    assert!(kids[0].is_id());
    assert!(!kids[1].is_id());
    // A union value is an ID only when its xs:ID member accepted it.
    assert!(kids[2].is_id());
    assert!(!kids[3].is_id());
    // One IDREF among the values makes the node an IDREFS node.
    assert!(kids[4].is_idrefs());
    assert!(!kids[4].is_id());
}

#[test]
fn xsi_attributes_are_declared_without_a_schema() {
    // The xsi: attributes are part of every schema, also the one of no
    // schema documents (XSD 1.1 §3.2.7).
    let s = xsd::builtin_schema();
    let d = doc(r#"<e xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
              xmlns:xs="http://www.w3.org/2001/XMLSchema" xsi:type="xs:ID">x</e>"#);
    let e = element(&xsd::validate(&s, &d).unwrap(), "e");
    assert!(e.is_id());
}

#[test]
fn lax_validation_knows_the_xml_attributes() {
    // The xml: attributes are built in for lax assessment, so xml:id is an
    // ID and an IDREF can point at it, without importing the namespace.
    let s = xsd::builtin_schema();
    let d = doc(r#"<a xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
              xmlns:xs="http://www.w3.org/2001/XMLSchema" xml:id="x1">
              <r xsi:type="xs:IDREF">x1</r></a>"#);
    let a = element(
        &xsd::validate_with(&s, &d, xsd::ValidationMode::Lax).unwrap(),
        "a",
    );
    assert!(attribute(&a, "id").is_id());
    // They are not global declarations of a schema.
    assert!(
        schema(ID_KINDS)
            .attribute("http://www.w3.org/XML/1998/namespace", "id")
            .is_none()
    );
}

#[test]
fn a_location_hint_for_a_namespace_the_schema_has_is_not_needed() {
    let s = schema(
        r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:t">
             <xs:element name="root">
               <xs:complexType><xs:sequence>
                 <xs:any namespace="##other" processContents="lax" minOccurs="0"/>
               </xs:sequence></xs:complexType>
             </xs:element>
           </xs:schema>"###,
    );
    let instance = |hint: &str| {
        doc(&format!(
            r#"<t:root xmlns:t="urn:t" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
                 xsi:schemaLocation="{hint}"><o xmlns="urn:o"/></t:root>"#
        ))
    };
    // The schema has `urn:t` already: the element the wildcard matches
    // has no declaration, and no hinted schema could give it one.
    assert!(xsd::validate(&s, &instance("urn:t t.xsd")).is_ok());
    // A schema for `urn:o` might declare it, and hints are not followed.
    let errors = xsd::validate(&s, &instance("urn:t t.xsd urn:o o.xsd")).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|e| e.kind == ValidationErrorKind::Unsupported),
        "{errors:?}"
    );
}

/// A validated tree is a new tree, and so is its copy without types: made
/// where a query's work is divided, each has a place of its own there
/// (`urdr_xdm::place`), like the tree it was made from.
#[test]
fn a_validated_tree_made_in_a_scope_has_a_place() {
    let schema = schema(SCHEMA);
    let outside = xsd::validate(&schema, &doc(&instance(VALID))).unwrap();
    assert!(outside.tree().place().is_none());
    let under = urdr_xdm::Place::new(&[1_000_000_021, 6]);
    let scope = urdr_xdm::Place::enter(&under);
    let parsed = doc(&instance(VALID));
    let valid = xsd::validate(&schema, &parsed).unwrap();
    let untyped = urdr_xdm::strip_type_annotations(&valid);
    drop(scope);
    let place = |n: &NodeHandle| n.tree().place().unwrap().numbers().to_vec();
    assert_eq!(place(&parsed), [1_000_000_021, 6, 0]);
    assert_eq!(place(&valid), [1_000_000_021, 6, 1]);
    assert_eq!(place(&untyped), [1_000_000_021, 6, 2]);
    assert!(parsed < valid && valid < untyped);
    // A node inside the validated tree is of that tree.
    let date = element(&element(&valid, "root"), "date");
    assert_eq!(place(&date), place(&valid));
}
