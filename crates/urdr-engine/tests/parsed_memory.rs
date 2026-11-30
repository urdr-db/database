//! Parsed XML counts at the size of its tree against a query's memory
//! limit, and all queries share the server's memory budget (production
//! audit B1, decision `query-memory-budget`).

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, QueryLimits, QueryRequest, ScramCredential,
    Session, Value,
};

fn engine(limits: QueryLimits, budget: Option<usize>) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin)))
        .unwrap()
        .with_limits(limits)
        .with_query_memory_budget(budget);
    (dir, engine)
}

fn run(s: &Session, request: &QueryRequest) -> Result<String, EngineError> {
    let mut out = Vec::new();
    for item in s.execute(request, &CancelToken::new())? {
        out.push(String::from_utf8(item?.data).unwrap());
    }
    Ok(out.join(" "))
}

fn query(text: &str) -> QueryRequest {
    QueryRequest {
        query: text.into(),
        ..QueryRequest::default()
    }
}

/// `n` small records: a tree of many nodes, several times the size of
/// its text.
fn records(n: usize) -> String {
    let mut xml = String::from("<recs>");
    for i in 0..n {
        xml.push_str(&format!("<r i=\"{i}\"><v>{i}</v></r>"));
    }
    xml.push_str("</recs>");
    xml
}

fn with_xml(text: &str, xml: String) -> QueryRequest {
    QueryRequest {
        query: format!("declare variable $d external; {text}"),
        variables: vec![(String::new(), "d".into(), vec![Value::Xml(xml)])],
        ..QueryRequest::default()
    }
}

#[test]
fn an_xml_variable_counts_at_the_size_of_its_tree() {
    let xml = records(20_000);
    // The text alone fits the limit twice over, its tree does not.
    let (_dir, e) = engine(
        QueryLimits {
            memory: Some(xml.len() * 2),
            ..QueryLimits::default()
        },
        None,
    );
    let s = e.session("admin");
    let err = run(&s, &with_xml("count($d//r)", xml.clone())).unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:LIMT0001", "{}", err.message);
    assert!(err.message.contains("$d"), "{}", err.message);
    // With room for the tree it runs. A tree of many small elements
    // takes several times the size of its text.
    let (_dir, e) = engine(
        QueryLimits {
            memory: Some(xml.len() * 20),
            ..QueryLimits::default()
        },
        None,
    );
    let s = e.session("admin");
    assert_eq!(run(&s, &with_xml("count($d//r)", xml)).unwrap(), "20000");
}

#[test]
fn parse_xml_counts_at_the_size_of_its_tree() {
    let xml = records(20_000);
    let (_dir, e) = engine(
        QueryLimits {
            memory: Some(xml.len() * 2),
            ..QueryLimits::default()
        },
        None,
    );
    let s = e.session("admin");
    let request = QueryRequest {
        query: "declare variable $t external; count(parse-xml($t)//r)".into(),
        variables: vec![(String::new(), "t".into(), vec![Value::String(xml)])],
        ..QueryRequest::default()
    };
    let err = run(&s, &request).unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:LIMT0001", "{}", err.message);
}

#[test]
fn trees_parsed_and_let_go_are_given_back() {
    // Each tree fits, all of them together would not: one is held at a
    // time, and each is counted only while it lives.
    let (_dir, e) = engine(
        QueryLimits {
            memory: Some(4 << 20),
            ..QueryLimits::default()
        },
        Some(8 << 20),
    );
    let s = e.session("admin");
    let xml = records(5_000);
    let request = QueryRequest {
        query: "declare variable $t external; \
                sum(for $i in 1 to 40 return count(parse-xml($t)//r))"
            .into(),
        variables: vec![(String::new(), "t".into(), vec![Value::String(xml)])],
        ..QueryRequest::default()
    };
    assert_eq!(run(&s, &request).unwrap(), "200000");
    // Nothing stays taken from the budget once the query is done.
    let (limit, used, _) = e.query_memory_budget().unwrap();
    assert_eq!((limit, used), (8 << 20, 0));
}

#[test]
fn a_query_over_the_servers_budget_fails_with_limt0005() {
    let xml = records(20_000);
    // The query's own limit has room; the server's budget has not.
    let (_dir, e) = engine(
        QueryLimits {
            memory: Some(64 << 20),
            ..QueryLimits::default()
        },
        Some(xml.len()),
    );
    let s = e.session("admin");
    let err = run(&s, &with_xml("count($d//r)", xml)).unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:LIMT0005", "{}", err.message);
    let (_, used, refused) = e.query_memory_budget().unwrap();
    assert_eq!(used, 0);
    assert!(refused >= 1);
    // A small query still runs: the budget was given back.
    assert_eq!(run(&s, &query("count(1 to 10)")).unwrap(), "10");
}

#[test]
fn the_budget_counts_queries_without_a_limit_of_their_own() {
    let (_dir, e) = engine(QueryLimits::default(), Some(256 << 10));
    let s = e.session("admin");
    // A sorted path result of many items, held at once.
    let err = run(
        &s,
        &query("count(reverse(for $i in 1 to 200000 return string($i)))"),
    )
    .unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:LIMT0005", "{}", err.message);
    assert_eq!(e.query_memory_budget().unwrap().1, 0);
}

#[test]
fn queries_running_at_once_share_the_budget() {
    let xml = records(20_000);
    // Each query holds the text of its variable and the tree, several
    // times that: room for one or two of them at once, not for eight.
    let room = xml.len() * 20;
    let (_dir, e) = engine(
        QueryLimits {
            memory: Some(room),
            ..QueryLimits::default()
        },
        Some(room),
    );
    let e = Arc::new(e);
    // The query holds its tree while it waits, so all eight overlap.
    let text = "count($d//r) + count((1 to 3000000) ! .) * 0";
    let start = std::sync::Barrier::new(8);
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (e, xml, start) = (Arc::clone(&e), xml.clone(), &start);
                scope.spawn(move || {
                    start.wait();
                    run(&e.session("admin"), &with_xml(text, xml))
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let refused = results.iter().filter(|r| r.is_err()).count();
    for r in &results {
        match r {
            Ok(n) => assert_eq!(n, "20000"),
            Err(err) => assert_eq!(err.code.to_string(), "urdr:LIMT0005", "{}", err.message),
        }
    }
    // Eight at once do not fit, so some are refused. Queries fail rather
    // than wait for memory (decision `query-memory-budget`), so when each
    // holds a part of the budget as they ask for more, all of them can be
    // refused: the test does not count on any one finishing.
    assert!(refused >= 1, "{results:?}");
    let (_, used, refused_count) = e.query_memory_budget().unwrap();
    assert_eq!(used, 0);
    assert!(refused_count >= refused as u64);
    // A refused query may be sent again: alone, it runs.
    assert_eq!(
        run(&e.session("admin"), &with_xml(text, xml)).unwrap(),
        "20000"
    );
    assert_eq!(e.query_memory_budget().unwrap().1, 0);
}
