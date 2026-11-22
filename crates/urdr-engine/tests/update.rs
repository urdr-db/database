//! Update queries on stored documents (U-04): an XQuery Update query
//! changes exactly the nodes it targets, saves each changed document as a
//! new version with its indexes, all or nothing, and needs `write`.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, Grant, KeyField, KeyType,
    Privilege, QueryRequest, ScramCredential, Session, StoreMode,
};

const PASSWORD: &str = "a long enough password";

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    (dir, engine)
}

fn store(s: &Session, path: &str, xml: &str) {
    s.store_document("d", path, StoreMode::Upsert, xml.as_bytes().to_vec())
        .unwrap();
}

fn text(s: &Session, path: &str) -> String {
    String::from_utf8(s.retrieve_document("d", path).unwrap().to_vec()).unwrap()
}

fn version(s: &Session, path: &str) -> String {
    s.retrieve_document_versioned("d", path)
        .unwrap()
        .1
        .as_str()
        .to_owned()
}

fn request(query: &str, context: Option<&str>) -> QueryRequest {
    QueryRequest {
        query: query.into(),
        context: context.map(|p| DocumentRef {
            database: "d".into(),
            path: p.into(),
        }),
        ..QueryRequest::default()
    }
}

/// Runs `query`; returns its items and how many documents it changed.
fn run(s: &Session, query: &str, context: Option<&str>) -> Result<(Vec<String>, u64), EngineError> {
    let done = s.execute_update(&request(query, context), &CancelToken::new())?;
    let items = done
        .items
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect();
    Ok((items, done.documents_changed))
}

