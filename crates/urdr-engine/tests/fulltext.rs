//! FT-03: `ft:search` answered by a declared full-text index, reading
//! only the documents with hits, with the same hits and scores as
//! searching the nodes directly.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, FullTextDef, OpenOptions, QueryLimits,
    QueryRequest, ScramCredential, Session, StoreMode, Value,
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
    setup_with(limits, &OpenOptions::default())
}

/// [`setup`], with the engine opened with `options`.
fn setup_with(limits: QueryLimits, options: &OpenOptions) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open_with_options(
        dir.path(),
        Arc::new(AccessControl::in_memory(admin)),
        options,
    )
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

/// [`run`] in an open transaction on `db`, where a query still reads all
/// the documents it needs before it runs (decision `collection-pieces`):
/// one that needs more than its memory limit has room for is refused,
/// which tells whether an index narrowed it to a few.
fn run_reading_first(s: &Session, query: &str) -> Result<Vec<String>, EngineError> {
    let t = s.begin("db").unwrap();
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    let items = t.execute(&request, &CancelToken::new())?.items;
    items
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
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

/// However many threads `index_build_threads` gives the build, the index
/// answers with the same hits and scores.
#[test]
fn the_build_threads_setting_leaves_the_index_the_same() {
    let query = format!("{} , {}", hits(UNITS, "neb*"), hits(UNITS, "země OR pes"));
    let (_dir, engine) = setup(QueryLimits::default());
    let expected = run(&engine.session("admin"), &query).unwrap();
    assert!(!expected.is_empty());
    for threads in [1, 3] {
        let options = OpenOptions {
            index_build_threads: threads,
            ..OpenOptions::default()
        };
        let (_dir, engine) = setup_with(QueryLimits::default(), &options);
        let s = engine.session("admin");
        let plan = explain(&s, &hits(UNITS, "neb*"));
        assert!(plan.contains("fulltext-index text"), "{threads}: {plan}");
        assert_eq!(run(&s, &query).unwrap(), expected, "{threads}");
    }
}

#[test]
fn boosts_rank_index_hits_again_before_the_limit() {
    // FT-04: the index gives every hit when the options may boost, so the
    // best few after boosting are those of a direct search.
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    for options in [
        "map { 'boost': map { 'example': 5 }, 'limit': 2 }",
        "map { 'limit': 1, 'boost': map { 'lemma': 0 } }",
    ] {
        let search = |nodes: &str| {
            format!(
                "(ft:search({nodes}, 'neb*', {options}))[position() le 2] ! (string(.) || ' ' || ft:score(.))"
            )
        };
        let indexed = run(&a, &search(UNITS)).unwrap();
        let direct = run(
            &a,
            &format!(
                "let $units := ({UNITS})[true()] return {}",
                search("$units")
            ),
        )
        .unwrap();
        assert_eq!(indexed, direct, "{options}");
        assert!(explain(&a, &search(UNITS)).contains("FullTextScan"));
    }
}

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
        // FT-04: wildcards, fuzzy words and proximity, answered by the
        // index as by a direct search.
        "n?bi",
        "*be",
        "ne*e",
        "nebi~1",
        "zeme~",
        "\"nebe země\"~3",
        "nebe NEAR/5 země",
        "(nebi OR nebe) NEAR/2 z*",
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
    let run = run_reading_first;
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

/// A query that only counts the hits of an indexed search, or asks
/// whether there are any, gets the number from the index and reads no
/// document, with the answer of a direct search.
#[test]
fn counting_hits_reads_no_document() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    // Each document is about 4 KB stored: this limit lets a query read
    // none of them.
    let (_small_dir, small) = setup(QueryLimits {
        memory: Some(2_000),
        ..QueryLimits::default()
    });
    let s = small.session("admin");
    let direct = |q: &str| q.replace(UNITS, &format!("({UNITS})[true()]"));
    for (q, want) in [
        (format!("count(ft:search({UNITS}, 'neb*'))"), "6"),
        (format!("count(ft:search({UNITS}, 'nebe OR pes'))"), "4"),
        (format!("count(ft:search({UNITS}, 'zzz'))"), "0"),
        (
            format!("count(ft:search({UNITS}, 'neb*', map {{ 'limit': 2 }}))"),
            "2",
        ),
        (format!("exists(ft:search({UNITS}, 'pes'))"), "true"),
        (format!("empty(ft:search({UNITS}, 'pes'))"), "false"),
        (format!("exists(ft:search({UNITS}, 'zzz'))"), "false"),
        (format!("empty(ft:search({UNITS}, 'zzz'))"), "true"),
        (
            format!("count(ft:search({UNITS}, 'pes')) + count(ft:search({UNITS}, 'neb*'))"),
            "8",
        ),
        // XPath 1.0 compatibility mode converts none of these arguments,
        // and the count is still all the query gets.
        (
            format!("(# urdr:xpath1-compatibility yes #) {{ count(ft:search({UNITS}, 'neb*')) }}"),
            "6",
        ),
        (
            format!("(# urdr:xpath1-compatibility yes #) {{ exists(ft:search({UNITS}, 'zzz')) }}"),
            "false",
        ),
    ] {
        let got = run(&s, &q).unwrap().join(" ");
        assert_eq!(got, want, "{q}");
        assert_eq!(run(&a, &direct(&q)).unwrap().join(" "), want, "{q}");
    }
    // An invalid query fails as it does without the index.
    assert_eq!(
        run(&s, &format!("count(ft:search({UNITS}, 'nebe AND'))"))
            .err()
            .unwrap()
            .code
            .to_string(),
        "urdr:FTQY0001"
    );
    // Hits that are also used, or that part of the units filter, are
    // read as nodes, and counted the same.
    for (q, want) in [
        (
            format!("let $h := ft:search({UNITS}, 'neb*') return (count($h), $h[1] ! string())"),
            "6 nebe",
        ),
        (
            "count(ft:search(collection('db/dict')//example, 'neb*'))".to_owned(),
            "4",
        ),
        (
            format!("count(ft:search({UNITS}, 'neb*')[self::lemma])"),
            "2",
        ),
    ] {
        assert_eq!(run(&a, &q).unwrap().join(" "), want, "{q}");
        assert_eq!(run(&a, &direct(&q)).unwrap().join(" "), want, "{q}");
        assert_eq!(
            run(&s, &q).err().unwrap().code.to_string(),
            "urdr:LIMT0001",
            "{q}"
        );
    }
}

