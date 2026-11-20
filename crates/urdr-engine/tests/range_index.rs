//! Declared range indexes in queries (P1-02 with P1-14c): key expressions
//! run on the XQuery evaluator (decision 51), and a query that uses an
//! index gives the same result as one that does not (decision 56).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, KeyField, KeyType, OutputMethod, QueryRequest,
    ScramCredential, Session, StoreMode, Value,
};

/// Key values chosen to sit where typed keys and XPath comparisons could
/// part ways: numbers in several spellings and with spaces, a value that is
/// not an integer, `NaN` and `INF`, several values per node, missing
/// values, strings longer than a key holds, and dates with and without a
/// timezone.
fn document() -> String {
    let long_a = "x".repeat(250) + "a";
    let long_b = "x".repeat(250) + "b";
    format!(
        r#"<dict>
  <entry id="e1" n="1" alt="7" date="1850-01-01"><form><orth>abc</orth></form></entry>
  <entry id="e2" n="2" date="1850-01-01Z"><form><orth>b</orth><orth>abd</orth></form></entry>
  <entry id="e3" n="1.5" date="1850-01-01+05:00"><form><orth>čáp</orth></form></entry>
  <entry id="e4" n=" 3 " alt="-1" date="1849-12-31-05:00"><form/></entry>
  <entry id="e5" n="10" date="1900-06-15"><form><orth>{long_a}</orth></form></entry>
  <entry id="e6" n="1e1"><form><orth>{long_b}</orth></form></entry>
  <entry id="e7" n="-0" alt="0"><form><orth>abc</orth></form></entry>
  <entry id="e8" n="INF" date="2000-01-01"><form><orth>Abc</orth></form></entry>
  <entry id="e9" n="NaN"><form><orth/></form></entry>
  <entry id="e10" n="-5" alt="5"/>
  <entry id="e11"><form><orth>zz</orth></form></entry>
  <sense n="1.5"/>
  <lemma id="l1" lang="de" year="1750"/>
  <lemma id="l2" lang="de" year="1700"/>
  <lemma id="l3" lang="la" year="1700"/>
  <lemma id="l4" lang="de"/>
  <lemma id="l5" year="1750"/>
  <lemma id="l6" lang="la" year="-10"/>
</dict>"#
    )
}

fn field(expr: &str, ty: KeyType) -> KeyField {
    KeyField {
        expr: expr.into(),
        ty,
    }
}

fn string() -> KeyType {
    KeyType::String { collation: None }
}

/// Declares the indexes of collection `idx`.
fn declare(s: &Session, which: &[&str]) {
    for name in which {
        let (target, fields) = match *name {
            "orth" => ("//entry", vec![field("form/orth", string())]),
            "num" => ("//entry", vec![field("@n", KeyType::Double)]),
            "date" => ("//entry", vec![field("@date", KeyType::Date)]),
            "int" => ("//entry", vec![field("@n", KeyType::Integer)]),
            // Several values per node, which needs the XQuery evaluator.
            "both" => ("//entry", vec![field("(@n, @alt)", KeyType::Double)]),
            "pair" => (
                "//lemma",
                vec![field("@lang", string()), field("@year", KeyType::Double)],
            ),
            other => panic!("no index {other}"),
        };
        s.create_index("d", "idx", name, target, fields).unwrap();
    }
}

fn setup() -> (tempfile::TempDir, Session) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let s = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin)))
        .unwrap()
        .session("admin");
    s.create_database("d").unwrap();
    s.create_collection("d", "plain").unwrap();
    s.create_collection("d", "idx").unwrap();
    // Some indexes are built over a stored document, the others updated
    // as it is stored.
    declare(&s, &["orth", "num", "pair"]);
    for c in ["plain", "idx"] {
        s.store_document(
            "d",
            &format!("{c}/dict.xml"),
            StoreMode::Create,
            document().into_bytes(),
        )
        .unwrap();
    }
    declare(&s, &["date", "int", "both"]);
    (dir, s)
}

