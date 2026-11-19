//! Time limits and cancellation stop a running query.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use urdr_engine::{
    CancelToken, DocumentRef, Engine, OutputMethod, QueryRequest, Session, StoreMode,
};

const HALLER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

/// Visits every element once per ancestor, several levels deep: many
/// seconds of work on the fixture. It starts from the context item rather
/// than `/`, so the path index cannot answer it and the evaluator walks.
const SLOW: &str = ".//*//*//*//*//*//*";

fn setup() -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let session = Engine::open(dir.path(), admin_only())
        .unwrap()
        .session("admin");
    session.create_database("dict").unwrap();
    session.create_collection("dict", "haller").unwrap();
    session
        .store_document(
            "dict",
            "haller/1.xml",
            StoreMode::Create,
            std::fs::read(HALLER).unwrap(),
        )
        .unwrap();
    (dir, session)
}

fn request(query: &str, timeout_ms: u32) -> QueryRequest {
    QueryRequest {
        query: query.into(),
        output_method: OutputMethod::Xml,
        timeout_ms,
        context: Some(DocumentRef {
            database: "dict".into(),
            path: "haller/1.xml".into(),
        }),
        ..QueryRequest::default()
    }
}

#[test]
fn a_time_limit_stops_a_long_query() {
    let (_dir, s) = setup();
    let started = Instant::now();
    let err = s
        .execute(&request(SLOW, 100), &CancelToken::new())
        .err()
        .unwrap();
    assert_eq!(err.code.to_string(), "urdr:TIME0001");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_quick_query_finishes_within_its_limit() {
    let (_dir, s) = setup();
    let items = s
        .execute(
            &request("//lemma[. = 'všemír']/ancestor::entry/@num", 10_000),
            &CancelToken::new(),
        )
        .unwrap()
        .count();
    assert_eq!(items, 1);
}

#[test]
fn cancel_stops_a_running_query() {
    let (_dir, s) = setup();
    let cancel = CancelToken::new();
    let stopper = {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            cancel.cancel();
        })
    };
    let started = Instant::now();
    let err = s.execute(&request(SLOW, 0), &cancel).err().unwrap();
    stopper.join().unwrap();
    assert_eq!(err.code.to_string(), "urdr:CANC0001");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

fn admin_only() -> std::sync::Arc<urdr_engine::AccessControl> {
    let admin = urdr_engine::ScramCredential::new("admin password", 4096).unwrap();
    std::sync::Arc::new(urdr_engine::AccessControl::in_memory(admin))
}
