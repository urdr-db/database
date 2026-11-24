//! External variables: values the client supplies with a query.
#![allow(clippy::unwrap_used)]

use urdr_engine::{
    CancelToken, DocumentRef, Engine, EngineError, OutputMethod, QueryLanguage, QueryRequest,
    Session, StoreMode, Value,
};

const HALLER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/fixtures/haller1_0001-0017.xml"
);

fn setup() -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let session = Engine::open(dir.path(), admin_only())
        .unwrap()
        .session("admin");
    session.create_database("dict").unwrap();
    session.create_collection("dict", "haller").unwrap();
    session
        .store_document(
            "dict",
            "haller/haller1.xml",
            StoreMode::Create,
            std::fs::read(HALLER).unwrap(),
        )
        .unwrap();
    (dir, session)
}

fn request(query: &str, vars: Vec<(&str, Vec<Value>)>) -> QueryRequest {
    QueryRequest {
        query: query.into(),
        output_method: Some(OutputMethod::Json),
        variables: vars
            .into_iter()
            .map(|(n, v)| (String::new(), n.to_owned(), v))
            .collect(),
        context: Some(DocumentRef {
            database: "dict".into(),
            path: "haller/haller1.xml".into(),
        }),
        ..QueryRequest::default()
    }
}

fn run(session: &Session, r: &QueryRequest) -> Result<Vec<String>, EngineError> {
    session
        .execute(r, &CancelToken::new())?
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

fn word(w: &str) -> Vec<(&'static str, Vec<Value>)> {
    vec![("word", vec![Value::String(w.into())])]
}

#[test]
fn xquery_declares_its_external_variables() {
    let (_dir, s) = setup();
    let q = "declare variable $word external;\n//lemma[. = $word]/ancestor::entry/@num";
    assert_eq!(run(&s, &request(q, word("všemír"))).unwrap(), [r#""1""#]);
    assert!(run(&s, &request(q, word("nic"))).unwrap().is_empty());
}

#[test]
fn input_cannot_change_the_query() {
    let (_dir, s) = setup();
    let q = "declare variable $word external; //lemma[. = $word]";
    let attack = "'] | //entry | //lemma['";
    assert!(run(&s, &request(q, word(attack))).unwrap().is_empty());
}

#[test]
fn xpath_uses_host_variables_without_a_prolog() {
    let (_dir, s) = setup();
    let mut r = request("//lemma[. = $word]/ancestor::entry/@num", word("všemír"));
    r.language = QueryLanguage::XPath;
    assert_eq!(run(&s, &r).unwrap(), [r#""1""#]);
}

#[test]
fn defaults_missing_values_and_undeclared_names() {
    let (_dir, s) = setup();
    let q = "declare variable $n external := 5; $n";
    assert_eq!(run(&s, &request(q, vec![])).unwrap(), ["5"]);
    assert_eq!(
        run(&s, &request(q, vec![("n", vec![Value::Integer(7)])])).unwrap(),
        ["7"]
    );
    let code = |q: &str| run(&s, &request(q, vec![])).unwrap_err().code.to_string();
    assert_eq!(code("declare variable $n external; $n"), "err:XPDY0002");
    assert_eq!(code("$undeclared"), "err:XPST0008");
    let declared = "declare variable $a := 'x'; declare variable $b := ($a, $a); $b";
    assert_eq!(
        run(&s, &request(declared, vec![])).unwrap(),
        [r#""x""#, r#""x""#]
    );
}

#[test]
fn declared_types_are_checked() {
    let (_dir, s) = setup();
    let q = "declare variable $n as xs:integer external; $n";
    let with = |v: Vec<Value>| run(&s, &request(q, vec![("n", v)]));
    assert_eq!(with(vec![Value::Integer(3)]).unwrap(), ["3"]);
    for bad in [
        vec![Value::String("3".into())],
        vec![],
        vec![Value::Integer(1), Value::Integer(2)],
    ] {
        assert_eq!(with(bad).unwrap_err().code.to_string(), "err:XPTY0004");
    }
    let q = "declare variable $d as xs:date* external; $d";
    let date = Value::Atomic {
        type_name: "xs:date".into(),
        lexical: "2026-11-19".into(),
    };
    assert_eq!(
        run(&s, &request(q, vec![("d", vec![date])])).unwrap(),
        [r#""2026-11-19""#]
    );
}

#[test]
fn xml_and_json_values() {
    let (_dir, s) = setup();
    let q = "declare variable $doc as document-node() external; $doc/a/b";
    let r = request(q, vec![("doc", vec![Value::Xml("<a><b>x</b></a>".into())])]);
    let mut r = r;
    r.output_method = Some(OutputMethod::Xml);
    assert_eq!(run(&s, &r).unwrap(), ["<b>x</b>"]);
    let q = "declare variable $j as map(*) external; $j";
    let r = request(
        q,
        vec![("j", vec![Value::Json(r#"{"a": [1, true]}"#.into())])],
    );
    assert_eq!(run(&s, &r).unwrap(), [r#"{"a":[1,true]}"#]);
}

/// A query sent again reuses its compiled plan, with the new values; an
/// XPath expression sent with other declared variables is compiled again.
#[test]
fn queries_sent_again_take_their_new_values() {
    let (_dir, s) = setup();
    let q = "declare variable $word external;\n//lemma[. = $word]/ancestor::entry/@num";
    for _ in 0..2 {
        assert_eq!(run(&s, &request(q, word("všemír"))).unwrap(), [r#""1""#]);
        assert!(run(&s, &request(q, word("nic"))).unwrap().is_empty());
    }
    let x = |vars| QueryRequest {
        language: QueryLanguage::XPath,
        ..request("count(//lemma[. = $word])", vars)
    };
    assert_eq!(run(&s, &x(word("všemír"))).unwrap(), ["1"]);
    let err = run(&s, &x(Vec::new())).unwrap_err();
    assert_eq!(err.code.to_string(), "err:XPST0008", "{err:?}");
    assert_eq!(run(&s, &x(word("všemír"))).unwrap(), ["1"]);
}

fn admin_only() -> std::sync::Arc<urdr_engine::AccessControl> {
    let admin = urdr_engine::ScramCredential::new("admin password", 4096).unwrap();
    std::sync::Arc::new(urdr_engine::AccessControl::in_memory(admin))
}
