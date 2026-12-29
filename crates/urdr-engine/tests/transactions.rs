//! Multi-step transactions (U-05): several stores, deletions and queries
//! on one database that commit together or not at all.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, FullTextDef, Grant, KeyField,
    KeyType, Privilege, QueryRequest, ScramCredential, Session, StoreMode, Transaction,
};

const PASSWORD: &str = "a long enough password";

fn engine_with(idle: Option<Duration>) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let mut engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
    if let Some(idle) = idle {
        engine = engine.with_transaction_timeout(idle);
    }
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    a.create_database("e").unwrap();
    a.create_collection("e", "c").unwrap();
    (dir, engine)
}

fn engine() -> (tempfile::TempDir, Engine) {
    engine_with(None)
}

fn store(s: &Session, path: &str, xml: &str) {
    s.store_document("d", path, StoreMode::Upsert, xml.as_bytes().to_vec())
        .unwrap();
}

fn text(s: &Session, path: &str) -> Result<String, String> {
    s.retrieve_document("d", path)
        .map(|d| String::from_utf8(d.to_vec()).unwrap())
        .map_err(|e| e.code.to_string())
}

fn t_text(t: &Transaction, path: &str) -> Result<String, String> {
    t.retrieve_document(path)
        .map(|d| String::from_utf8(d.to_vec()).unwrap())
        .map_err(|e| e.code.to_string())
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

fn items(r: Result<urdr_engine::Executed, EngineError>) -> Result<Vec<String>, String> {
    r.map(|done| {
        done.items
            .map(|i| String::from_utf8(i.unwrap().data).unwrap())
            .collect()
    })
    .map_err(|e| e.code.to_string())
}

fn t_query(t: &Transaction, q: &str) -> Result<Vec<String>, String> {
    items(t.execute(&request(q, None), &CancelToken::new()))
}

fn query(s: &Session, q: &str) -> Vec<String> {
    items(s.execute_update(&request(q, None), &CancelToken::new())).unwrap()
}

fn code<T: std::fmt::Debug>(r: Result<T, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

#[test]
fn a_commit_shows_every_step_at_once() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    store(&s, "c/old.xml", "<r><e/></r>");
    store(&s, "c/gone.xml", "<r/>");
    let t = s.begin("d").unwrap();
    assert_eq!(t.database(), "d");
    t.store_document("c/new.xml", StoreMode::Create, b"<r><e/><e/></r>".to_vec())
        .unwrap();
    t.delete_document("c/gone.xml").unwrap();
    let changed = t
        .execute(
            &request("insert node <e/> into doc('d/c/old.xml')/r", None),
            &CancelToken::new(),
        )
        .unwrap()
        .documents_changed;
    assert_eq!(changed, 1);
    // The transaction sees its own steps; nobody else does yet.
    assert_eq!(t_text(&t, "c/new.xml").unwrap(), "<r><e/><e/></r>");
    assert_eq!(t_text(&t, "c/gone.xml").unwrap_err(), "urdr:RES0001");
    assert_eq!(t_text(&t, "c/old.xml").unwrap(), "<r><e/><e/></r>");
    assert_eq!(t_query(&t, "count(collection('d/c')//e)").unwrap(), ["4"]);
    assert_eq!(text(&s, "c/new.xml").unwrap_err(), "urdr:RES0001");
    assert_eq!(text(&s, "c/gone.xml").unwrap(), "<r/>");
    assert_eq!(query(&s, "count(collection('d/c')//e)"), ["1"]);
    t.commit().unwrap();
    assert_eq!(text(&s, "c/new.xml").unwrap(), "<r><e/><e/></r>");
    assert_eq!(text(&s, "c/gone.xml").unwrap_err(), "urdr:RES0001");
    assert_eq!(query(&s, "count(collection('d/c')//e)"), ["4"]);
}

#[test]
fn a_rollback_or_a_drop_leaves_nothing() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    store(&s, "c/1.xml", "<r/>");
    for finish in ["rollback", "drop"] {
        let t = s.begin("d").unwrap();
        t.store_document("c/2.xml", StoreMode::Create, b"<n/>".to_vec())
            .unwrap();
        t.delete_document("c/1.xml").unwrap();
        if finish == "rollback" {
            t.rollback().unwrap();
        } else {
            drop(t);
        }
        assert_eq!(text(&s, "c/1.xml").unwrap(), "<r/>", "{finish}");
        assert_eq!(text(&s, "c/2.xml").unwrap_err(), "urdr:RES0001", "{finish}");
    }
}

