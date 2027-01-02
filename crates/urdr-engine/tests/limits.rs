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
fn contains_text_keeps_the_time_limit() {
    let (_dir, s) = setup();
    for (name, query) in [
        (
            "a long phrase",
            r#"string-join((1 to 200000) ! "a", " ")
               contains text { string-join(((1 to 100000) ! "a", "b"), " ") } phrase"#,
        ),
        (
            "a long word",
            r#"string-join((1 to 100000) ! "a")
               contains text { string-join((1 to 100000) ! ".*a") || "b" } using wildcards"#,
        ),
        (
            "many matches",
            r#"string-join((1 to 90000) ! "a", " ") contains text "a" not in "a""#,
        ),
        (
            "many short texts",
            r#"some $i in 1 to 1000000000 satisfies "a b c" contains text "d""#,
        ),
    ] {
        let started = Instant::now();
        let err = s
            .execute(&request(query, 1_000), &CancelToken::new())
            .and_then(|r| r.collect::<Result<Vec<_>, _>>())
            .err()
            .unwrap();
        assert_eq!(err.code.to_string(), "urdr:TIME0001", "{name}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{name}: {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn contains_text_keeps_the_memory_limit() {
    let (_dir, s) = limited(QueryLimits {
        memory: Some(64 << 20),
        ..QueryLimits::default()
    });
    let run = |query: &str| {
        s.execute(&request(query, 60_000), &CancelToken::new())
            .and_then(|r| r.collect::<Result<Vec<_>, _>>())
    };
    for (name, query) in [
        (
            "every way to match once",
            r#"string-join((1 to 20000) ! "a", " ") contains text "a" occurs exactly 1 times"#,
        ),
        (
            "the words of the text",
            r#"string-join((1 to 2000000) ! "a", " ") contains text "b""#,
        ),
        (
            "the words searched for",
            r#""a" contains text { string-join((1 to 2000000) ! "a", " ") }"#,
        ),
    ] {
        let err = run(query).err().unwrap();
        assert_eq!(err.code.to_string(), "urdr:LIMT0001", "{name}: {err}");
    }
    // What was held for one text is given back before the next: these
    // hold 200 MB in all.
    let items = run(r#"let $text := string-join((1 to 20000) ! "a", " ")
           return count((1 to 100)[$text contains text "a"])"#)
    .unwrap();
    assert_eq!(items.len(), 1);
}

#[test]
fn a_text_of_many_elements_is_searched_quickly() {
    // Each element looked at all the others to see whether it stands in
    // running text, which took minutes here.
    let (_dir, s) = setup();
    let items = s
        .execute(
            &request(
                r#"<r>{ (1 to 100000) ! <e>{ . }</e> }</r> contains text "100000""#,
                30_000,
            ),
            &CancelToken::new(),
        )
        .and_then(|r| r.collect::<Result<Vec<_>, _>>())
        .unwrap();
    assert_eq!(items.len(), 1);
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

/// What `query` gives under `limits`, with `helpers` threads for all
/// queries together (`None` for the engine's own number).
fn on_threads(limits: QueryLimits, helpers: Option<usize>, query: &str) -> Vec<Vec<u8>> {
    let dir = tempfile::tempdir().unwrap();
    let mut engine = Engine::open(dir.path(), admin_only())
        .unwrap()
        .with_limits(limits);
    if let Some(helpers) = helpers {
        engine = engine.with_query_helper_threads(helpers);
        assert_eq!(engine.query_helper_threads(), helpers);
    } else {
        assert!(engine.query_helper_threads() >= 1);
    }
    let request = QueryRequest {
        query: query.into(),
        output_method: Some(OutputMethod::Xml),
        ..QueryRequest::default()
    };
    engine
        .session("admin")
        .execute(&request, &CancelToken::new())
        .unwrap()
        .map(|item| item.unwrap().data)
        .collect()
}

#[test]
fn a_query_gives_the_same_on_every_number_of_threads() {
    // A loop in a function, long enough for its turns to be handed to
    // other threads (decision `query-cores`). Each turn makes trees and
    // names them, so a tree named by the thread that made it would show.
    let query = "declare function local:rows($s) { \
                   for $x in $s return <r n='{$x}'>{ \
                     sum(for $i in 1 to 40 return $i * $x) }</r> }; \
                 let $rows := local:rows(1 to 3000) \
                 return (count($rows), count(distinct-values($rows ! generate-id(.))), \
                         $rows[1], $rows[1500], $rows[3000], \
                         deep-equal($rows, local:rows(1 to 3000)), \
                         every $i in 2 to 3000 satisfies $rows[$i - 1] << $rows[$i])";
    let cores = |n: usize| QueryLimits {
        cores: std::num::NonZeroUsize::new(n),
        ..QueryLimits::default()
    };
    let one = on_threads(cores(1), None, query);
    assert_eq!(one.len(), 7);
    assert_eq!(one[0], b"3000");
    assert_eq!(one[1], b"3000", "every tree has a name of its own");
    assert_eq!(one[2], b"<r n=\"1\">820</r>");
    assert_eq!(one[5], b"true");
    assert_eq!(one[6], b"true", "the trees are in the order of the turns");
    // The engine's own number (the machine's cores, at most four), two,
    // four, and four with no thread to start: the same bytes as on one.
    assert_eq!(on_threads(QueryLimits::default(), None, query), one);
    assert_eq!(on_threads(cores(2), None, query), one);
    assert_eq!(on_threads(cores(4), None, query), one);
    assert_eq!(on_threads(cores(4), Some(0), query), one);
    assert_eq!(on_threads(cores(4), Some(1), query), one);
}

/// Every turn names the stored document by an address it computes. The
/// first to ask reads it (decision `late-reads`); the turns after it
/// find it read and are given the same node without waiting for one
/// another (`AvailableDocuments::doc_at_hand`), so the loop gives what
/// one thread gives.
#[test]
fn a_loop_that_names_a_document_it_has_read_gives_the_same_on_every_number_of_threads() {
    let query = "declare function local:each($s) { \
                   for $x in $s \
                   let $d := doc(concat('dict/haller/', substring('1.xml', 1 + $x mod 1))) \
                   return (sum(for $i in 1 to 300 return $i mod 7)[. lt 0], \
                           count($d/*) + $x, \
                           $d is doc(concat('dict/haller/', '1.xml'))) }; \
                 let $r := local:each(1 to 600) \
                 return (count($r), sum($r[. instance of xs:integer]), \
                         distinct-values($r[. instance of xs:boolean]), \
                         count(distinct-values( \
                           (1 to 600) ! generate-id(doc(concat('dict/haller/', '1.xml'))))))";
    let run = |cores: usize| -> Vec<Vec<u8>> {
        let (_dir, session) = limited(QueryLimits {
            cores: std::num::NonZeroUsize::new(cores),
            ..QueryLimits::default()
        });
        let request = QueryRequest {
            query: query.into(),
            output_method: Some(OutputMethod::Xml),
            ..QueryRequest::default()
        };
        session
            .execute(&request, &CancelToken::new())
            .unwrap()
            .map(|item| item.unwrap().data)
            .collect()
    };
    let one = run(1);
    assert_eq!(one, [&b"1200"[..], b"180900", b"true", b"1"]);
    assert_eq!(run(2), one);
    assert_eq!(run(4), one);
}

#[test]
fn the_engine_takes_the_evaluators_number_of_threads_when_none_is_set() {
    assert_eq!(
        QueryLimits::default().threads(),
        urdr_xq_exec::default_cores()
    );
    let three = std::num::NonZeroUsize::new(3);
    let limits = QueryLimits {
        cores: three,
        ..QueryLimits::default()
    };
    assert_eq!(limits.threads(), three);
    // A request can ask for fewer, never for more; 0 asks for nothing.
    let n = |n: usize| std::num::NonZeroUsize::new(n);
    assert_eq!(limits.threads_for(0), three);
    assert_eq!(limits.threads_for(1), n(1));
    assert_eq!(limits.threads_for(2), n(2));
    assert_eq!(limits.threads_for(3), three);
    assert_eq!(limits.threads_for(64), three);
    assert_eq!(limits.threads_for(u32::MAX), three);
}

#[test]
fn a_request_for_fewer_threads_gives_the_same() {
    let (_dir, s) = limited(QueryLimits {
        cores: std::num::NonZeroUsize::new(4),
        ..QueryLimits::default()
    });
    let query = "declare function local:r($s) { \
                   for $x in $s return <r n='{$x}'>{ sum(for $i in 1 to 40 return $i * $x) }</r> }; \
                 let $r := local:r(1 to 3000) \
                 return (count($r), string($r[3000]), \
                         every $i in 2 to 3000 satisfies $r[$i - 1] << $r[$i])";
    let run = |cores: u32| -> Vec<Vec<u8>> {
        let request = QueryRequest {
            query: query.into(),
            output_method: Some(OutputMethod::Xml),
            cores,
            ..QueryRequest::default()
        };
        s.execute(&request, &CancelToken::new())
            .unwrap()
            .map(|item| item.unwrap().data)
            .collect()
    };
    let whole = run(0);
    assert_eq!(
        whole,
        [b"3000".to_vec(), b"2460000".to_vec(), b"true".to_vec()]
    );
    for cores in [1, 2, 4, 9] {
        assert_eq!(run(cores), whole, "{cores} threads");
    }
}
