//! A document's schema as an outline for an editor's suggestions
//! (decision `describe-schema`, work package ST-11 part 2).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{AccessControl, Engine, Grant, Privilege, ScramCredential, StoreMode};

const XSD: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:example:letters" xmlns="urn:example:letters"
    elementFormDefault="qualified">
  <xs:include schemaLocation="types.xsd"/>
  <xs:element name="letters">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="letter" maxOccurs="unbounded">
          <xs:complexType>
            <xs:sequence><xs:element name="to" type="xs:string"/></xs:sequence>
            <xs:attribute name="kind" type="kind" use="required"/>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

const TYPES: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="kind">
    <xs:restriction base="xs:token">
      <xs:enumeration value="draft"/><xs:enumeration value="sent"/>
    </xs:restriction>
  </xs:simpleType>
</xs:schema>"#;

const RNG: &str = r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0"
    ns="http://www.tei-c.org/ns/1.0">
  <include href="body.rng"/>
  <start><element name="TEI"><ref name="body"/></element></start>
</grammar>"#;

const BODY: &str = r#"<grammar xmlns="http://relaxng.org/ns/structure/1.0"
    ns="http://www.tei-c.org/ns/1.0">
  <define name="body"><element name="body"><oneOrMore><element name="p"><text/></element></oneOrMore></element></define>
</grammar>"#;

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = e.session("admin");
    a.create_database("d").unwrap();
    for c in ["letters", "schemas"] {
        a.create_collection("d", c).unwrap();
    }
    for (p, s) in [
        ("schemas/letters.xsd", XSD),
        ("schemas/types.xsd", TYPES),
        ("schemas/tei.rng", RNG),
        ("schemas/body.rng", BODY),
    ] {
        a.store_document("d", p, StoreMode::Upsert, s.as_bytes().to_vec())
            .unwrap();
    }
    (dir, e)
}

#[test]
fn describes_an_xsd_named_by_the_document() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let text = r#"<letters xmlns="urn:example:letters"
        xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
        xsi:schemaLocation="urn:example:letters ../schemas/letters.xsd"/>"#;
    let d = a
        .describe_schema("d", "letters/one.xml", text.as_bytes(), "")
        .unwrap();
    assert!(d.found, "{d:?}");
    assert_eq!(
        d.schemas,
        ["/d/schemas/letters.xsd", "/d/schemas/types.xsd"]
    );
    let letter = d
        .outline
        .elements
        .iter()
        .find(|e| e.name.1 == "letter")
        .unwrap();
    assert_eq!(letter.name.0, "urn:example:letters");
    assert_eq!(
        letter.children,
        [("urn:example:letters".to_owned(), "to".to_owned())]
    );
    assert!(letter.attributes[0].required);
    // A type from the included document lists its values.
    assert_eq!(letter.attributes[0].values, ["draft", "sent"]);

    // Re-reading after the schema changes gives the new outline: nothing
    // is kept between requests.
    a.store_document(
        "d",
        "schemas/types.xsd",
        StoreMode::Upsert,
        TYPES.replace("sent", "posted").into_bytes(),
    )
    .unwrap();
    let d = a
        .describe_schema("d", "letters/one.xml", text.as_bytes(), "")
        .unwrap();
    let letter = d
        .outline
        .elements
        .iter()
        .find(|e| e.name.1 == "letter")
        .unwrap();
    assert_eq!(letter.attributes[0].values, ["draft", "posted"]);
}

#[test]
fn describes_relax_ng_named_by_xml_model() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let text = r#"<?xml-model href="../schemas/tei.rng" type="application/xml" schematypens="http://relaxng.org/ns/structure/1.0"?>
<TEI xmlns="http://www.tei-c.org/ns/1.0"/>"#;
    let d = a
        .describe_schema("d", "letters/one.xml", text.as_bytes(), "")
        .unwrap();
    assert!(d.found, "{d:?}");
    assert_eq!(d.schemas, ["/d/schemas/tei.rng", "/d/schemas/body.rng"]);
    let names: Vec<(&str, bool)> = d
        .outline
        .elements
        .iter()
        .map(|e| (e.name.1.as_str(), e.top))
        .collect();
    assert_eq!(names, [("TEI", true), ("body", false), ("p", false)]);
}

#[test]
fn says_why_there_is_no_outline() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let d = a
        .describe_schema("d", "letters/one.xml", b"<letters/>", "")
        .unwrap();
    assert!(!d.found);
    assert!(d.note.contains("names no schema"), "{}", d.note);
    let d = a
        .describe_schema("d", "letters/one.xml", b"<letters/>", "../schemas/gone.xsd")
        .unwrap();
    assert!(!d.found);
    assert!(d.note.contains("not stored"), "{}", d.note);
    let d = a
        .describe_schema(
            "d",
            "letters/one.xml",
            b"<?xml-model href=\"tei.rnc\"?><TEI/>",
            "",
        )
        .unwrap();
    assert!(d.note.contains("compact syntax"), "{}", d.note);
}

#[test]
fn errors_and_permissions() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let code = |r: Result<_, urdr_engine::EngineError>| r.unwrap_err().code.to_string();
    assert_eq!(
        code(a.describe_schema("d", "letters/one.xml", b"<letters>", "")),
        "urdr:DOC0001"
    );
    assert_eq!(
        code(a.describe_schema("d", "one.xml", b"<a/>", "")),
        "urdr:RES0003"
    );
    a.create_user("reader", "reader password").unwrap();
    a.grant_user(
        "reader",
        Grant::Collection {
            database: "d".into(),
            collection: "letters".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let r = e.session("reader");
    // Reading the document's collection is needed, and so is reading the
    // schema: the outline tells no more than the schema itself would.
    assert_eq!(
        code(r.describe_schema("d", "schemas/x.xml", b"<a/>", "")),
        "urdr:PERM0001"
    );
    assert_eq!(
        code(r.describe_schema("d", "letters/one.xml", b"<a/>", "../schemas/letters.xsd")),
        "urdr:PERM0001"
    );
}
