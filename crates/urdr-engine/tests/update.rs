//! Update queries on stored documents (U-04): an XQuery Update query
//! changes exactly the nodes it targets, saves each changed document as a
//! new version with its indexes, all or nothing, and needs `write`.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, FullTextDef, Grant, KeyField,
    KeyType, Privilege, QueryRequest, ScramCredential, Session, StoreMode,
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

/// A stored document keeps exactly one root element (decision
/// `one-root`); a copy the query made may have any content.
#[test]
fn an_update_leaves_a_stored_document_one_root() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    store(&s, "c/1.xml", "<!--a--><r><e/></r>");
    let xml = text(&s, "c/1.xml");
    store(&s, "c/2.xml", "<r><e/></r>");
    let v = version(&s, "c/1.xml");
    for (query, says) in [
        ("delete node /r", "without a root element"),
        ("replace node /r with ()", "without a root element"),
        ("replace node /r with <!--x-->", "without a root element"),
        ("delete node /node()", "without a root element"),
        ("insert node <s/> after /r", "with 2 root elements"),
        ("insert node <s/> as first into /", "with 2 root elements"),
        (
            "replace node /r with (<a/>, <b/>, <c/>)",
            "with 3 root elements",
        ),
        ("insert node text { 'x' } before /r", "with text outside"),
        ("insert node text { ' ' } into /", "with text outside"),
        // The other document is not changed either.
        (
            "delete node doc('d/c/2.xml')//e, delete node /r",
            "/d/c/1.xml without a root element",
        ),
        (
            "delete node /r, urdr:rename-document('d/c/1.xml', 'd/c/9.xml')",
            "without a root",
        ),
    ] {
        let e = run(&s, query, Some("c/1.xml")).unwrap_err();
        assert_eq!(e.code.to_string(), "urdr:DOC0001", "{query}: {e:?}");
        assert!(e.message.contains(says), "{query}: {}", e.message);
        assert_eq!(text(&s, "c/1.xml"), xml, "{query}");
        assert_eq!(version(&s, "c/1.xml"), v, "{query}");
        assert_eq!(text(&s, "c/2.xml"), "<r><e/></r>", "{query}");
    }
    for (query, want) in [
        ("replace node /r with <s><e/></s>", "<!--a--><s><e/></s>"),
        ("insert node <t/> before /s, delete node /s", "<!--a--><t/>"),
        (
            "insert node <?p q?> after /t, delete node /comment()",
            "<t/><?p q?>",
        ),
        ("rename node /t as 'r'", "<r/><?p q?>"),
    ] {
        assert_eq!(run(&s, query, Some("c/1.xml")).unwrap().1, 1, "{query}");
        let now = text(&s, "c/1.xml").replace('\n', "");
        assert_eq!(now, want, "{query}");
    }
    // A document that is deleted or replaced needs no root before that.
    let r = run(
        &s,
        "delete node /r, fn:put(<new/>, 'd/c/1.xml')",
        Some("c/1.xml"),
    );
    assert_eq!(r.unwrap().1, 1);
    assert_eq!(text(&s, "c/1.xml"), "<new/>");
    // What the query made itself may have any content.
    let copy = "copy $c := (/) modify delete node $c/new return count($c/node())";
    assert_eq!(run(&s, copy, Some("c/1.xml")).unwrap().0, ["0"]);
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
    // Documents of a second database, also by fn:put or the document
    // functions.
    for q in [
        "insert node <a/> into doc('/d/c/1.xml')/r, put(<a/>, 'e/c/2.xml')",
        "urdr:delete-document('e/c/1.xml'), put(<a/>, 'd/c/2.xml')",
        "urdr:rename-document('d/c/1.xml', 'e/c/2.xml')",
    ] {
        assert_eq!(code(run(&s, q, None)), "urdr:TXN0002", "{q}");
    }
    assert_eq!(text(&s, "c/1.xml"), "<r/>");
}

fn missing(s: &Session, path: &str) -> String {
    code(s.retrieve_document("d", path))
}

