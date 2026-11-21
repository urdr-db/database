//! Serialization of result items: what the query declares applies unless
//! the request sets it (decision `output-precedence`).
#![allow(clippy::unwrap_used)]

use urdr_engine::{CancelToken, Engine, EngineError, OutputMethod, QueryRequest, Session};

fn session() -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let admin = urdr_engine::ScramCredential::new("admin password", 4096).unwrap();
    let access = std::sync::Arc::new(urdr_engine::AccessControl::in_memory(admin));
    let session = Engine::open(dir.path(), access).unwrap().session("admin");
    (dir, session)
}

fn run(session: &Session, r: &QueryRequest) -> Result<Vec<String>, EngineError> {
    session
        .execute(r, &CancelToken::new())?
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

const DECLARES_JSON: &str = r#"
    declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
    declare option output:method "json";
    declare option output:indent "no";
    map { "a": <b x="1">c</b> }, <e/>/@*, "s"
"#;

#[test]
fn the_query_declaration_applies_by_default() {
    let (_dir, s) = session();
    let r = QueryRequest {
        query: DECLARES_JSON.into(),
        ..QueryRequest::default()
    };
    assert_eq!(
        run(&s, &r).unwrap(),
        vec![
            r#"{"a":"<b x=\"1\">c<\/b>"}"#.to_owned(),
            r#""s""#.to_owned()
        ]
    );
}

#[test]
fn the_request_wins_over_the_query() {
    let (_dir, s) = session();
    let r = QueryRequest {
        query: DECLARES_JSON.into(),
        output_method: Some(OutputMethod::Adaptive),
        ..QueryRequest::default()
    };
    assert_eq!(
        run(&s, &r).unwrap(),
        vec![r#"map{"a":<b x="1">c</b>}"#.to_owned(), r#""s""#.to_owned()]
    );
    let r = QueryRequest {
        query: "<a><b/></a>".into(),
        output_method: None,
        output_parameters: vec![("indent".into(), "yes".into())],
        ..QueryRequest::default()
    };
    assert_eq!(run(&s, &r).unwrap(), vec!["<a>\n  <b/>\n</a>".to_owned()]);
}

#[test]
fn attributes_come_back_as_json_values() {
    let (_dir, s) = session();
    let r = QueryRequest {
        query: r#"<e n="1"/>/@n"#.into(),
        output_method: Some(OutputMethod::Json),
        ..QueryRequest::default()
    };
    assert_eq!(run(&s, &r).unwrap(), vec![r#""1""#.to_owned()]);
}

#[test]
fn bad_declarations_are_errors() {
    let (_dir, s) = session();
    let r = QueryRequest {
        query:
            r#"declare option Q{http://www.w3.org/2010/xslt-xquery-serialization}indent "maybe"; 1"#
                .into(),
        ..QueryRequest::default()
    };
    assert_eq!(run(&s, &r).unwrap_err().code.local_name, "SEPM0016");
}
