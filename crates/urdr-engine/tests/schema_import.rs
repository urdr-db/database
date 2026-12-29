//! `import schema` and `validate` in queries the server runs (package
//! SA-08, audit item 1 of 23 Nov 2026): schemas named by location hints
//! are read from the database with the caller's permissions.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, Grant, OutputMethod, Privilege,
    QueryRequest, ScramCredential, Session, StoreMode,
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
            <xs:sequence><xs:element name="sent" type="xs:date"/></xs:sequence>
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

const LETTERS: &str = r#"<letters xmlns="urn:example:letters">
  <letter n="2"><sent>1750-03-01</sent></letter>
  <letter n="10"><sent>1749-12-24</sent></letter>
</letters>"#;

const IMPORT: &str =
    r#"import schema namespace l = "urn:example:letters" at "/d/schemas/letters.xsd";"#;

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
        ("letters/one.xml", LETTERS),
    ] {
        a.store_document("d", p, StoreMode::Upsert, s.as_bytes().to_vec())
            .unwrap();
    }
    (dir, e)
}

fn run(s: &Session, query: &str) -> Result<Vec<String>, EngineError> {
    let request = QueryRequest {
        query: query.into(),
        output_method: Some(OutputMethod::Json),
        context: Some(DocumentRef {
            database: "d".into(),
            path: "letters/one.xml".into(),
        }),
        ..QueryRequest::default()
    };
    s.execute(&request, &CancelToken::new())?
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

fn code(r: Result<Vec<String>, EngineError>) -> String {
    let e = r.unwrap_err();
    format!("{} {}", e.code, e.message)
}

#[test]
fn validate_gives_typed_values_from_a_stored_schema() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    // Typed values: numbers compare and add as numbers.
    let q = format!(
        "{IMPORT}
         let $v := validate {{ . }}
         return (
           sum($v//l:letter/@n),
           $v//l:letter[1]/@n < $v//l:letter[2]/@n,
           $v//l:letter[1]/@n instance of attribute(*, l:number),
           data($v//l:letter[1]/l:sent) instance of xs:date
         )"
    );
    assert_eq!(run(&a, &q).unwrap(), ["12", "true", "true", "true"]);

    // Untyped, the same comparison is between strings.
    assert_eq!(
        run(
            &a,
            "declare namespace l = 'urn:example:letters'; //l:letter[1]/@n < //l:letter[2]/@n"
        )
        .unwrap(),
        ["false"]
    );

    // The schema's types name sequence types and constructor functions.
    let q = format!("{IMPORT} l:number('7') + 1, l:number('7') instance of l:number");
    assert_eq!(run(&a, &q).unwrap(), ["8", "true"]);

    // A relative hint resolves against the context document.
    let q = r#"import schema namespace l = "urn:example:letters" at "../schemas/letters.xsd";
               validate { . } instance of document-node(schema-element(l:letters))"#;
    assert_eq!(run(&a, q).unwrap(), ["true"]);

    // An invalid document is a dynamic error.
    a.store_document(
        "d",
        "letters/bad.xml",
        StoreMode::Upsert,
        br#"<letters xmlns="urn:example:letters"><letter n="0"><sent>x</sent></letter></letters>"#
            .to_vec(),
    )
    .unwrap();
    let q = format!("{IMPORT} validate {{ doc('/d/letters/bad.xml') }}");
    assert!(
        code(run(&a, &q)).starts_with("err:XQDY0027"),
        "{}",
        code(run(&a, &q))
    );
}

#[test]
fn edits_to_a_schema_take_effect_at_once() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let q = format!("{IMPORT} l:number('12')");
    assert_eq!(run(&a, &q).unwrap(), ["12"]);
    // The include changes: the compiled schema is not reused.
    a.store_document(
        "d",
        "schemas/types.xsd",
        StoreMode::Upsert,
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:simpleType name="number"><xs:restriction base="xs:positiveInteger">
    <xs:maxInclusive value="9"/></xs:restriction></xs:simpleType>
</xs:schema>"#
            .to_vec(),
    )
    .unwrap();
    assert!(
        code(run(&a, &q)).starts_with("err:FORG0001"),
        "{}",
        code(run(&a, &q))
    );
    // An include that disappears is noticed too.
    a.delete_document("d", "schemas/types.xsd").unwrap();
    assert!(
        code(run(&a, &q)).starts_with("err:XQST0012"),
        "{}",
        code(run(&a, &q))
    );
}

#[test]
fn schemas_that_cannot_be_used() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let ns = "urn:example:letters";
    let starts = |q: &str, want: &str| {
        let got = code(run(&a, q));
        assert!(got.starts_with(want), "{q}: {got}");
        got
    };
    // No location: the server has no registry of schemas by namespace.
    let got = starts(
        &format!("import schema namespace l = '{ns}'; 1"),
        "err:XQST0059",
    );
    assert!(got.contains("at"), "{got}");
    // Not stored.
    let got = starts(
        &format!("import schema namespace l = '{ns}' at '/d/schemas/gone.xsd'; 1"),
        "err:XQST0059",
    );
    assert!(got.contains("/d/schemas/gone.xsd"), "{got}");
    // Another target namespace.
    let got = starts(
        "import schema namespace l = 'urn:other' at '/d/schemas/letters.xsd'; 1",
        "err:XQST0059",
    );
    assert!(got.contains("urn:other"), "{got}");
    // Not a valid schema.
    a.store_document(
        "d",
        "schemas/broken.xsd",
        StoreMode::Upsert,
        br#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:b"><xs:element name="a" type="nothing"/></xs:schema>"#.to_vec(),
    )
    .unwrap();
    starts(
        "import schema namespace b = 'urn:b' at '/d/schemas/broken.xsd'; 1",
        "err:XQST0012",
    );
    // A web schema needs a listed site; this engine lists none.
    let got = starts(
        "import schema namespace w = 'urn:w' at 'https://example.org/w.xsd'; 1",
        "err:XQST0059",
    );
    assert!(got.contains("example.org"), "{got}");

    // Without a context document, a relative location has nothing to
    // resolve against.
    let request = QueryRequest {
        query: format!("import schema namespace l = '{ns}' at 'letters.xsd'; 1"),
        ..QueryRequest::default()
    };
    let e = a.execute(&request, &CancelToken::new()).err().unwrap();
    assert_eq!(e.code.to_string(), "err:XQST0059");
    assert!(e.message.contains("context document"), "{}", e.message);
}

