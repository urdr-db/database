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
            r##"{"a":{"b":{"@x":"1","#text":"c"}}}"##.to_owned(),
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

/// Elements and documents come back as plain JSON (decision
/// `xml-to-json`), not as a string holding their XML.
#[test]
fn nodes_come_back_as_plain_json() {
    let (_dir, s) = session();
    let json = |query: &str, parameters: &[(&str, &str)]| {
        let r = QueryRequest {
            query: query.into(),
            output_method: Some(OutputMethod::Json),
            output_parameters: parameters
                .iter()
                .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
                .collect(),
            ..QueryRequest::default()
        };
        run(&s, &r)
    };
    let entry = r#"<entry n="1"><sense>a</sense><p>Vidím <hi>nebe</hi>.</p></entry>"#;
    assert_eq!(
        json(entry, &[]).unwrap(),
        [
            r##"{"entry":{"@n":"1","sense":"a","p":{"#text":"Vidím nebe.","#content":["Vidím ",{"hi":"nebe"},"."]}}}"##
        ]
    );
    assert_eq!(json("document { <r/> }", &[]).unwrap(), [r#"{"r":""}"#]);
    // Urdr's own parameters, by their expanded names.
    assert_eq!(
        json(
            "<e><sense>a</sense></e>",
            &[("Q{urn:urdr:serialization}json-arrays", "sense")]
        )
        .unwrap(),
        [r#"{"e":{"sense":["a"]}}"#]
    );
    let w3c = [r#""<e>1<\/e>""#];
    assert_eq!(
        json(
            "<e>1</e>",
            &[("Q{urn:urdr:serialization}json-nodes", "w3c")]
        )
        .unwrap(),
        w3c
    );
    // Asking for a node output method asks for the W3C form.
    assert_eq!(
        json("<e>1</e>", &[("json-node-output-method", "xml")]).unwrap(),
        w3c
    );
    let declared = r#"declare option Q{http://www.w3.org/2010/xslt-xquery-serialization}json-node-output-method "xml"; <e>1</e>"#;
    assert_eq!(json(declared, &[]).unwrap(), w3c);
    // ... unless json-nodes says otherwise.
    assert_eq!(
        json(
            declared,
            &[("Q{urn:urdr:serialization}json-nodes", "direct")]
        )
        .unwrap(),
        [r#"{"e":"1"}"#]
    );
    let bad = json("1", &[("Q{urn:urdr:serialization}nodes", "x")]).unwrap_err();
    assert_eq!(bad.code.local_name, "SEPM0017");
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

/// The whole result as one document (decision `http-scope`).
fn document(s: &Session, query: &str) -> urdr_engine::OutputDocument {
    let r = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    s.execute_document(&r, &CancelToken::new()).unwrap().0
}

#[test]
fn a_whole_result_is_serialized_as_the_query_declares() {
    let (_dir, s) = session();
    let html = document(
        &s,
        r#"declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
           declare option output:method "html";
           declare option output:html-version "5";
           <html><body><p>a<br/>b</p></body></html>"#,
    );
    assert_eq!(html.method, "html");
    assert_eq!(html.media_type, "text/html");
    assert_eq!(html.encoding, "UTF-8");
    let text = String::from_utf8(html.data).unwrap();
    assert!(text.starts_with("<!DOCTYPE html>"), "{text}");
    assert!(text.contains("<p>a<br>b</p>"), "{text}");

    // Adjacent atomic values are joined by a space, or the separator.
    let t = document(
        &s,
        r#"declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
           declare option output:method "text";
           1 to 3"#,
    );
    assert_eq!((t.method, t.media_type.as_str()), ("text", "text/plain"));
    assert_eq!(t.data, b"1 2 3");
    let t = document(
        &s,
        r#"declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
           declare option output:method "text";
           declare option output:item-separator "&#10;";
           declare option output:media-type "text/csv";
           ("a,b", "1,2")"#,
    );
    assert_eq!(t.media_type, "text/csv");
    assert_eq!(t.data, b"a,b\n1,2");

    // Without a declaration: XML, without an XML declaration.
    let x = document(&s, "<a/>, <b/>");
    assert_eq!(
        (x.method, x.media_type.as_str()),
        ("xml", "application/xml")
    );
    assert_eq!(x.data, b"<a/><b/>");
    let j = document(
        &s,
        r#"declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
           declare option output:method "json";
           map { "a": 1 }"#,
    );
    assert_eq!(j.media_type, "application/json");
    assert_eq!(j.data, br#"{"a":1}"#);
}

#[test]
fn a_whole_result_reports_serialization_errors() {
    let (_dir, s) = session();
    let r = QueryRequest {
        query: "<e a='1'/>/@a".into(),
        ..QueryRequest::default()
    };
    let e = s.execute_document(&r, &CancelToken::new()).unwrap_err();
    assert_eq!(e.code.to_string(), "err:SENR0001", "{e:?}");
    // Unlike items, one JSON document holds one item.
    let r = QueryRequest {
        query: DECLARES_JSON.into(),
        ..QueryRequest::default()
    };
    let e = s.execute_document(&r, &CancelToken::new()).unwrap_err();
    assert_eq!(e.code.to_string(), "err:SERE0023", "{e:?}");
}

#[test]
fn another_thread_may_pull_the_items() {
    // The items of a result wait for the caller, who may pull them on
    // another thread than the one that ran the query: nodes of one tree
    // stay nodes of that tree, and maps, arrays and functions come out
    // as they would here.
    let (_dir, s) = session();
    let r = QueryRequest {
        query: r#"
            let $d := <d><a n="1">x</a><a n="2">y</a></d>
            let $m := map { "a": $d/a[1], "many": (1 to 200) ! string(.) }
            return (
                $d/a, $d/a/@n/string(), $m, [$m?many[200], $d/a[2]],
                function($n) { $n }, 2.5, $d
            )"#
        .into(),
        output_method: Some(OutputMethod::Adaptive),
        ..QueryRequest::default()
    };
    let here = run(&s, &r).unwrap();
    assert_eq!(here.len(), 9);
    assert_eq!(here[0], r#"<a n="1">x</a>"#);
    assert_eq!(here[5], r#"["200",<a n="2">y</a>]"#);
    let items = s.execute(&r, &CancelToken::new()).unwrap();
    let there: Vec<String> = std::thread::spawn(move || {
        items
            .map(|i| String::from_utf8(i.unwrap().data).unwrap())
            .collect()
    })
    .join()
    .unwrap();
    assert_eq!(there, here);
}