fn code<T: std::fmt::Debug>(r: Result<T, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

#[test]
fn an_update_changes_exactly_its_targets() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    store(&s, "c/1.xml", r#"<r><e n="1">a</e><f>b</f><k>keep</k></r>"#);
    store(&s, "c/2.xml", "<r><e>x</e></r>");
    let (v1, v2) = (version(&s, "c/1.xml"), version(&s, "c/2.xml"));
    let (items, changed) = run(
        &s,
        r#"insert node <g>z</g> after /r/e,
           rename node /r/f as "h",
           replace value of node /r/e/@n with "2",
           delete node /r/k"#,
        Some("c/1.xml"),
    )
    .unwrap();
    assert!(items.is_empty());
    assert_eq!(changed, 1);
    assert_eq!(
        text(&s, "c/1.xml"),
        r#"<r><e n="2">a</e><g>z</g><h>b</h></r>"#
    );
    assert_ne!(version(&s, "c/1.xml"), v1);
    // The other document is untouched.
    assert_eq!(text(&s, "c/2.xml"), "<r><e>x</e></r>");
    assert_eq!(version(&s, "c/2.xml"), v2);

    // A query without updates changes nothing.
    let v = version(&s, "c/1.xml");
    assert_eq!(
        run(&s, "count(//e)", Some("c/1.xml")).unwrap(),
        (vec!["1".into()], 0)
    );
    assert_eq!(version(&s, "c/1.xml"), v);
    // Several documents change together; each update sees the documents
    // as the query read them.
    let (_, changed) = run(
        &s,
        "for $d in (doc('/d/c/1.xml'), doc('/d/c/2.xml'))
         return insert node <n>{count($d//*)}</n> into $d/r",
        None,
    )
    .unwrap();
    assert_eq!(changed, 2);
    assert_eq!(text(&s, "c/2.xml"), "<r><e>x</e><n>2</n></r>");
    assert_eq!(
        text(&s, "c/1.xml"),
        r#"<r><e n="2">a</e><g>z</g><h>b</h><n>4</n></r>"#
    );

    // Updates of nodes the query made itself change nothing stored.
    let v = version(&s, "c/1.xml");
    let (_, changed) = run(
        &s,
        "copy $c := /r modify delete node $c/e return count($c/e)",
        Some("c/1.xml"),
    )
    .unwrap();
    assert_eq!(changed, 0);
    assert_eq!(version(&s, "c/1.xml"), v);
}

#[test]
fn indexes_match_a_fresh_store() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    s.create_collection("d", "fresh").unwrap();
    let num = || {
        vec![KeyField {
            expr: "@n".into(),
            ty: KeyType::Double,
        }]
    };
    for c in ["c", "fresh"] {
        s.create_index("d", c, "num", "//e", num()).unwrap();
    }
    store(
        &s,
        "c/1.xml",
        r#"<r><e n="1">alpha</e><e n="2">beta</e><x><e n="3">gamma</e></x></r>"#,
    );
    run(
        &s,
        r#"delete node //e[@n = "2"],
           replace value of node //e[@n = "3"]/@n with "7",
           insert node <e n="5">delta</e> into /r/x,
           replace value of node //e[@n = "1"] with "omega""#,
        Some("c/1.xml"),
    )
    .unwrap();
    let updated = text(&s, "c/1.xml");
    store(&s, "fresh/1.xml", &updated);
    // Path, value and range index answers, on the updated document and on
    // a fresh copy of it.
    for q in [
        "count(//e)",
        "string-join(//e, ',')",
        "count(//e[. = 'omega'])",
        "count(//e[. = 'alpha'])",
        "count(//e[. = 'beta'])",
        "string-join(//e[@n > 4]/@n, ',')",
        "string-join(//e[@n = 3]/@n, ',')",
        "count(//x/e)",
    ] {
        let got = run(&s, q, Some("c/1.xml")).unwrap().0;
        let want = run(&s, q, Some("fresh/1.xml")).unwrap().0;
        assert_eq!(got, want, "{q}");
    }
    assert_eq!(
        run(&s, "string-join(//e[@n > 4]/@n, ',')", Some("c/1.xml"))
            .unwrap()
            .0,
        ["7,5"]
    );
}

#[test]
fn a_failing_update_changes_nothing() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    // A key expression that fails on `n="1"` (a string compared with an
    // integer) refuses that document when it is saved.
    let failing = vec![KeyField {
        expr: "@n eq 1".into(),
        ty: KeyType::Boolean,
    }];
    s.create_index("d", "c", "t", "//entry", failing).unwrap();
    store(&s, "c/1.xml", "<r/>");
    store(&s, "c/2.xml", "<r/>");
    let (v1, v2) = (version(&s, "c/1.xml"), version(&s, "c/2.xml"));
    let r = run(
        &s,
        "insert node <entry/> into doc('/d/c/1.xml')/r,
         insert node <entry n='1'/> into doc('/d/c/2.xml')/r",
        None,
    );
    assert_eq!(code(r), "urdr:INDX0001");
    assert_eq!(
        (version(&s, "c/1.xml"), version(&s, "c/2.xml")),
        (v1.clone(), v2)
    );
    assert_eq!(text(&s, "c/1.xml"), "<r/>");

    // Errors of the update list itself (two renames of one node).
    let r = run(
        &s,
        "rename node /r as 'a', rename node /r as 'b'",
        Some("c/1.xml"),
    );
    assert_eq!(code(r), "err:XUDY0015");
    // And of the query, after an update expression ran.
    let r = run(&s, "(delete node /r/*, error())", Some("c/1.xml"));
    assert_eq!(code(r), "err:FOER0000");
    assert_eq!(version(&s, "c/1.xml"), v1);
}

#[test]
fn updates_need_write() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    store(&a, "c/1.xml", "<r><e/></r>");
    a.create_user("u", PASSWORD).unwrap();
    a.create_role("readers").unwrap();
    a.add_role("u", "readers").unwrap();
    a.grant(
        "readers",
        Grant::Database {
            database: "d".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let u = engine.session("u");
    let v = version(&a, "c/1.xml");
    assert_eq!(run(&u, "count(//e)", Some("c/1.xml")).unwrap().0, ["1"]);
    let r = run(&u, "delete node //e", Some("c/1.xml"));
    assert_eq!(code(r), "urdr:PERM0001");
    assert_eq!(version(&a, "c/1.xml"), v);
    a.grant(
        "readers",
        Grant::Database {
            database: "d".into(),
            privilege: Privilege::Write,
        },
    )
    .unwrap();
    assert_eq!(run(&u, "delete node //e", Some("c/1.xml")).unwrap().1, 1);
    assert_eq!(text(&a, "c/1.xml"), "<r/>");
}

#[test]
fn updates_stay_in_one_database_and_out_of_explain() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    s.create_database("e").unwrap();
    s.create_collection("e", "c").unwrap();
    store(&s, "c/1.xml", "<r/>");
    s.store_document("e", "c/1.xml", StoreMode::Create, b"<r/>".to_vec())
        .unwrap();
    let r = run(
        &s,
        "insert node <a/> into doc('/d/c/1.xml')/r, insert node <a/> into doc('/e/c/1.xml')/r",
        None,
    );
    assert_eq!(code(r), "urdr:TXN0002");
    assert_eq!(text(&s, "c/1.xml"), "<r/>");
    // EXPLAIN plans an update without running it.
    let v = version(&s, "c/1.xml");
    let plan = s
        .explain(&request("delete node /r", Some("c/1.xml")))
        .unwrap();
    assert!(!plan.is_empty());
    assert_eq!(version(&s, "c/1.xml"), v);
    // fn:put to a database comes later.
    let r = run(&s, "put(<a/>, 'urdr:/d/c/2.xml')", None);
    assert_eq!(code(r), "urdr:NIMP0001");
}

#[test]
fn index_keys_cannot_update() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let updating = vec![KeyField {
        expr: "delete node .".into(),
        ty: KeyType::Boolean,
    }];
    assert_eq!(
        code(s.create_index("d", "c", "t", "//e", updating)),
        "urdr:INDX0001"
    );
}