fn run(
    s: &Session,
    collection: &str,
    q: &str,
    vars: &[(&str, Value)],
) -> Result<Vec<String>, String> {
    let request = QueryRequest {
        query: q.into(),
        output_method: Some(OutputMethod::Json),
        variables: vars
            .iter()
            .map(|(n, v)| (String::new(), (*n).to_owned(), vec![v.clone()]))
            .collect(),
        context: Some(DocumentRef {
            database: "d".into(),
            path: format!("{collection}/dict.xml"),
        }),
        ..QueryRequest::default()
    };
    let items = s
        .execute(&request, &CancelToken::new())
        .map_err(|e| e.code.to_string())?;
    items
        .map(|i| {
            i.map(|i| String::from_utf8(i.data).unwrap())
                .map_err(|e| e.code.to_string())
        })
        .collect()
}

const QUERIES: &[&str] = &[
    "//entry[form/orth = 'abc']/@id",
    "//entry[form/orth = 'abd']/@id",
    "//entry['b' > form/orth]/@id",
    "//entry[form/orth >= 'b']/@id",
    "//entry[form/orth < 'Abd']/@id",
    "//entry[form/orth = 'čáp']/@id",
    "//entry[form/orth = '']/@id",
    "//entry[form/orth > 'xxxxxxxxxx']/@id",
    "//entry[@n = 1]/@id",
    "//entry[@n = 10]/@id",
    "//entry[@n > 1]/@id",
    "//entry[@n >= 1.5]/@id",
    "//entry[@n <= 3]/@id",
    "//entry[@n < 0]/@id",
    "//entry[@n = 0]/@id",
    "//entry[@n > 1e300]/@id",
    "//entry[@n > 1 and @n < 3]/@id",
    "//entry[@n > 1][form/orth = 'b']/@id",
    "//entry[(@n, @alt) = 5]/@id",
    "//entry[(@n, @alt) > 4]/@id",
    "//entry[(@n, @alt) <= 0]/@id",
    // Compared as strings, so no index answers them.
    "//entry[@n = '10']/@id",
    "//entry[@n > '2']/@id",
    "//sense[@n > 1]/@n",
    "//lemma[@lang = 'de' and @year >= 1750]/@id",
    "//lemma[@lang = 'de' and @year < 1750]/@id",
    "//lemma[@year = 1700][@lang = 'la']/@id",
    "//lemma[@lang = 'la' and @year < 0]/@id",
    "//lemma[@lang = 'de']/@id",
    "//lemma[@year = 1750]/@id",
    // An index scan inside a predicate.
    "/dict[//entry[@n = 2]]/lemma[1]/@id",
];