/// Written through variables (the collection, the paths, the query, a
/// function parameter), a search still uses the index and reads only the
/// documents with hits, with the hits of the query written out.
#[test]
fn searches_through_variables_use_the_index() {
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(10_000),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    let want = run(&a, &hits(UNITS, "pes")).unwrap();
    assert_eq!(want.len(), 2);
    for nodes in [
        "let $c := collection('db/dict') return {}",
        "let $c := collection('db/dict') let $d := $c return {}",
        "declare variable $c := collection('db/dict'); {}",
        "let $c as document-node()* := collection('db/dict') return {}",
    ] {
        let q = nodes.replace("{}", &hits("$c//lemma | $c//example", "pes"));
        assert_eq!(run(&a, &q).unwrap(), want, "{q}");
        assert!(explain(&a, &q).contains("FullTextScan"), "{q}");
    }
    for q in [
        format!(
            "let $units := {UNITS} let $q := 'pes' \
             return ft:search($units, $q) ! (string(.) || ' ' || ft:score(.))"
        ),
        "declare function local:find($c, $q) { \
           ft:search($c//lemma | $c//example, $q) ! (string(.) || ' ' || ft:score(.)) }; \
         local:find(collection('db/dict'), 'pes')"
            .to_owned(),
    ] {
        assert_eq!(run(&a, &q).unwrap(), want, "{q}");
        assert!(explain(&a, &q).contains("FullTextScan"), "{q}");
    }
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

/// An external variable the request leaves out has its default value:
/// a literal default is searched in the index, any other default
/// directly. Both found nothing before.
#[test]
fn an_external_variable_left_out_searches_with_its_default() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    for default in ["'pes OR ráj'", "concat('pes OR ', 'ráj')"] {
        let query = format!(
            "declare variable $q external := {default}; \
             ft:search(collection('db/dict')//lemma, $q) ! string()"
        );
        assert_eq!(run(&a, &query).unwrap(), ["ráj", "pes"], "{default}");
        let plan = explain(&a, &query);
        assert!(plan.contains("fulltext-index text"), "{plan}");
    }
    // A value the request supplies still wins over the default.
    let request = QueryRequest {
        query: "declare variable $q external := 'nebe'; \
                ft:search(collection('db/dict')//lemma, $q) ! string()"
            .into(),
        variables: vec![(String::new(), "q".into(), vec![Value::String("pes".into())])],
        ..QueryRequest::default()
    };
    assert_eq!(run_with(&a, &request).unwrap(), ["pes"]);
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

/// Database `db`, collection `many`: 40 documents of five entries each,
/// every example holding `nebe`, shorter (so better ranked) in earlier
/// documents; only the last document's examples hold `konec`. The
/// documents take about 320 KB stored.
fn setup_many(limits: QueryLimits) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin)))
        .unwrap()
        .with_limits(limits);
    let a = engine.session("admin");
    a.create_database("db").unwrap();
    a.create_collection("db", "many").unwrap();
    for d in 0..40 {
        let entries: String = (0..5)
            .map(|e| {
                let filler = "slovo ".repeat(d * 5 + e);
                let end = if d == 39 { "konec" } else { "" };
                format!("<entry><lemma>heslo{d}x{e}</lemma><example>nebe {filler}{end}</example></entry>")
            })
            .collect();
        a.store_document(
            "db",
            &format!("many/d{d:02}.xml"),
            StoreMode::Create,
            format!("<dict>{entries}<note>{}</note></dict>", padding()).into_bytes(),
        )
        .unwrap();
    }
    let mut def = FullTextDef::elements("lemma");
    def.units.extend(FullTextDef::elements("example").units);
    a.create_fulltext_index("db", "many", "text", def).unwrap();
    (dir, engine)
}