#[test]
fn open_transactions_see_their_own_snapshot() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    // Indexes of every kind, which two transactions write to at once.
    let key = vec![KeyField {
        expr: ".".into(),
        ty: KeyType::String { collation: None },
    }];
    s.create_index("d", "c", "k", "/*", key).unwrap();
    s.create_fulltext_index("d", "c", "t", FullTextDef::elements("x"))
        .unwrap();
    store(&s, "c/a.xml", "<a>1</a>");
    let t1 = s.begin("d").unwrap();
    let t2 = s.begin("d").unwrap();
    // Different documents of one collection: no conflict.
    t1.store_document("c/x.xml", StoreMode::Create, b"<x>one</x>".to_vec())
        .unwrap();
    t2.store_document("c/y.xml", StoreMode::Create, b"<y>two</y>".to_vec())
        .unwrap();
    assert_eq!(t_text(&t2, "c/x.xml").unwrap_err(), "urdr:RES0001");
    assert_eq!(t_query(&t2, "count(collection('d/c')/*)").unwrap(), ["2"]);
    t1.store_document("c/a.xml", StoreMode::Replace, b"<a>2</a>".to_vec())
        .unwrap();
    t1.commit().unwrap();
    // t2 still reads the snapshot it began with.
    assert_eq!(t_text(&t2, "c/a.xml").unwrap(), "<a>1</a>");
    assert_eq!(t_text(&t2, "c/x.xml").unwrap_err(), "urdr:RES0001");
    assert_eq!(t_query(&t2, "string(doc('d/c/a.xml'))").unwrap(), ["1"]);
    t2.commit().unwrap();
    assert_eq!(
        query(&s, "string-join(collection('d/c')/*, ',')"),
        ["2,one,two"]
    );
    assert_eq!(query(&s, "count(collection('d/c')/*[. = 'two'])"), ["1"]);
    assert_eq!(
        query(&s, "count(ft:search(collection('d/c')//x, 'one'))"),
        ["1"]
    );
}

#[test]
fn a_transaction_lists_its_own_snapshot() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    store(&s, "c/a.xml", "<a/>");
    store(&s, "c/gone.xml", "<gone/>");
    let t = s.begin("d").unwrap();
    // Others change the database after the transaction began.
    s.create_collection("d", "later").unwrap();
    store(&s, "c/b.xml", "<b/>");
    s.delete_document("d", "c/gone.xml").unwrap();
    // The transaction's own store.
    t.store_document("c/mine.xml", StoreMode::Create, b"<m/>".to_vec())
        .unwrap();
    let names = |t: &Transaction| -> Vec<String> {
        t.list("c").unwrap().into_iter().map(|r| r.name).collect()
    };
    assert_eq!(t.collections().unwrap(), ["c"]);
    assert_eq!(names(&t), ["a.xml", "gone.xml", "mine.xml"]);
    assert_eq!(code(t.list("later")), "urdr:RES0001");
    // Outside, the latest committed state.
    assert_eq!(s.collections("d").unwrap(), ["c", "later"]);
    let now: Vec<String> = s
        .list("d", "c")
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(now, ["a.xml", "b.xml"]);
    t.rollback().unwrap();
}

