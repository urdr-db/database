//! A key expression of a range index is a query, and it is evaluated on
//! the database's own thread (as a document is stored) or on a helper
//! thread of an index build. A key whose function calls itself without
//! end must stop with an error there, as a query does on the server's
//! threads: a stack that overflows aborts the whole process. Before those
//! threads said what stack they have, 199 levels in a key overflowed
//! their 2 MiB in a release build, and 30 in a debug build.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, KeyField, KeyType, OpenOptions, QueryRequest,
    ScramCredential, Session, StoreMode,
};

/// Keys that recurse without end, each with a level of another size.
const ENDLESS: &[&str] = &[
    "declare function local:f($n) { 1 + local:f($n + 1) }; local:f(1)",
    "declare function local:f($n) { <a>{ local:f($n + 1) }</a> }; local:f(1)",
    "declare function local:f($n) { map { 'a': [ local:f($n + 1) ] }?a?1 }; local:f(1)",
    "let $f := function($g, $n) { 1 + $g($g, $n + 1) } return $f($f, 1)",
];

/// A key that recurses and ends: the number of `entry` elements before
/// its node, counted one call for each.
const ENDS: &str = "declare function local:before($e) {
    if (empty($e/preceding-sibling::entry)) then 0
    else 1 + local:before($e/preceding-sibling::entry[1]) };
  local:before(.)";

fn open(threads: usize) -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let options = OpenOptions {
        index_build_threads: threads,
        ..OpenOptions::default()
    };
    let s = Engine::open_with_options(
        dir.path(),
        Arc::new(AccessControl::in_memory(admin)),
        &options,
    )
    .unwrap()
    .session("admin");
    s.create_database("d").unwrap();
    (dir, s)
}

fn key(expr: &str) -> Vec<KeyField> {
    vec![KeyField {
        expr: expr.into(),
        ty: KeyType::Double,
    }]
}

/// A document of `entries` entries.
fn document(entries: usize) -> Vec<u8> {
    format!("<dict>{}</dict>", "<entry/>".repeat(entries)).into_bytes()
}

fn store(s: &Session, path: &str, entries: usize) -> Result<(), EngineError> {
    s.store_document("d", path, StoreMode::Create, document(entries))
        .map(drop)
}

fn query(s: &Session, query: &str) -> Vec<String> {
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    s.execute(&request, &CancelToken::new())
        .unwrap()
        .map(|item| String::from_utf8(item.unwrap().data).unwrap())
        .collect()
}

/// The error of a key that nested its calls too deeply.
fn too_deep(outcome: Result<(), EngineError>, what: &str) {
    let e = outcome.expect_err(what);
    assert_eq!(e.code.to_string(), "urdr:INDX0001", "{what}: {e}");
    assert!(e.to_string().contains("nested too deeply"), "{what}: {e}");
}

/// The database still stores and answers.
fn lives(s: &Session, collection: &str) {
    s.create_collection("d", collection).unwrap();
    store(s, &format!("{collection}/a.xml"), 3).unwrap();
    assert_eq!(
        query(s, &format!("count(collection('d/{collection}')//entry)")),
        ["3"]
    );
}

/// An index declared over stored documents is built on the database's
/// thread with one build thread, and on helper threads with more.
#[test]
fn a_runaway_key_stops_an_index_build_on_either_kind_of_thread() {
    for threads in [1, 3] {
        let (_dir, s) = open(threads);
        s.create_collection("d", "c").unwrap();
        for n in 0..4 {
            store(&s, &format!("c/{n}.xml"), 2).unwrap();
        }
        for (i, expr) in ENDLESS.iter().enumerate() {
            too_deep(
                s.create_index("d", "c", &format!("k{i}"), "//entry", key(expr)),
                &format!("{threads} threads, {expr}"),
            );
        }
        lives(&s, &format!("after{threads}"));
    }
}

/// A document stored into a collection with an index has its keys
/// computed on the database's thread: the store is refused.
#[test]
fn a_runaway_key_refuses_the_document_it_is_computed_for() {
    let (_dir, s) = open(0);
    for (i, expr) in ENDLESS.iter().enumerate() {
        let c = format!("c{i}");
        s.create_collection("d", &c).unwrap();
        s.create_index("d", &c, "k", "//entry", key(expr)).unwrap();
        too_deep(store(&s, &format!("{c}/a.xml"), 2), expr);
        assert_eq!(query(&s, &format!("count(collection('d/{c}'))")), ["0"]);
    }
    lives(&s, "after");
}

/// The indexes a bulk import left to build are built on helper threads of
/// their own.
#[test]
fn a_runaway_key_stops_the_build_a_bulk_import_left() {
    for threads in [1, 3] {
        let (_dir, s) = open(threads);
        s.create_collection("d", "c").unwrap();
        s.create_index("d", "c", "k", "//entry", key(ENDLESS[0]))
            .unwrap();
        assert!(s.defer_value_index("d", "c").unwrap());
        for n in 0..4 {
            store(&s, &format!("c/{n}.xml"), 2).unwrap();
        }
        too_deep(
            s.build_value_indexes("d", "c"),
            &format!("{threads} threads"),
        );
        lives(&s, &format!("after{threads}"));
    }
}

/// A key that recurses and ends gives its values, on either kind of
/// thread: the limit is a matter of the stack, not of recursion.
#[test]
fn a_key_that_recurses_and_ends_is_computed() {
    for threads in [1, 3] {
        let (_dir, s) = open(threads);
        s.create_collection("d", "c").unwrap();
        store(&s, "c/a.xml", 40).unwrap();
        s.create_index("d", "c", "k", "//entry", key(ENDS)).unwrap();
        store(&s, "c/b.xml", 40).unwrap();
        assert_eq!(
            query(&s, "count(collection('d/c')//entry)"),
            ["80"],
            "{threads}"
        );
    }
}