const MANY: &str = "collection('db/many')//lemma | collection('db/many')//example";

/// The few best passing hits, as the phrase lookup of the comparison asks
/// for them: `(ft:search(...)[P])[position() le N]`.
fn best(nodes: &str, filter: &str, n: usize) -> String {
    format!("(ft:search({nodes}, 'nebe')[{filter}])[position() le {n}] ! string()")
}

/// Decision `best-hits-first`: a query that needs only a few hits that
/// pass its filters reads the documents of the best few hits first, and
/// runs again with every hit only if too few of those pass. Either way
/// the answer is that of searching the nodes directly.
#[test]
fn a_few_passing_hits_read_the_best_hits_first() {
    // The 200 hits' documents take about 320 KB; the best 64 (all a first
    // try reads for up to 16 passing hits) lie in the first 13, smaller
    // documents, under 100 KB.
    let (_dir, limited) = setup_many(QueryLimits {
        memory: Some(100_000),
        ..QueryLimits::default()
    });
    let (_dir2, free) = setup_many(QueryLimits::default());
    let l = limited.session("admin");
    let f = free.session("admin");
    let direct = |filter: &str, n: usize| {
        run(
            &f,
            &format!(
                "let $units := ({MANY})[true()] return {}",
                best("$units", filter, n)
            ),
        )
        .unwrap()
    };
    // Enough of the best hits pass: only their documents are read.
    for (filter, n) in [
        ("contains(., 'slovo')", 5),
        ("some $t in text() satisfies contains($t, 'nebe')", 20),
        ("self::example", 3),
    ] {
        let want = direct(filter, n);
        assert_eq!(want.len(), n);
        assert_eq!(run(&l, &best(MANY, filter, n)).unwrap(), want, "{filter}");
        assert_eq!(run(&f, &best(MANY, filter, n)).unwrap(), want, "{filter}");
    }
    // Reading every hit does not fit in the limit (counting them reads
    // none, so this asks for each hit's name).
    assert_eq!(
        run(&l, &format!("count(ft:search({MANY}, 'nebe') ! name())"))
            .err()
            .unwrap()
            .code
            .to_string(),
        "urdr:LIMT0001"
    );
    // Too few of the best hits pass: the query runs again with all of
    // them, which reads every document (so the limited engine refuses),
    // and gives the same answer as the direct search.
    for (filter, n) in [
        ("contains(., 'konec')", 3),
        ("contains(., 'konec')", 10),
        ("self::lemma", 2),
    ] {
        let want = direct(filter, n);
        assert_eq!(run(&f, &best(MANY, filter, n)).unwrap(), want, "{filter}");
        assert_eq!(
            run(&l, &best(MANY, filter, n))
                .err()
                .unwrap()
                .code
                .to_string(),
            "urdr:LIMT0001",
            "{filter}"
        );
    }
    assert_eq!(direct("contains(., 'konec')", 10).len(), 5);
    assert_eq!(direct("self::lemma", 2).len(), 0);
    // `ft:score` reports scores from every hit, so a query that asks for
    // one reads them all.
    assert_eq!(
        run(
            &l,
            &format!(
                "(ft:search({MANY}, 'nebe')[contains(., 'slovo')])[position() le 5] ! ft:score(.)"
            )
        )
        .err()
        .unwrap()
        .code
        .to_string(),
        "urdr:LIMT0001"
    );
}

