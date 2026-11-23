//! Checking a document's text against its schema before it is stored
//! (decision `validate-request`, work package ST-08).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, Engine, Grant, Privilege, ScramCredential, Session, StoreMode, ValidationStatus,
};

const SCHEMA: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:example:letters" xmlns="urn:example:letters"
    elementFormDefault="qualified">
  <xs:include schemaLocation="types.xsd"/>
  <xs:element name="letters">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="letter" maxOccurs="unbounded">
          <xs:complexType>
            <xs:sequence><xs:element name="to" type="xs:string"/></xs:sequence>
            <xs:attribute name="n" type="number" use="required"/>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

const TYPES: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="number"><xs:restriction base="xs:positiveInteger"/></xs:simpleType>
</xs:schema>"#;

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
        ("schemas/letters.xsd", SCHEMA),
        ("schemas/types.xsd", TYPES),
    ] {
        a.store_document("d", p, StoreMode::Upsert, s.as_bytes().to_vec())
            .unwrap();
    }
    (dir, e)
}

fn check(s: &Session, text: &str) -> urdr_engine::ValidationReport {
    s.validate("d", "letters/one.xml", text.as_bytes(), "")
        .unwrap()
}

#[test]
fn finds_the_schema_through_hints_and_reports_paths() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let hinted = |body: &str| {
        format!(
            r#"<letters xmlns="urn:example:letters"
                xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
                xsi:schemaLocation="urn:example:letters ../schemas/letters.xsd">{body}</letters>"#
        )
    };
    let ok = check(&a, &hinted(r#"<letter n="1"><to>Ada</to></letter>"#));
    assert_eq!(ok.status, ValidationStatus::Valid, "{ok:?}");
    // The include came through the same resolver.
    assert_eq!(
        ok.schemas,
        ["/d/schemas/letters.xsd", "/d/schemas/types.xsd"]
    );

    let bad = check(
        &a,
        &hinted(r#"<letter n="1"><to>Ada</to></letter><letter n="0"><to>Bo</to></letter>"#),
    );
    assert_eq!(bad.status, ValidationStatus::Invalid);
    assert_eq!(bad.issues.len(), 1, "{bad:?}");
    assert!(bad.issues[0].constraint.starts_with("cvc-"));
    assert_eq!(
        bad.issues[0].path,
        "/Q{urn:example:letters}letters[1]/Q{urn:example:letters}letter[2]/@n"
    );

    // An xml-model processing instruction names it too, relative or from
    // the server's root.
    let modelled = r#"<?xml-model href="/d/schemas/letters.xsd" schematypens="http://www.w3.org/2001/XMLSchema"?>
        <letters xmlns="urn:example:letters"><letter n="2"/></letters>"#;
    let r = check(&a, modelled);
    assert_eq!(r.status, ValidationStatus::Invalid);
    assert_eq!(
        r.issues[0].path,
        "/Q{urn:example:letters}letters[1]/Q{urn:example:letters}letter[1]"
    );

    // The request can name the schema instead.
    let named = a
        .validate(
            "d",
            "letters/one.xml",
            br#"<letters xmlns="urn:example:letters"><letter n="3"><to>C</to></letter></letters>"#,
            "../schemas/letters.xsd",
        )
        .unwrap();
    assert_eq!(named.status, ValidationStatus::Valid);
}

#[test]
fn says_why_nothing_was_checked() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let none = check(&a, "<letters/>");
    assert_eq!(none.status, ValidationStatus::NoSchema);
    assert!(none.note.contains("names no schema"));

    // A schema on the web is downloaded only from a listed site (SA-08,
    // decision `schema-sources`); this engine lists none.
    let web = a
        .validate(
            "d",
            "letters/one.xml",
            br#"<letters xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
                xsi:noNamespaceSchemaLocation="https://example.org/l.xsd"/>"#,
            "",
        )
        .unwrap_err();
    assert_eq!(web.code.to_string(), "urdr:PERM0001");
    assert!(web.message.contains("example.org"), "{}", web.message);

    let missing = check(
        &a,
        r#"<letters xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
            xsi:noNamespaceSchemaLocation="gone.xsd"/>"#,
    );
    assert_eq!(missing.status, ValidationStatus::NoSchema);
    assert!(missing.note.contains("/d/letters/gone.xsd"));
}

#[test]
fn errors_and_permissions() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let code = |r: Result<_, urdr_engine::EngineError>| r.unwrap_err().code.to_string();
    assert_eq!(
        code(a.validate("d", "letters/one.xml", b"<letters>", "")),
        "urdr:DOC0001"
    );
    a.store_document(
        "d",
        "schemas/broken.xsd",
        StoreMode::Upsert,
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="a" type="nothing"/></xs:schema>"#.to_vec(),
    )
    .unwrap();
    assert_eq!(
        code(a.validate("d", "letters/one.xml", b"<a/>", "/d/schemas/broken.xsd")),
        "urdr:SCHM0001"
    );
    assert_eq!(
        code(a.validate("d", "one.xml", b"<a/>", "")),
        "urdr:RES0003"
    );

    // Reading the document's collection is needed, and so is reading the
    // schema.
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
    assert_eq!(
        code(r.validate("d", "schemas/x.xml", b"<a/>", "")),
        "urdr:PERM0001"
    );
    assert_eq!(
        code(r.validate("d", "letters/one.xml", b"<a/>", "../schemas/letters.xsd")),
        "urdr:PERM0001"
    );
}