#[test]
fn the_schema_is_read_with_the_callers_permissions() {
    let (_dir, e) = engine();
    let a = e.session("admin");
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
    // The administrator compiles it first, so it is cached.
    let q = format!("{IMPORT} sum((validate {{ . }})//l:letter/@n)");
    assert_eq!(run(&a, &q).unwrap(), ["12"]);
    // The cache does not let a user read what they may not.
    let r = e.session("reader");
    let got = code(run(&r, &q));
    assert!(got.starts_with("err:XQST0059"), "{got}");
    // With read on the schemas, the reader may use it.
    a.grant_user(
        "reader",
        Grant::Collection {
            database: "d".into(),
            collection: "schemas".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    assert_eq!(run(&r, &q).unwrap(), ["12"]);
}

#[test]
fn explain_and_transactions_see_imported_schemas() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let request = QueryRequest {
        query: format!("{IMPORT} l:number('3')"),
        ..QueryRequest::default()
    };
    a.explain(&request).unwrap();
    // The whole result as one document, as raw HTTP output asks.
    let (doc, _) = a.execute_document(&request, &CancelToken::new()).unwrap();
    assert_eq!(String::from_utf8_lossy(&doc.data), "3");
    let t = a.begin("d").unwrap();
    let items: Vec<String> = t
        .execute(&request, &CancelToken::new())
        .unwrap()
        .items
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect();
    assert_eq!(items, ["3"]);
    t.rollback().unwrap();
}

/// Two schema documents that import each other, as TEI's `tei_all.xsd`
/// and `tei_all_teix.xsd` do.
const CYCLE_A: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:a" xmlns:b="urn:b" elementFormDefault="qualified">
  <xs:import namespace="urn:b" schemaLocation="b.xsd"/>
  <xs:element name="a"><xs:complexType><xs:sequence>
    <xs:element ref="b:b" minOccurs="0"/></xs:sequence></xs:complexType></xs:element>
  <xs:simpleType name="n"><xs:restriction base="xs:integer"/></xs:simpleType>
</xs:schema>"#;
const CYCLE_B: &str = r#"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:b" xmlns:a="urn:a" elementFormDefault="qualified">
  <xs:import namespace="urn:a" schemaLocation="a.xsd"/>
  <xs:element name="b" type="a:n"/>
</xs:schema>"#;

#[test]
fn schemas_that_import_each_other() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    for (p, s) in [("schemas/a.xsd", CYCLE_A), ("schemas/b.xsd", CYCLE_B)] {
        a.store_document("d", p, StoreMode::Upsert, s.as_bytes().to_vec())
            .unwrap();
    }
    let q = "import schema namespace a = 'urn:a' at '/d/schemas/a.xsd';
             declare namespace b = 'urn:b';
             data((validate { <a:a><b:b>7</b:b></a:a> })/b:b) + 1";
    assert_eq!(run(&a, q).unwrap(), ["8"]);
    // Validation reads them through the same sources.
    let r = a
        .validate(
            "d",
            "letters/c.xml",
            br#"<a xmlns="urn:a"><b xmlns="urn:b">x</b></a>"#,
            "/d/schemas/a.xsd",
        )
        .unwrap();
    assert_eq!(r.status, urdr_engine::ValidationStatus::Invalid, "{r:?}");
}