/// Thirty documents stored in reverse path order, so their IDs run
/// against it, each with three examples that score the same.
fn setup_ties() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = engine.session("admin");
    a.create_database("db").unwrap();
    a.create_collection("db", "tie").unwrap();
    for d in (0..30).rev() {
        let entries: String = (0..3)
            .map(|e| {
                format!("<entry><lemma>heslo{d}x{e}</lemma><example>nebe slovo</example></entry>")
            })
            .collect();
        a.store_document(
            "db",
            &format!("tie/d{d:02}.xml"),
            StoreMode::Create,
            format!("<dict>{entries}</dict>").into_bytes(),
        )
        .unwrap();
    }
    let mut def = FullTextDef::elements("lemma");
    def.units.extend(FullTextDef::elements("example").units);
    a.create_fulltext_index("db", "tie", "text", def).unwrap();
    (dir, engine)
}

/// Hits that score the same come in document order, as a direct search
/// gives them, also when the index hands over only the best: it keeps
/// every hit that ties with the last one asked for.
#[test]
fn tied_hits_keep_document_order_when_only_the_best_are_read() {
    let (_dir, engine) = setup_ties();
    let a = engine.session("admin");
    let units = "collection('db/tie')//lemma | collection('db/tie')//example";
    let direct = |q: &str| {
        let q = q.replace("UNITS", "$units");
        run(&a, &format!("let $units := ({units})[true()] return {q}")).unwrap()
    };
    for q in [
        "(ft:search(UNITS, 'nebe'))[position() le 4] ! base-uri(.)",
        "(ft:search(UNITS, 'nebe')[contains(., 'slovo')])[position() le 5] ! base-uri(.)",
        "ft:search(UNITS, 'nebe', map { 'limit': 7 }) ! base-uri(.)",
        "ft:search(UNITS, 'nebe slovo', map { 'limit': 2 }) ! base-uri(.)",
    ] {
        let want = direct(q);
        assert!(!want.is_empty(), "{q}");
        assert_eq!(want[0], "/db/tie/d00.xml", "{q}");
        assert_eq!(run(&a, &q.replace("UNITS", units)).unwrap(), want, "{q}");
    }
}

/// `//*` from a collection finds every element: the engine walks the
/// documents for it instead of listing every element from the path
/// index, with the same answer.
#[test]
fn every_element_of_a_collection() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    for q in [
        "count(collection('db/dict')//*)",
        "let $c := collection('db/dict') return count($c//*)",
    ] {
        assert_eq!(run(&a, q).unwrap(), ["24"], "{q}");
    }
    assert_eq!(
        run(&a, "collection('db/dict')//*[. = 'pes'] ! local-name()").unwrap(),
        ["lemma"]
    );
}