#[test]
fn a_transaction_lists_only_what_its_user_may_read() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    a.create_collection("d", "secret").unwrap();
    store(&a, "c/a.xml", "<a/>");
    a.create_user("reader", PASSWORD).unwrap();
    a.grant_user(
        "reader",
        Grant::Collection {
            database: "d".into(),
            collection: "c".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let r = engine.session("reader");
    let t = r.begin("d").unwrap();
    assert_eq!(t.collections().unwrap(), ["c"]);
    assert_eq!(code(t.list("secret")), "urdr:PERM0001");
    t.rollback().unwrap();
}

#[test]
fn the_second_writer_gets_a_write_conflict() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    store(&s, "c/a.xml", "<a>0</a>");
    let t1 = s.begin("d").unwrap();
    t1.store_document("c/a.xml", StoreMode::Replace, b"<a>1</a>".to_vec())
        .unwrap();
    // A single request.
    assert_eq!(
        code(s.store_document("d", "c/a.xml", StoreMode::Replace, b"<a>s</a>".to_vec())),
        "urdr:TXN0001"
    );
    assert_eq!(
        code(s.execute_update(
            &request("replace value of node /a with 'q'", Some("c/a.xml")),
            &CancelToken::new()
        )),
        "urdr:TXN0001"
    );
    // Another transaction: the step fails and rolls it back.
    let t2 = s.begin("d").unwrap();
    t2.store_document("c/b.xml", StoreMode::Create, b"<b/>".to_vec())
        .unwrap();
    assert_eq!(code(t2.delete_document("c/a.xml")), "urdr:TXN0001");
    assert_eq!(
        code(t2.store_document("c/c.xml", StoreMode::Create, b"<c/>".to_vec())),
        "urdr:TXN0003"
    );
    assert_eq!(code(t2.commit()), "urdr:TXN0003");
    t1.commit().unwrap();
    assert_eq!(text(&s, "c/a.xml").unwrap(), "<a>1</a>");
    assert_eq!(text(&s, "c/b.xml").unwrap_err(), "urdr:RES0001");
    // Once t1 ended, the record is free.
    s.store_document("d", "c/a.xml", StoreMode::Replace, b"<a>2</a>".to_vec())
        .unwrap();
}

#[test]
fn a_step_that_fails_before_writing_keeps_the_transaction() {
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
    let t = a.begin("d").unwrap();
    t.store_document("c/2.xml", StoreMode::Create, b"<two/>".to_vec())
        .unwrap();
    for (got, want) in [
        (code(t.retrieve_document("c/none.xml")), "urdr:RES0001"),
        (code(t.delete_document("c/none.xml")), "urdr:RES0001"),
        (
            code(t.store_document("c/2.xml", StoreMode::Create, b"<x/>".to_vec())),
            "urdr:RES0002",
        ),
        (
            code(t.store_document("c/3.xml", StoreMode::Create, b"<x>".to_vec())),
            "urdr:DOC0001",
        ),
        (
            code(t.execute(
                &request("(delete node //r, error())", Some("c/1.xml")),
                &CancelToken::new(),
            )),
            "err:FOER0000",
        ),
        // Updates of another database.
        (
            code(t.execute(
                &request("put(<a/>, 'e/c/1.xml')", None),
                &CancelToken::new(),
            )),
            "urdr:TXN0002",
        ),
    ] {
        assert_eq!(got, want);
    }
    t.commit().unwrap();
    assert_eq!(text(&a, "c/2.xml").unwrap(), "<two/>");
    assert_eq!(text(&a, "c/1.xml").unwrap(), "<r/>");

    // Steps are checked against the user's own privileges, and a
    // transaction is only its user's.
    let u = engine.session("u");
    let t = u.begin("d").unwrap();
    assert_eq!(t_text(&t, "c/1.xml").unwrap(), "<r/>");
    assert_eq!(
        code(t.store_document("c/4.xml", StoreMode::Create, b"<x/>".to_vec())),
        "urdr:PERM0001"
    );
    t.rollback().unwrap();
}

#[test]
fn an_idle_transaction_is_rolled_back() {
    // The steps come five times as often as the timeout: a loaded CI
    // runner (macOS) oversleeps 100 ms, and a timeout of only twice that
    // was passed between steps that were never idle that long.
    let (_dir, engine) = engine_with(Some(Duration::from_millis(500)));
    let s = engine.session("admin");
    let t = s.begin("d").unwrap();
    t.store_document("c/1.xml", StoreMode::Create, b"<r/>".to_vec())
        .unwrap();
    // Busy is not idle: together the steps take longer than the timeout.
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(100));
        t_text(&t, "c/1.xml").unwrap();
    }
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(t_text(&t, "c/1.xml").unwrap_err(), "urdr:TXN0003");
    assert_eq!(code(t.commit()), "urdr:TXN0003");
    assert_eq!(text(&s, "c/1.xml").unwrap_err(), "urdr:RES0001");
    // Its records are free again.
    store(&s, "c/1.xml", "<r/>");
}

