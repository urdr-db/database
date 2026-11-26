//! Time, memory and result-size limits and cancellation stop a running
//! query.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use urdr_engine::{
    CancelToken, DocumentRef, Engine, OutputMethod, QueryLimits, QueryRequest, Session, StoreMode,
};

const HALLER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

/// Walks the document again and again until it is stopped, however fast
/// the machine and the walk are: one walk of the fixture takes well under
/// the time limit since stored documents are scanned. It starts from the
/// context item rather than `/`, so the path index cannot answer it and
/// the evaluator walks.
const SLOW: &str = "let $d := . return count((1 to 1000000000000000000) ! count($d//*//*//*))";

/// A query that runs until it is stopped, however fast the machine: a
/// count over a range too long to finish, which checks the interrupt at
/// each number. The `! .` makes the evaluator walk the range: `count` of
/// a bare range is worked out from its bounds.
const ENDLESS: &str = "count((1 to 1000000000000000000) ! .)";

fn setup() -> (tempfile::TempDir, Session) {
    limited(QueryLimits::default())
}

fn limited(limits: QueryLimits) -> (tempfile::TempDir, Session) {
    capped(limits, 0)
}

/// With at most `running` queries evaluating at once; 0 for no cap.
fn capped(limits: QueryLimits, running: usize) -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let session = Engine::open(dir.path(), admin_only())
        .unwrap()
        .with_limits(limits)
        .with_max_running(running)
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
        output_method: Some(OutputMethod::Xml),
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
    let err = s.execute(&request(ENDLESS, 0), &cancel).err().unwrap();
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

#[test]
fn a_memory_limit_stops_a_query_that_holds_too_much() {
    // Collected and sorted: every element of the fixture held at once.
    let query = ".//*/..";
    let (_dir, s) = limited(QueryLimits {
        memory: Some(64 << 10),
        ..QueryLimits::default()
    });
    let started = Instant::now();
    let err = s
        .execute(&request(query, 0), &CancelToken::new())
        .err()
        .unwrap();
    assert_eq!(err.code.to_string(), "urdr:LIMT0001");
    assert!(started.elapsed() < Duration::from_secs(5));
    // A small query fits.
    let items = s
        .execute(&request("//lemma[. = 'všemír']", 0), &CancelToken::new())
        .unwrap()
        .count();
    assert_eq!(items, 1);
}

#[test]
fn a_result_size_limit_ends_the_results() {
    let (_dir, s) = limited(QueryLimits {
        result_size: Some(10_000),
        ..QueryLimits::default()
    });
    let results: Vec<_> = s
        .execute(&request("//lemma", 0), &CancelToken::new())
        .unwrap()
        .collect();
    let (last, ok) = results.split_last().unwrap();
    assert_eq!(last.as_ref().unwrap_err().code.to_string(), "urdr:LIMT0002");
    assert!(!ok.is_empty() && ok.iter().all(Result::is_ok));
    let returned: usize = ok.iter().map(|r| r.as_ref().unwrap().data.len()).sum();
    assert!(returned <= 10_000, "{returned}");
}

#[test]
fn the_engine_time_limit_stops_a_query_without_one() {
    let (_dir, s) = limited(QueryLimits {
        time: Some(Duration::from_millis(100)),
        ..QueryLimits::default()
    });
    // No limit of its own, and one longer than the engine's: both stop
    // at the engine's.
    for timeout_ms in [0, 60_000] {
        let started = Instant::now();
        let err = s
            .execute(&request(ENDLESS, timeout_ms), &CancelToken::new())
            .err()
            .unwrap();
        assert_eq!(err.code.to_string(), "urdr:TIME0001");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
    }
    // A shorter limit of its own still holds.
    let (_dir, s) = limited(QueryLimits {
        time: Some(Duration::from_secs(3600)),
        ..QueryLimits::default()
    });
    let started = Instant::now();
    let err = s
        .execute(&request(ENDLESS, 100), &CancelToken::new())
        .err()
        .unwrap();
    assert_eq!(err.code.to_string(), "urdr:TIME0001");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn queries_beyond_the_running_cap_wait_their_turn() {
    let (_dir, s) = capped(QueryLimits::default(), 1);
    // One endless query takes the only place.
    let cancel = CancelToken::new();
    let busy = {
        let (s, cancel) = (s.clone(), cancel.clone());
        std::thread::spawn(move || s.execute(&request(ENDLESS, 0), &cancel).err().unwrap())
    };
    std::thread::sleep(Duration::from_millis(200));
    // A quick query waits, and runs out of time waiting.
    let started = Instant::now();
    let err = s
        .execute(&request("1", 200), &CancelToken::new())
        .err()
        .unwrap();
    assert_eq!(err.code.to_string(), "urdr:TIME0001");
    assert!(err.message.contains("waiting to start"), "{}", err.message);
    assert!(started.elapsed() >= Duration::from_millis(150));
    // A query in an open transaction does not wait.
    let txn = s.begin("dict").unwrap();
    let items = txn
        .execute(
            &request("//lemma[. = 'všemír']", 5_000),
            &CancelToken::new(),
        )
        .unwrap()
        .items
        .count();
    assert_eq!(items, 1);
    txn.rollback().unwrap();
    // Once the place is free, the next query runs.
    cancel.cancel();
    assert_eq!(busy.join().unwrap().code.to_string(), "urdr:CANC0001");
    let items = s
        .execute(
            &request("//lemma[. = 'všemír']", 5_000),
            &CancelToken::new(),
        )
        .unwrap()
        .count();
    assert_eq!(items, 1);
}