/// Compiled schemas are kept between checks (decision
/// `query-schema-import`): the report is the same each time, an edit
/// takes effect at once, and a user who may not read the schema is still
/// refused.
#[test]
fn kept_schemas_follow_edits_and_permissions() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let rng = |element: &str| {
        format!(
            r#"<element name="{element}" xmlns="http://relaxng.org/ns/structure/1.0"><text/></element>"#
        )
    };
    a.store_document(
        "d",
        "schemas/n.rng",
        StoreMode::Upsert,
        rng("note").into_bytes(),
    )
    .unwrap();
    let letter =
        br#"<letters xmlns="urn:example:letters"><letter n="1"><to>A</to></letter></letters>"#;
    for (schema, doc) in [
        ("/d/schemas/letters.xsd", &letter[..]),
        ("/d/schemas/n.rng", &b"<note>x</note>"[..]),
    ] {
        let first = a.validate("d", "letters/one.xml", doc, schema).unwrap();
        let again = a.validate("d", "letters/one.xml", doc, schema).unwrap();
        assert_eq!(first.status, ValidationStatus::Valid, "{first:?}");
        assert_eq!(first, again);
    }

    // Edits: the include of the XSD, and the grammar.
    a.store_document(
        "d",
        "schemas/types.xsd",
        StoreMode::Upsert,
        TYPES
            .replace("positiveInteger", "negativeInteger")
            .into_bytes(),
    )
    .unwrap();
    let r = a
        .validate("d", "letters/one.xml", letter, "/d/schemas/letters.xsd")
        .unwrap();
    assert_eq!(r.status, ValidationStatus::Invalid, "{r:?}");
    a.store_document(
        "d",
        "schemas/n.rng",
        StoreMode::Upsert,
        rng("memo").into_bytes(),
    )
    .unwrap();
    let r = a
        .validate(
            "d",
            "letters/one.xml",
            b"<note>x</note>",
            "/d/schemas/n.rng",
        )
        .unwrap();
    assert_eq!(r.status, ValidationStatus::Invalid, "{r:?}");

    // A reader without `read` on the schemas is refused, kept or not.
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
    for schema in ["/d/schemas/letters.xsd", "/d/schemas/n.rng"] {
        let err = r
            .validate("d", "letters/one.xml", b"<note/>", schema)
            .unwrap_err();
        assert_eq!(err.code.to_string(), "urdr:PERM0001", "{schema}");
    }
}