#[test]
fn strict_revalidation_checks_a_stored_document_before_it_is_saved() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let update = |n: &str| {
        format!(
            "declare revalidation strict; {IMPORT} \
             replace value of node /l:letters/l:letter[1]/@n with {n}"
        )
    };
    let stored = || {
        String::from_utf8(
            a.retrieve_document("d", "letters/one.xml")
                .unwrap()
                .to_vec(),
        )
        .unwrap()
    };
    // `n` must be a positive integer.
    assert!(code(run(&a, &update("0"))).contains("XQDY0027"));
    assert!(stored().contains(r#"n="2""#));
    run(&a, &update("3")).unwrap();
    assert!(stored().contains(r#"n="3""#));
    // Lax revalidation checks what the schema declares too.
    let lax = format!(
        "declare revalidation lax; {IMPORT} \
         replace value of node /l:letters/l:letter[1]/l:sent with 'soon'"
    );
    assert!(code(run(&a, &lax)).contains("XQDY0027"));
    assert!(stored().contains("1750-03-01"));
}

/// A compiled schema is kept between queries, but one an update query
/// changes, which keeps its document ID, takes effect at once.
#[test]
fn a_schema_changed_by_an_update_takes_effect() {
    let (_dir, e) = engine();
    let a = e.session("admin");
    let q = format!("{IMPORT} sum((validate {{ . }})//l:letter/@n)");
    for _ in 0..2 {
        assert_eq!(run(&a, &q).unwrap(), ["12"]);
    }
    let change = QueryRequest {
        query: "replace value of node //*[local-name() = 'restriction']/@base with 'xs:boolean'"
            .into(),
        context: Some(DocumentRef {
            database: "d".into(),
            path: "schemas/types.xsd".into(),
        }),
        ..QueryRequest::default()
    };
    let done = a.execute_update(&change, &CancelToken::new()).unwrap();
    assert_eq!(done.documents_changed, 1);
    // 2 is no xs:boolean, and booleans have no sum.
    assert!(run(&a, &q).is_err());
}
