//! `EXPLAIN` (decision 58): the plan a query would run with, without
//! running it, including the declared indexes of its context document's
//! collection.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, KeyField, KeyType, QueryRequest,
    ScramCredential, Session,
};

const PASSWORD: &str = "a long enough password";

fn request(query: &str, context: Option<&str>) -> QueryRequest {
    QueryRequest {
        query: query.into(),
        context: context.map(|path| DocumentRef {
            database: "d".into(),
            path: path.into(),
        }),
        ..QueryRequest::default()
    }
}

fn setup() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    for c in ["plain", "idx"] {
        a.create_collection("d", c).unwrap();
    }
    a.create_index(
        "d",
        "idx",
        "orth",
        "//entry",
        vec![KeyField {
            expr: "form/orth".into(),
            ty: KeyType::String { collation: None },
        }],
    )
    .unwrap();
    (dir, engine)
}

fn explain(s: &Session, query: &str, context: Option<&str>) -> String {
    s.explain(&request(query, context)).unwrap()
}

#[test]
fn plans_show_the_indexes_the_query_would_use() {
    let (_dir, engine) = setup();
    let a = engine.session("admin");
    let query = "//entry[form/orth = 'abc']";
    // The document need not exist: nothing is read but the collection's
    // index declarations.
    let with_index = explain(&a, query, Some("idx/missing.xml"));
    assert!(with_index.contains("RangeScan"), "{with_index}");
    let without = explain(&a, query, Some("plain/missing.xml"));
    assert!(!without.contains("RangeScan"), "{without}");
    assert!(without.contains("IndexScan"), "{without}");
    let no_context = explain(&a, "1", None);
    assert!(!no_context.is_empty());
    // One operator per line, children indented below their parent.
    assert!(with_index.lines().count() > 1);
    assert!(with_index.lines().skip(1).all(|l| l.starts_with("  ")));
}

#[test]
fn explain_runs_nothing() {
    let (_dir, engine) = setup();
    let a = engine.session("admin");
    // A query that fails when run (XPDY0002: no context item) still has
    // a plan.
    let failing = request("//x", None);
    assert!(a.execute(&failing, &CancelToken::new()).is_err());
    assert!(!a.explain(&failing).unwrap().is_empty());
}

#[test]
fn errors_and_permissions_are_those_of_running() {
    let (_dir, engine) = setup();
    let a = engine.session("admin");
    let e = a.explain(&request("1 +", None)).unwrap_err();
    assert_eq!(e.code.local_name, "XPST0003");
    a.create_user("u", PASSWORD).unwrap();
    let u = engine.session("u");
    let e = u
        .explain(&request("//entry", Some("idx/1.xml")))
        .unwrap_err();
    assert_eq!(e.code.local_name, "PERM0001", "{e:?}");
    // Without a context document there is nothing to protect.
    assert!(u.explain(&request("1", None)).is_ok());
}