#[test]
fn put_stores_documents() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    store(
        &s,
        "c/1.xml",
        r#"<r xmlns:p="urn:p"><p:e n="1">a</p:e></r>"#,
    );
    // A new document, from a node the query made; every way of naming it.
    for (i, uri) in ["d/c/n1.xml", "/d/c/n2.xml", "urdr:/d/c/n3.xml"]
        .iter()
        .enumerate()
    {
        let q = format!("put(<a n='{i}'>new</a>, '{uri}')");
        assert_eq!(run(&s, &q, None).unwrap(), (vec![], 1));
        let path = format!("c/n{}.xml", i + 1);
        assert_eq!(text(&s, &path), format!(r#"<a n="{i}">new</a>"#));
    }
    // A stored node as the updates leave it, while its own document
    // changes too; an element keeps the namespaces it uses.
    let (_, changed) = run(
        &s,
        "insert node <x/> into /r,
         put(/r/*:e, 'd/c/e.xml'),
         put(/, 'd/c/copy.xml')",
        Some("c/1.xml"),
    )
    .unwrap();
    assert_eq!(changed, 3);
    assert_eq!(
        text(&s, "c/1.xml"),
        r#"<r xmlns:p="urn:p"><p:e n="1">a</p:e><x/></r>"#
    );
    assert_eq!(text(&s, "c/copy.xml"), text(&s, "c/1.xml"));
    assert_eq!(text(&s, "c/e.xml"), r#"<p:e xmlns:p="urn:p" n="1">a</p:e>"#);
    // Over an existing document: a new document in its place.
    let v = version(&s, "c/n1.xml");
    run(&s, "put(document { <b/> }, 'd/c/n1.xml')", None).unwrap();
    assert_eq!(text(&s, "c/n1.xml"), "<b/>");
    assert_ne!(version(&s, "c/n1.xml"), v);
    // The new document is indexed like any other.
    assert_eq!(
        run(&s, "count(collection('d/c')//b)", None).unwrap().0,
        ["1"]
    );

    s.create_collection("d", "c/sub").unwrap();
    let v1 = version(&s, "c/1.xml");
    for (q, want) in [
        // No such collection; changes nothing else either.
        (
            "insert node <y/> into /r, put(<a/>, 'd/none/a.xml')",
            "urdr:RES0001",
        ),
        // Not a document's name.
        ("put(<a/>, 'd')", "err:FOUP0002"),
        ("put(<a/>, 'd/c')", "err:FOUP0002"),
        // A collection's name.
        ("put(<a/>, 'd/c/sub')", "urdr:RES0002"),
        ("put(<a/>, 'a b')", "err:FOUP0002"),
        // One document, named twice.
        (
            "put(<a/>, 'd/c/t.xml'), put(<b/>, '/d/c/t.xml')",
            "err:XUDY0031",
        ),
        // Only document and element nodes.
        ("put(text { 'x' }, 'd/c/t.xml')", "err:FOUP0001"),
    ] {
        assert_eq!(code(run(&s, q, Some("c/1.xml"))), want, "{q}");
    }
    assert_eq!(version(&s, "c/1.xml"), v1);
    assert_eq!(missing(&s, "c/t.xml"), "urdr:RES0001");
}

#[test]
fn documents_are_deleted_and_renamed() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    s.create_collection("d", "other").unwrap();
    let num = vec![KeyField {
        expr: "@n".into(),
        ty: KeyType::Double,
    }];
    s.create_index("d", "other", "num", "//e", num).unwrap();
    for i in 1..=4 {
        store(
            &s,
            &format!("c/{i}.xml"),
            &format!(r#"<r><e n="{i}"/></r>"#),
        );
    }
    let (v2, v3) = (version(&s, "c/2.xml"), version(&s, "c/3.xml"));
    let (_, changed) = run(
        &s,
        "urdr:delete-document('d/c/1.xml'),
         urdr:rename-document('/d/c/2.xml', 'd/c/two.xml'),
         urdr:rename-document('d/c/3.xml', 'd/other/three.xml')",
        None,
    )
    .unwrap();
    assert_eq!(changed, 3);
    assert_eq!(missing(&s, "c/1.xml"), "urdr:RES0001");
    assert_eq!(missing(&s, "c/2.xml"), "urdr:RES0001");
    assert_eq!(missing(&s, "c/3.xml"), "urdr:RES0001");
    // A renamed document keeps its version, and its new collection's
    // indexes find it.
    assert_eq!(version(&s, "c/two.xml"), v2);
    assert_eq!(version(&s, "other/three.xml"), v3);
    assert_eq!(text(&s, "other/three.xml"), r#"<r><e n="3"/></r>"#);
    for (q, want) in [
        ("count(collection('d/c')//e)", "2"),
        ("count(collection('d/other')//e[@n > 2])", "1"),
        ("count(collection('d/c')//e[@n = 3])", "0"),
    ] {
        assert_eq!(run(&s, q, None).unwrap().0, [want], "{q}");
    }

    // Edits inside a document go with renaming or deleting it.
    let (_, changed) = run(
        &s,
        "insert node <new/> into doc('d/c/4.xml')/r,
         urdr:rename-document('d/c/4.xml', 'd/c/four.xml'),
         delete node doc('d/c/two.xml')//e,
         urdr:delete-document('d/c/two.xml')",
        None,
    )
    .unwrap();
    assert_eq!(changed, 2);
    assert_eq!(text(&s, "c/four.xml"), r#"<r><e n="4"/><new/></r>"#);
    assert_eq!(missing(&s, "c/two.xml"), "urdr:RES0001");

    // Failures change nothing.
    store(&s, "c/5.xml", "<r/>");
    let v5 = version(&s, "c/5.xml");
    for (q, want) in [
        ("urdr:delete-document('d/c/none.xml')", "urdr:RES0001"),
        (
            "urdr:rename-document('d/c/none.xml', 'd/c/x.xml')",
            "urdr:RES0001",
        ),
        (
            "urdr:rename-document('d/c/5.xml', 'd/c/four.xml')",
            "urdr:RES0002",
        ),
        (
            "urdr:rename-document('d/c/5.xml', 'd/none/5.xml')",
            "urdr:RES0001",
        ),
        ("urdr:delete-document('d/c')", "urdr:RES0003"),
        // One document in two document operations (decision U-D6).
        (
            "urdr:delete-document('d/c/5.xml'), urdr:rename-document('d/c/5.xml', 'd/c/6.xml')",
            "urdr:UPD0001",
        ),
        (
            "urdr:delete-document('d/c/5.xml'), put(<a/>, '/d/c/5.xml')",
            "urdr:UPD0001",
        ),
        (
            "urdr:rename-document('d/c/four.xml', 'd/c/6.xml'), put(<a/>, 'd/c/6.xml')",
            "urdr:UPD0001",
        ),
        // Not inside copy ... modify.
        (
            "copy $c := <a/> modify urdr:delete-document('d/c/5.xml') return $c",
            "err:XUDY0037",
        ),
    ] {
        let r = run(
            &s,
            &format!("insert node <z/> into doc('d/c/5.xml')/r, {q}"),
            None,
        );
        let r = if want == "err:XUDY0037" {
            run(&s, q, None)
        } else {
            r
        };
        assert_eq!(code(r), want, "{q}");
        assert_eq!(version(&s, "c/5.xml"), v5, "{q}");
    }
    assert_eq!(text(&s, "c/four.xml"), r#"<r><e n="4"/><new/></r>"#);
}

#[test]
fn document_operations_need_write() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    store(&a, "c/1.xml", "<r/>");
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
    for q in [
        "put(<a/>, 'd/c/2.xml')",
        "urdr:delete-document('d/c/1.xml')",
        "urdr:rename-document('d/c/1.xml', 'd/c/2.xml')",
    ] {
        assert_eq!(code(run(&u, q, None)), "urdr:PERM0001", "{q}");
    }
    assert_eq!(text(&a, "c/1.xml"), "<r/>");
    assert_eq!(missing(&a, "c/2.xml"), "urdr:RES0001");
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

/// An update whose targets an index scan finds still changes the whole
/// stored document: the document is read whole for it, not just the
/// scan's hits and their ancestors (decision `partial-reads`), which
/// would save a version without the rest of the document.
#[test]
fn updates_through_index_scans_keep_the_whole_document() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let xml = "<r><a>one</a><b><c>two</c><d>three</d></b><e>four</e></r>";
    let cases = [
        (
            "replace value of node doc('d/c/t.xml')//c with 'X'",
            "<r><a>one</a><b><c>X</c><d>three</d></b><e>four</e></r>",
        ),
        (
            "replace node doc('d/c/t.xml')//c with <x>X</x>",
            "<r><a>one</a><b><x>X</x><d>three</d></b><e>four</e></r>",
        ),
        (
            "insert node <x/> after doc('d/c/t.xml')//c",
            "<r><a>one</a><b><c>two</c><x/><d>three</d></b><e>four</e></r>",
        ),
        (
            "insert node <x/> into doc('d/c/t.xml')//c",
            "<r><a>one</a><b><c>two<x/></c><d>three</d></b><e>four</e></r>",
        ),
        (
            "delete node doc('d/c/t.xml')//c",
            "<r><a>one</a><b><d>three</d></b><e>four</e></r>",
        ),
        (
            "rename node doc('d/c/t.xml')//c as 'x'",
            "<r><a>one</a><b><x>two</x><d>three</d></b><e>four</e></r>",
        ),
        (
            "for $c in collection('d/c')//c return replace value of node $c with 'X'",
            "<r><a>one</a><b><c>X</c><d>three</d></b><e>four</e></r>",
        ),
        (
            "declare updating function local:f($n) { delete node $n };
             local:f(doc('d/c/t.xml')//c)",
            "<r><a>one</a><b><d>three</d></b><e>four</e></r>",
        ),
    ];
    for (query, want) in cases {
        store(&s, "c/t.xml", xml);
        let (_, changed) = run(&s, query, None).unwrap();
        assert_eq!(changed, 1, "{query}");
        assert_eq!(text(&s, "c/t.xml"), want, "{query}");
    }
}

/// A copy of a node an index scan finds is changed and returned whole,
/// and the stored document stays as it was.
#[test]
fn copies_of_index_scan_hits_change_nothing_stored() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let xml = "<r><a>one</a><b><c>two<y/></c><d>three</d></b><e>four</e></r>";
    store(&s, "c/t.xml", xml);
    let v = version(&s, "c/t.xml");
    let (items, changed) = run(
        &s,
        "copy $c := doc('d/c/t.xml')//c modify delete node $c/y return $c",
        None,
    )
    .unwrap();
    assert_eq!(items, vec!["<c>two</c>".to_owned()]);
    assert_eq!(changed, 0);
    assert_eq!(text(&s, "c/t.xml"), xml);
    assert_eq!(version(&s, "c/t.xml"), v);
}

/// Updates written through variables bound to the document source or to
/// paths from it, which the planner puts back into the paths so that the
/// index answers them, still change the whole stored document.
#[test]
fn updates_through_bound_sources_keep_the_whole_document() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let xml = "<r><a>one</a><b><c>two</c><d>three</d></b><e>four</e></r>";
    let replaced = "<r><a>one</a><b><c>X</c><d>three</d></b><e>four</e></r>";
    let deleted = "<r><a>one</a><b><d>three</d></b><e>four</e></r>";
    let cases = [
        (
            "let $c := collection('d/c') return replace value of node $c//c with 'X'",
            replaced,
        ),
        (
            "let $d := doc('d/c/t.xml') let $n := $d//c return delete node $n",
            deleted,
        ),
        (
            "declare variable $c := collection('d/c'); \
             for $n in $c//c return replace value of node $n with 'X'",
            replaced,
        ),
        (
            "declare updating function local:f($c) { delete node $c//c }; \
             local:f(collection('d/c'))",
            deleted,
        ),
        (
            "for $d in collection('d/c') return delete node $d//c",
            deleted,
        ),
    ];
    for (query, want) in cases {
        store(&s, "c/t.xml", xml);
        let (_, changed) = run(&s, query, None).unwrap();
        assert_eq!(changed, 1, "{query}");
        assert_eq!(text(&s, "c/t.xml"), want, "{query}");
    }
}

/// An edited document keeps its place among the others' index entries, and
/// what is kept of it between requests (its tree, by its version) is never
/// what it held before (decision `document-versions`).
#[test]
fn an_edited_document_is_read_and_found_as_it_is_now() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let num = vec![KeyField {
        expr: "@n".into(),
        ty: KeyType::Double,
    }];
    s.create_index("d", "c", "num", "//e", num).unwrap();
    s.create_fulltext_index("d", "c", "text", FullTextDef::elements("e"))
        .unwrap();
    for i in 1..=3 {
        store(
            &s,
            &format!("c/{i}.xml"),
            &format!(r#"<r><e n="{i}">common start{i}</e><f>keep</f></r>"#),
        );
    }
    let all = |q: &str| run(&s, q, None).unwrap().0.join("");
    let found = |word: &str| {
        all(&format!(
            "string-join(ft:search(collection('/d/c')//e, '{word}') \
             ! substring-after(document-uri(root(.)), '/c/') => sort(), ' ')"
        ))
    };
    let mut before = version(&s, "c/1.xml");
    for round in 0..5 {
        // Read whole, twice, so that its tree is kept.
        for _ in 0..2 {
            assert_eq!(all("string(doc('/d/c/1.xml')/r/f)"), "keep");
        }
        let (_, changed) = run(
            &s,
            &format!(
                "replace value of node /r/e[1] with 'common edit{round}', \
                 replace value of node /r/e[1]/@n with '{}', \
                 insert node <e n='{}'>extra{round}</e> into /r",
                10 + round,
                20 + round
            ),
            Some("c/1.xml"),
        )
        .unwrap();
        assert_eq!(changed, 1);
        let now = version(&s, "c/1.xml");
        assert_ne!(now, before);
        before = now;
        assert_eq!(
            all("string(doc('/d/c/1.xml')/r/e[1])"),
            format!("common edit{round}")
        );
        assert_eq!(found("common"), "1.xml 2.xml 3.xml");
        assert_eq!(found(&format!("edit{round}")), "1.xml");
        assert_eq!(found(&format!("extra{round}")), "1.xml");
        assert_eq!(found("start1"), "");
        if round > 0 {
            assert_eq!(found(&format!("edit{}", round - 1)), "");
        }
        assert_eq!(
            all("string-join(collection('/d/c')//e[@n >= 2 and @n < 15]/@n => sort(), ' ')"),
            format!("{} 2 3", 10 + round)
        );
        assert_eq!(
            all("count(collection('/d/c')//e)"),
            format!("{}", 4 + round)
        );
    }
}

/// Who read a document before an update query changed it cannot store
/// over the change, though the document kept its ID.
#[test]
fn a_store_over_an_update_is_refused() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    store(&s, "c/1.xml", "<r><e>a</e></r>");
    let (_, read) = s.retrieve_document_versioned("d", "c/1.xml").unwrap();
    run(&s, "replace value of node /r/e with 'b'", Some("c/1.xml")).unwrap();
    let mine = b"<r><e>mine</e></r>".to_vec();
    let refused = s.store_document_if("d", "c/1.xml", StoreMode::Replace, mine, Some(&read));
    assert_eq!(code(refused), "urdr:RES0004");
    let deleted = s.delete_document_if("d", "c/1.xml", Some(&read));
    assert_eq!(code(deleted), "urdr:RES0004");
    assert_eq!(text(&s, "c/1.xml"), "<r><e>b</e></r>");
    // A transaction that began before an update sees the document as it
    // was, and cannot change it.
    let t = s.begin("d").unwrap();
    assert_eq!(
        t.retrieve_document("c/1.xml").unwrap().to_vec(),
        b"<r><e>b</e></r>"
    );
    run(&s, "replace value of node /r/e with 'c'", Some("c/1.xml")).unwrap();
    assert_eq!(
        t.retrieve_document("c/1.xml").unwrap().to_vec(),
        b"<r><e>b</e></r>"
    );
    let late = t.execute(
        &request("replace value of node /r/e with 'late'", Some("c/1.xml")),
        &CancelToken::new(),
    );
    assert_eq!(code(late.map(|_| ())), "urdr:TXN0001");
    assert_eq!(text(&s, "c/1.xml"), "<r><e>c</e></r>");
}
