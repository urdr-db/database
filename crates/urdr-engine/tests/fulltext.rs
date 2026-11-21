//! FT-03: `ft:search` answered by a declared full-text index, reading
//! only the documents with hits, with the same hits and scores as
//! searching the nodes directly.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, FullTextDef, QueryLimits, QueryRequest,
    ScramCredential, Session, StoreMode, Value,
};

const PASSWORD: &str = "a long enough password";

/// About 4 KB of text that does not compress well, so that each
/// document's stored size is mostly this.
fn padding() -> String {
    (0..800u64)
        .map(|i| format!("{:x}", i.wrapping_mul(2_654_435_761) % 1_000_003))
        .collect::<Vec<_>>()
        .join(" ")
}

const ENTRIES: [(&str, &str, &str); 6] = [
    ("a.xml", "nebe", "Hvězdy na nebi září."),
    ("a.xml", "země", "Nebe a země se dotýkají, kde nebe končí."),
    ("b.xml", "ráj", "Byl jako v nebi, v ráji na zemi."),
    ("b.xml", "pes", "Pes štěká."),
    ("c.xml", "kočka", "Kočka spí."),
    ("c.xml", "nebesa", "Otevřela se nebesa."),
];

/// Database `db`: collection `dict` with three documents and a full-text
/// index `text` on `//lemma` and `//example`; collection `nested` with
/// the same documents and the same index, and a sub-collection.
fn setup(limits: QueryLimits) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin)))
        .unwrap()
        .with_limits(limits);
    let a = engine.session("admin");
    a.create_database("db").unwrap();
    for c in ["dict", "nested", "nested/sub"] {
        a.create_collection("db", c).unwrap();
    }
    for coll in ["dict", "nested"] {
        for file in ["a.xml", "b.xml", "c.xml"] {
            let entries: String = ENTRIES
                .iter()
                .filter(|(f, _, _)| *f == file)
                .map(|(_, l, e)| format!("<entry><lemma>{l}</lemma><example>{e}</example></entry>"))
                .collect();
            a.store_document(
                "db",
                &format!("{coll}/{file}"),
                StoreMode::Create,
                format!("<dict>{entries}<note>{}</note></dict>", padding()).into_bytes(),
            )
            .unwrap();
        }
        let mut def = FullTextDef::elements("lemma");
        def.units.extend(FullTextDef::elements("example").units);
        a.create_fulltext_index("db", coll, "text", def).unwrap();
    }
    (dir, engine)
}

fn run_with(s: &Session, request: &QueryRequest) -> Result<Vec<String>, EngineError> {
    s.execute(request, &CancelToken::new())?
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

fn run(s: &Session, query: &str) -> Result<Vec<String>, EngineError> {
    run_with(
        s,
        &QueryRequest {
            query: query.into(),
            ..QueryRequest::default()
        },
    )
}

fn explain(s: &Session, query: &str) -> String {
    s.explain(&QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    })
    .unwrap()
}

/// Each hit as its text and score.
fn hits(nodes: &str, query: &str) -> String {
    format!("ft:search({nodes}, '{query}') ! (string(.) || ' ' || ft:score(.))")
}

const UNITS: &str = "collection('db/dict')//lemma | collection('db/dict')//example";

#[test]
fn the_index_answers_with_the_hits_and_scores_of_a_direct_search() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    for q in [
        "nebe",
        "neb*",
        "\"v nebi\"",
        "nebe OR pes",
        "neb* NOT nebe",
        "země nebe",
        "nic",
    ] {
        let indexed = run(&a, &hits(UNITS, q)).unwrap();
        // Bound to a variable first, the nodes are searched directly.
        let direct = run(
            &a,
            &format!(
                "let $units := ({UNITS})[true()] return {}",
                hits("$units", q)
            ),
        )
        .unwrap();
        assert_eq!(indexed, direct, "{q}");
    }
    assert_eq!(
        run(&a, &hits(UNITS, "neb*"))
            .unwrap()
            .iter()
            .map(|h| h.rsplit_once(' ').unwrap().0)
            .collect::<Vec<_>>(),
        [
            "nebe",
            "nebesa",
            "Otevřela se nebesa.",
            "Nebe a země se dotýkají, kde nebe končí.",
            "Hvězdy na nebi září.",
            "Byl jako v nebi, v ráji na zemi."
        ]
    );
}