#[test]
fn indexed_queries_match_unindexed_ones() {
    let (_dir, s) = setup();
    for q in QUERIES {
        let plain = run(&s, "plain", q, &[]).unwrap_or_else(|e| panic!("{q}: {e}"));
        let indexed = run(&s, "idx", q, &[]).unwrap();
        assert_eq!(indexed, plain, "{q}");
    }
    // Spot checks that the comparison itself is meaningful.
    assert_eq!(
        run(&s, "idx", "//entry[@n > 1 and @n < 3]/@id", &[]).unwrap(),
        [r#""e2""#, r#""e3""#]
    );
    assert_eq!(
        run(&s, "idx", "//entry[form/orth = 'abc']/@id", &[]).unwrap(),
        [r#""e1""#, r#""e7""#]
    );
}

#[test]
fn variables_bound_by_the_client() {
    let (_dir, s) = setup();
    let date = |d: &str| Value::Atomic {
        type_name: "xs:date".into(),
        lexical: d.into(),
    };
    let cases: Vec<(&str, Vec<(&str, Value)>)> = vec![
        (
            "declare variable $w as xs:string external; //entry[form/orth = $w]/@id",
            vec![("w", Value::String("abd".into()))],
        ),
        (
            "declare variable $d as xs:date external; //entry[@date >= $d]/@id",
            vec![("d", date("1850-01-01"))],
        ),
        (
            "declare variable $d as xs:date external; //entry[@date = $d]/@id",
            vec![("d", date("1850-01-01Z"))],
        ),
        (
            "declare variable $d as xs:date external; //entry[@date < $d]/@id",
            vec![("d", date("1850-01-01+01:00"))],
        ),
        // Untyped declarations: the host looks at the value's type.
        (
            "declare variable $x external; //entry[@n = $x]/@id",
            vec![("x", Value::Integer(10))],
        ),
        (
            "declare variable $x external; //entry[@n = $x]/@id",
            vec![("x", Value::String("10".into()))],
        ),
        (
            "declare variable $x external; //entry[@n > $x]/@id",
            vec![("x", Value::Double(f64::NAN))],
        ),
    ];
    for (q, vars) in &cases {
        let plain = run(&s, "plain", q, vars).unwrap();
        let indexed = run(&s, "idx", q, vars).unwrap();
        assert_eq!(indexed, plain, "{q} with {vars:?}");
    }
}

/// The one documented difference: a value that does not cast raises an
/// error when the document is walked, and is not in the index.
#[test]
fn values_that_do_not_cast_are_skipped_by_the_index() {
    let (_dir, s) = setup();
    let doc = b"<dict><entry id='a' n='abc'/><entry id='b' n='7'/></dict>".to_vec();
    for c in ["plain", "idx"] {
        s.store_document(
            "d",
            &format!("{c}/dict.xml"),
            StoreMode::Replace,
            doc.clone(),
        )
        .unwrap();
    }
    let q = "//entry[@n > 5]/@id";
    assert_eq!(run(&s, "plain", q, &[]), Err("err:FORG0001".into()));
    assert_eq!(run(&s, "idx", q, &[]).unwrap(), [r#""b""#]);
}

#[test]
fn bad_definitions_and_failing_keys_are_refused() {
    let (_dir, s) = setup();
    let code = |r: Result<(), urdr_engine::EngineError>| r.unwrap_err().code.to_string();
    // The target must be a path the path index answers.
    assert_eq!(
        code(s.create_index("d", "idx", "t", "//entry[1]", vec![field("@n", string())])),
        "urdr:INDX0001"
    );
    assert_eq!(
        code(s.create_index("d", "idx", "t", "entry", vec![field("@n", string())])),
        "urdr:INDX0001"
    );
    // A key expression that does not compile.
    assert_eq!(
        code(s.create_index("d", "idx", "t", "//entry", vec![field("@n eq", string())])),
        "urdr:INDX0001"
    );
    // One that fails on a stored node (`eq` compares an untyped value as
    // a string with an integer: XPTY0004).
    let failing = || vec![field("@n eq 1", KeyType::Boolean)];
    assert_eq!(
        code(s.create_index("d", "idx", "t", "//entry", failing())),
        "urdr:INDX0001"
    );
    // On an empty collection it is accepted, and refuses the store.
    s.create_collection("d", "empty").unwrap();
    s.create_index("d", "empty", "t", "//entry", failing())
        .unwrap();
    let err = s
        .store_document(
            "d",
            "empty/x.xml",
            StoreMode::Create,
            b"<entry n='1'/>".to_vec(),
        )
        .unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:INDX0001");
    // Nodes without `@n` give an empty key, which is fine.
    s.store_document("d", "empty/y.xml", StoreMode::Create, b"<entry/>".to_vec())
        .unwrap();
    // The name is taken.
    assert_eq!(
        code(s.create_index(
            "d",
            "idx",
            "num",
            "//entry",
            vec![field("@n", KeyType::Double)]
        )),
        "urdr:RES0002"
    );
}

#[test]
fn dropped_indexes_are_no_longer_used() {
    let (_dir, s) = setup();
    for name in ["orth", "num", "date", "int", "both", "pair"] {
        s.drop_index("d", "idx", name).unwrap();
    }
    for q in QUERIES {
        assert_eq!(
            run(&s, "idx", q, &[]).unwrap(),
            run(&s, "plain", q, &[]).unwrap(),
            "{q}"
        );
    }
}
