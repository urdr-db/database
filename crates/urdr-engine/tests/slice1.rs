//! Phase 1 slice 1 through the engine API: store the Haller fixture, query
//! it, fetch it back, and find it again after a restart.
#![allow(clippy::unwrap_used)]

use urdr_engine::{
    CancelToken, DocumentRef, Engine, ItemKind, OutputMethod, QueryRequest, StoreMode,
};

const HALLER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

struct Setup {
    dir: tempfile::TempDir,
    session: urdr_engine::Session,
    fixture: Vec<u8>,
}

fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let session = Engine::open(dir.path(), admin_only())
        .unwrap()
        .session("admin");
    let fixture = std::fs::read(HALLER).unwrap();
    session.create_database("dict").unwrap();
    session.create_collection("dict", "haller").unwrap();
    session
        .store_document(
            "dict",
            "haller/haller1.xml",
            StoreMode::Create,
            fixture.clone(),
        )
        .unwrap();
    Setup {
        dir,
        session,
        fixture,
    }
}

fn events(xml: &[u8]) -> Vec<urdr_xml_parse::Event> {
    urdr_xml_parse::parse_to_events(xml, urdr_xml_parse::ParseOptions::default()).unwrap()
}

/// Invariant 21: the same document, markup choices included.
fn assert_round_trip(fetched: &[u8], fixture: &[u8]) {
    assert_eq!(events(fetched), events(fixture));
    let canonical = |xml: &[u8]| {
        let tree =
            urdr_xml_parse::parse_tree(xml, urdr_xml_parse::ParseOptions::default()).unwrap();
        urdr_xml_serialize::canonical(&tree.root_handle())
    };
    assert_eq!(canonical(fetched), canonical(fixture));
}

fn query(q: &str, method: OutputMethod) -> QueryRequest {
    QueryRequest {
        query: q.into(),
        output_method: Some(method),
        context: Some(DocumentRef {
            database: "dict".into(),
            path: "haller/haller1.xml".into(),
        }),
        ..QueryRequest::default()
    }
}

#[test]
fn slice_1_query_returns_json() {
    let Setup { session, .. } = setup();
    let items: Vec<_> = session
        .execute(
            &query(
                "//lemma[. = 'všemír']/ancestor::entry/@num",
                OutputMethod::Json,
            ),
            &CancelToken::new(),
        )
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, ItemKind::Attribute);
    assert_eq!(items[0].data, br#""1""#);
}

#[test]
fn elements_serialize_as_xml() {
    let Setup { session, .. } = setup();
    let items: Vec<_> = session
        .execute(
            &query("//lemma[. = 'všemír']", OutputMethod::Xml),
            &CancelToken::new(),
        )
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].kind, ItemKind::Element);
    let text = String::from_utf8(items[0].data.clone()).unwrap();
    assert!(
        text.starts_with("<lemma") && text.contains("všemír"),
        "{text}"
    );
}

#[test]
fn stored_document_round_trips() {
    let Setup {
        session, fixture, ..
    } = setup();
    let fetched = session
        .retrieve_document("dict", "haller/haller1.xml")
        .unwrap();
    assert_round_trip(&fetched, &fixture);
}

#[test]
fn data_survives_a_restart() {
    let Setup {
        dir,
        session,
        fixture,
    } = setup();
    drop(session);
    let session = Engine::open(dir.path(), admin_only())
        .unwrap()
        .session("admin");
    let items: Vec<_> = session
        .execute(
            &query(
                "//lemma[. = 'všemír']/ancestor::entry/@num",
                OutputMethod::Json,
            ),
            &CancelToken::new(),
        )
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].data, br#""1""#);
    let fetched = session
        .retrieve_document("dict", "haller/haller1.xml")
        .unwrap();
    assert_round_trip(&fetched, &fixture);
}

#[test]
fn query_errors_carry_codes_and_spans() {
    let Setup { session, .. } = setup();
    let err = session
        .execute(&query("//lemma[", OutputMethod::Xml), &CancelToken::new())
        .err()
        .unwrap();
    assert_eq!(err.code.to_string(), "err:XPST0003");
    assert!(err.span.is_some());

    // No context document: `//` needs one.
    let mut request = query("//lemma", OutputMethod::Xml);
    request.context = None;
    let err = session
        .execute(&request, &CancelToken::new())
        .err()
        .unwrap();
    assert_eq!(err.code.to_string(), "err:XPDY0002");

    // A missing context document.
    let mut request = query("//lemma", OutputMethod::Xml);
    request.context.as_mut().unwrap().path = "haller/none.xml".into();
    let err = session
        .execute(&request, &CancelToken::new())
        .err()
        .unwrap();
    assert_eq!(err.code.to_string(), "urdr:RES0001");
}

fn admin_only() -> std::sync::Arc<urdr_engine::AccessControl> {
    let admin = urdr_engine::ScramCredential::new("admin password", 4096).unwrap();
    std::sync::Arc::new(urdr_engine::AccessControl::in_memory(admin))
}