#[test]
fn an_open_transaction_holds_off_compaction() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let t = s.begin("d").unwrap();
    assert!(s.compact_database("d").is_err());
    t.rollback().unwrap();
    s.compact_database("d").unwrap();
}

/// Threads move amounts between accounts, one document each, in
/// multi-step transactions (read both, then write both), retrying on a
/// write conflict, while readers check that every snapshot holds the
/// same total. A lost update or a torn snapshot would change the total.
#[test]
fn concurrent_transfers_keep_the_total() {
    const ACCOUNTS: usize = 6;
    const START: i64 = 100;
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    for i in 0..ACCOUNTS {
        store(&s, &format!("c/{i}.xml"), &format!("<b>{START}</b>"));
    }
    let total = || {
        let t = s.begin("d").unwrap();
        let sum: i64 = (0..ACCOUNTS)
            .map(|i| {
                let x = t_text(&t, &format!("c/{i}.xml")).unwrap();
                x.trim_start_matches("<b>")
                    .trim_end_matches("</b>")
                    .parse::<i64>()
                    .unwrap()
            })
            .sum();
        t.rollback().unwrap();
        sum
    };
    let workers: Vec<_> = (0..4u64)
        .map(|w| {
            let engine = engine.clone();
            std::thread::spawn(move || {
                let s = engine.session("admin");
                let mut done = 0;
                let mut conflicts = 0;
                let mut n = w;
                while done < 15 {
                    n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    let from = (n >> 33) as usize % ACCOUNTS;
                    let to = (from + 1 + (n >> 40) as usize % (ACCOUNTS - 1)) % ACCOUNTS;
                    let amount = (n >> 50) as i64 % 10 + 1;
                    let t = s.begin("d").unwrap();
                    let read = |i: usize| -> i64 {
                        t_query(&t, &format!("xs:integer(doc('d/c/{i}.xml')/b)")).unwrap()[0]
                            .parse()
                            .unwrap()
                    };
                    let (a, b) = (read(from), read(to));
                    let write = |i: usize, v: i64| {
                        t.store_document(
                            &format!("c/{i}.xml"),
                            StoreMode::Replace,
                            format!("<b>{v}</b>").into_bytes(),
                        )
                    };
                    let wrote = write(from, a - amount).and_then(|_| write(to, b + amount));
                    match wrote {
                        Ok(_) => {
                            t.commit().unwrap();
                            done += 1;
                        }
                        Err(e) if e.code.to_string() == "urdr:TXN0001" => conflicts += 1,
                        Err(e) => panic!("{e:?}"),
                    }
                }
                conflicts
            })
        })
        .collect();
    let mut checks = 0;
    while !workers.iter().all(std::thread::JoinHandle::is_finished) {
        assert_eq!(total(), START * ACCOUNTS as i64);
        checks += 1;
    }
    for w in workers {
        // How many transfers had to start again after a write conflict.
        let _conflicts: u32 = w.join().unwrap();
    }
    assert!(checks > 0);
    assert_eq!(total(), START * ACCOUNTS as i64);
}

