//! Phase 1 slice 1 through the engine API: store the Haller fixture, query
//! it, fetch it back.
#![allow(clippy::unwrap_used)]

use urdr_engine::{
    CancelToken, DocumentRef, Engine, ItemKind, OutputMethod, QueryRequest, StoreMode,
};

const HALLER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

fn setup() -> (urdr_engine::Session, Vec<u8>) {
    let session = Engine::in_memory().session("admin");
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
    (session, fixture)
}

fn query(q: &str, method: OutputMethod) -> QueryRequest {
    QueryRequest {
        query: q.into(),
        output_method: method,
        context: Some(DocumentRef {
            database: "dict".into(),
            path: "haller/haller1.xml".into(),
        }),
        ..QueryRequest::default()
    }
}

#[test]
fn slice_1_query_returns_json() {
    let (session, _) = setup();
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
    let (session, _) = setup();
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
fn stored_document_round_trips_exactly() {
    let (session, fixture) = setup();
    assert_eq!(
        &*session
            .retrieve_document("dict", "haller/haller1.xml")
            .unwrap(),
        &fixture[..]
    );
}

#[test]
fn query_errors_carry_codes_and_spans() {
    let (session, _) = setup();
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