#[test]
fn indexed_searches_read_only_the_documents_with_hits() {
    // Each document is about 4 KB stored: the limit lets a query read one
    // or two, not the whole collection.
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(10_000),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    assert_eq!(
        run(&a, &format!("ft:search({UNITS}, 'pes') ! string()")).unwrap(),
        ["pes", "Pes štěká."]
    );
    assert_eq!(
        run(
            &a,
            &format!("ft:search({UNITS}, 'pes') ! ft:snippet(., 'pes') ! string()")
        )
        .unwrap(),
        ["pes", "Pes štěká."]
    );
    assert_eq!(
        run(
            &a,
            &format!("ft:search({UNITS}, 'neb*', map {{ 'limit': 2 }}) ! ft:snippet(., 'neb*')")
        )
        .unwrap(),
        [
            "<snippet><mark>nebe</mark></snippet>",
            "<snippet><mark>nebesa</mark></snippet>"
        ]
    );
    // Searching the entries directly needs the whole collection.
    assert_eq!(
        run(&a, "ft:search(collection('db/dict')//entry, 'pes')")
            .err()
            .unwrap()
            .code
            .to_string(),
        "urdr:LIMT0001"
    );
}

#[test]
fn part_of_the_units_one_document_and_variables() {
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(10_000),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    // Only the examples: scored among all the index's units.
    assert_eq!(
        run(
            &a,
            "ft:search(collection('db/dict')//example, 'nebe OR nebesa') ! string()"
        )
        .unwrap(),
        [
            "Otevřela se nebesa.",
            "Nebe a země se dotýkají, kde nebe končí."
        ]
    );
    assert_eq!(
        run(
            &a,
            "ft:search(doc('db/dict/a.xml')//lemma | doc('db/dict/a.xml')//example, 'nebe') ! string()"
        )
        .unwrap(),
        ["nebe", "Nebe a země se dotýkají, kde nebe končí."]
    );
    let request = QueryRequest {
        query: "declare variable $q external; \
                ft:search(collection('db/dict')//lemma, $q) ! string()"
            .into(),
        variables: vec![(
            String::new(),
            "q".into(),
            vec![Value::String("pes OR ráj".into())],
        )],
        ..QueryRequest::default()
    };
    assert_eq!(run_with(&a, &request).unwrap(), ["ráj", "pes"]);
    assert_eq!(
        run(&a, &format!("ft:search({UNITS}, 'nebe AND')"))
            .err()
            .unwrap()
            .code
            .to_string(),
        "urdr:FTQY0001"
    );
}

#[test]
fn explain_shows_the_index() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let plan = explain(&a, &format!("ft:search({UNITS}, 'nebe')"));
    assert!(
        plan.contains("FullTextScan #0 fulltext-index text //lemma | //example"),
        "{plan}"
    );
    let plan = explain(&a, "ft:search(collection('db/dict')//example, 'nebe')");
    assert!(
        plan.contains("FullTextScan #0 fulltext-index text //example"),
        "{plan}"
    );
    // Paths the index does not hold, and a collection with a
    // sub-collection, are searched directly.
    for q in [
        "ft:search(collection('db/dict')//entry, 'nebe')",
        "ft:search(collection('db/nested')//example, 'nebe')",
        "ft:search(collection('db/dict')//example[1], 'nebe')",
    ] {
        let plan = explain(&a, q);
        assert!(!plan.contains("FullTextScan"), "{plan}");
        assert!(plan.contains("Call ft:search#2"), "{plan}");
    }
    // Searching directly still works.
    assert_eq!(
        run(
            &a,
            "ft:search(collection('db/nested')//example, 'pes') ! string()"
        )
        .unwrap(),
        ["Pes štěká."]
    );
}