/// Sessions raise counters far apart in one large document, each with
/// single updates retried on a write conflict. An update writes only the
/// parts of the document it changes (decision `partial-writes`), and one
/// that finds its entry by an index reads only those (decision
/// `edit-reads`), so two of them touch different parts; still, only one at
/// a time may win, or the loser would build on a version that is gone.
/// Every raise must be there at the end, and every index right.
#[test]
fn updates_of_parts_of_one_document_lose_nothing() {
    const WRITERS: usize = 4;
    const RAISES: usize = 12;
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    s.create_index(
        "d",
        "c",
        "counts",
        "//e",
        vec![KeyField {
            expr: "@n".into(),
            ty: KeyType::String { collation: None },
        }],
    )
    .unwrap();
    let entries: String = (0..4000)
        .map(|i| format!("<e id='{i}' n='0'>text of entry {i}</e>"))
        .collect();
    store(&s, "c/big.xml", &format!("<r>{entries}</r>"));
    let workers: Vec<_> = (0..WRITERS)
        .map(|w| {
            let engine = engine.clone();
            std::thread::spawn(move || {
                let s = engine.session("admin");
                let at = w * 1000 + 500;
                let entry = if w % 2 == 0 {
                    format!("doc('d/c/big.xml')//e[@id = '{at}']")
                } else {
                    format!("/r/e[{at}]")
                };
                let q = format!(
                    "let $e := {entry} return (replace value of node $e/@n with $e/@n + 1, \
                     insert node <x w='{w}'/> after $e)"
                );
                let mut done = 0;
                let mut conflicts = 0;
                while done < RAISES {
                    // The insertions are no `e`, so they move no entry.
                    match s.execute_update(&request(&q, Some("c/big.xml")), &CancelToken::new()) {
                        Ok(_) => done += 1,
                        Err(e) if e.code.to_string() == "urdr:TXN0001" => conflicts += 1,
                        Err(e) => panic!("{e:?}"),
                    }
                }
                conflicts
            })
        })
        .collect();
    let conflicts: usize = workers.into_iter().map(|w| w.join().unwrap()).sum();
    let count = |q: &str| {
        let t = s.begin("d").unwrap();
        let got = t_query(&t, q).unwrap();
        t.rollback().unwrap();
        got
    };
    let all = (WRITERS * RAISES).to_string();
    assert_eq!(
        count("sum(doc('d/c/big.xml')//@n)"),
        [all.as_str()],
        "{conflicts} conflicts"
    );
    assert_eq!(count("count(doc('d/c/big.xml')//x)"), [all.as_str()]);
    let changed = format!("count(doc('d/c/big.xml')//e[@n = '{RAISES}'])");
    assert_eq!(count(&changed), [WRITERS.to_string().as_str()]);
    let r = s.check_indexes("d", &CancelToken::new()).unwrap();
    assert!(r.problems.is_empty(), "{:#?}", r.problems);
}

/// Updates in an open transaction that find their nodes by an index read
/// what the transaction wrote before, and leave with it.
#[test]
fn updates_in_a_transaction_see_the_ones_before() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let entries: String = (0..2000)
        .map(|i| format!("<e id='{i}'>text of entry {i}</e>"))
        .collect();
    store(&s, "c/big.xml", &format!("<r>{entries}</r>"));
    let raise = |t: &Transaction| {
        for q in [
            "insert node <e id='new'>one</e> after doc('d/c/big.xml')//e[@id = '700']",
            "insert node <k>two</k> into doc('d/c/big.xml')//e[@id = 'new']",
            "replace value of node doc('d/c/big.xml')//e[@id = 'new']/k with 'three'",
            "delete node doc('d/c/big.xml')//e[@id = '700']",
        ] {
            t.execute(&request(q, None), &CancelToken::new())
                .unwrap()
                .items
                .for_each(|i| drop(i.unwrap()));
        }
        assert_eq!(
            t_query(t, "doc('d/c/big.xml')//e[@id = 'new']/string()").unwrap(),
            ["onethree"]
        );
    };
    let count = "count(doc('d/c/big.xml')//e[@id = ('700', 'new')])";
    let t = s.begin("d").unwrap();
    raise(&t);
    t.rollback().unwrap();
    let t = s.begin("d").unwrap();
    assert_eq!(t_query(&t, count).unwrap(), ["1"]);
    raise(&t);
    t.commit().unwrap();
    let t = s.begin("d").unwrap();
    assert_eq!(t_query(&t, count).unwrap(), ["1"]);
    t.rollback().unwrap();
    let now = text(&s, "c/big.xml").unwrap();
    assert!(now.contains("text of entry 699</e><e id=\"new\">one<k>three</k></e>"));
    let r = s.check_indexes("d", &CancelToken::new()).unwrap();
    assert!(r.problems.is_empty(), "{:#?}", r.problems);
}
