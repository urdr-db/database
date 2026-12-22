//! Scans a query only counts, or uses only the first nodes of, answered
//! from the path index, and collections it only counts, answered from the
//! catalog (`docs/query/evaluation.md`, "Counts and first nodes from the
//! index"): the same answers as reading every document, without reading
//! them.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, Grant, Privilege, QueryLimits, QueryRequest,
    ScramCredential, Session, StoreMode, Transaction, TransformRequest, Value,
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

fn letter(words: &[&str]) -> String {
    let entries: String = words
        .iter()
        .map(|w| format!("<entry search=\"{w}\"><lemma>{w}</lemma><sub n=\"{w}\"/></entry>"))
        .collect();
    format!("<dict>{entries}<note>{}</note></dict>", padding())
}

/// Database `dict`: collection `dict` with three letters of two entries
/// each, stored out of path order, its sub-collection `dict/extra` with
/// one entry, `other` with one document without a lemma, and the empty
/// collection `none`. Database `misc` with one document. Each letter is
/// about 4 KB stored.
fn setup(limits: QueryLimits) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin)))
        .unwrap()
        .with_limits(limits);
    let a = engine.session("admin");
    a.create_database("dict").unwrap();
    a.create_database("misc").unwrap();
    for c in ["dict", "dict/extra", "other", "none"] {
        a.create_collection("dict", c).unwrap();
    }
    a.create_collection("misc", "m").unwrap();
    let store = |db: &str, path: &str, xml: String| {
        a.store_document(db, path, StoreMode::Create, xml.into_bytes())
            .unwrap();
    };
    for (name, words) in [
        ("b.xml", ["brána", "bratr"]),
        ("a.xml", ["auto", "abeceda"]),
        ("c.xml", ["cesta", "celek"]),
    ] {
        store("dict", &format!("dict/{name}"), letter(&words));
    }
    store("dict", "dict/extra/x.xml", letter(&["xylofon"]));
    store(
        "dict",
        "other/o.xml",
        "<other><entry search=\"auto\"/></other>".into(),
    );
    store("misc", "m/1.xml", "<misc><lemma>m</lemma></misc>".into());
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

/// [`run`] in an open transaction on `dict`, where a query still reads all
/// the documents it needs before it runs (decision `collection-pieces`):
/// one that needs more than its memory limit has room for is refused,
/// which tells whether an index narrowed it to a few.
fn run_reading_first(s: &Session, query: &str) -> Result<Vec<String>, EngineError> {
    let t = s.begin("dict").unwrap();
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    let items = t.execute(&request, &CancelToken::new())?.items;
    items
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

fn one(s: &Session, query: &str) -> String {
    let mut items = run(s, query).unwrap_or_else(|e| panic!("{query}: {e:?}"));
    assert_eq!(items.len(), 1, "{query}: {items:?}");
    items.remove(0)
}

fn code(r: Result<Vec<String>, EngineError>) -> String {
    r.err().unwrap().code.to_string()
}

/// A limit under which not even one letter can be read whole.
fn nothing_fits() -> QueryLimits {
    QueryLimits {
        memory: Some(2_000),
        ..QueryLimits::default()
    }
}

#[test]
fn counted_scans_read_no_document() {
    let (_dir, engine) = setup(nothing_fits());
    let a = engine.session("admin");
    let lemmas = "collection('dict/dict')//lemma";
    // The same question asked so that the nodes are needed reads the
    // documents, which the limit stops.
    assert_eq!(
        code(run(&a, &format!("count({lemmas}/self::node())"))),
        "urdr:LIMT0001"
    );
    for (q, want) in [
        (format!("count({lemmas})"), "7"),
        (format!("exists({lemmas})"), "true"),
        (format!("empty({lemmas})"), "false"),
        ("count(collection('dict')//lemma)".into(), "7"),
        ("count(collection('dict/dict/extra')//lemma)".into(), "1"),
        ("count(collection('dict/other')//lemma)".into(), "0"),
        ("exists(collection('dict/other')//lemma)".into(), "false"),
        ("empty(collection('dict/other')//lemma)".into(), "true"),
        ("empty(collection('dict/none')//lemma)".into(), "true"),
        ("count(collection('dict/dict')/dict/entry)".into(), "7"),
        ("count(collection('dict/dict')/entry)".into(), "0"),
        ("count(collection('dict/dict')//entry/@search)".into(), "7"),
        ("count(collection('dict/dict')//@n)".into(), "7"),
        ("count(collection('dict/dict')/*)".into(), "4"),
        // Every element: 1 + 2 * 3 + 1 in each letter, 5 in the extra one.
        ("count(collection('dict/dict')//*)".into(), "29"),
        ("count(collection('dict/dict')//@*)".into(), "14"),
        ("count(doc('dict/dict/b.xml')//lemma)".into(), "2"),
        ("exists(doc('dict/dict/b.xml')/dict/note)".into(), "true"),
        ("empty(doc('dict/dict/b.xml')/note)".into(), "true"),
        // Several in one query, and arithmetic on them.
        (
            format!("count({lemmas}) + count(collection('misc/m')//lemma)"),
            "8",
        ),
        (
            format!("if (exists({lemmas})) then count(collection('dict/dict')//sub) else -1"),
            "7",
        ),
        (
            "let $c := collection('dict/dict') return count($c//lemma) - count($c//note)"
                .to_owned(),
            "3",
        ),
        (
            format!("declare function local:n() {{ count({lemmas}) }}; local:n() * 2"),
            "14",
        ),
        // XPath 1.0 compatibility mode converts none of these arguments.
        (
            format!("(# urdr:xpath1-compatibility yes #) {{ count({lemmas}) }}"),
            "7",
        ),
        (
            format!("(# urdr:xpath1-compatibility yes #) {{ exists({lemmas}) }}"),
            "true",
        ),
    ] {
        assert_eq!(one(&a, &q), want, "{q}");
    }
    // The collection's name from an external variable.
    let request = QueryRequest {
        query: "declare variable $c external; count(collection($c)//lemma)".into(),
        variables: vec![(
            String::new(),
            "c".into(),
            vec![Value::String("dict/dict".into())],
        )],
        ..QueryRequest::default()
    };
    assert_eq!(run_with(&a, &request).unwrap(), ["7"]);
}

#[test]
fn counted_collections_read_no_document() {
    let (_dir, engine) = setup(nothing_fits());
    let a = engine.session("admin");
    assert_eq!(
        code(run(&a, "count(collection('dict/dict')/self::node())")),
        "urdr:LIMT0001"
    );
    for (q, want) in [
        ("count(collection('dict/dict'))", "4"),
        ("count(collection('dict'))", "5"),
        ("count(collection('/dict/dict/'))", "4"),
        ("count(collection('dict/dict/extra'))", "1"),
        ("count(collection('dict/none'))", "0"),
        ("exists(collection('dict/dict'))", "true"),
        ("empty(collection('dict/dict'))", "false"),
        ("exists(collection('dict/none'))", "false"),
        ("empty(collection('dict/none'))", "true"),
        (
            "count(collection('dict/dict')) + count(collection('misc'))",
            "5",
        ),
        (
            "let $c := collection('dict/dict') return (count($c), exists($c)) ! string()",
            "4",
        ),
        (
            "(# urdr:xpath1-compatibility yes #) { count(collection('dict/dict')) }",
            "4",
        ),
    ] {
        let got = run(&a, q).unwrap_or_else(|e| panic!("{q}: {e:?}"));
        assert_eq!(got[0], want, "{q}");
    }
    let request = QueryRequest {
        query: "declare variable $c external; count(collection($c))".into(),
        variables: vec![(
            String::new(),
            "c".into(),
            vec![Value::String("dict/dict".into())],
        )],
        ..QueryRequest::default()
    };
    assert_eq!(run_with(&a, &request).unwrap(), ["4"]);
}

#[test]
fn first_nodes_read_only_the_first_documents() {
    // Two letters fit, each about 4.9 KB stored; not all four.
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(10_500),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    let run = run_reading_first;
    let lemmas = "collection('dict/dict')//lemma";
    assert_eq!(
        code(run(&a, &format!("({lemmas}/self::node())[1]"))),
        "urdr:LIMT0001"
    );
    // The letters come in path order (a, b, c, extra/x), whatever order
    // they were stored in.
    for (q, want) in [
        (format!("({lemmas})[1] ! string()"), vec!["auto"]),
        (format!("({lemmas})[2] ! string()"), vec!["abeceda"]),
        (format!("({lemmas})[3] ! string()"), vec!["brána"]),
        (
            format!("({lemmas})[position() le 3] ! string()"),
            vec!["auto", "abeceda", "brána"],
        ),
        (
            format!("({lemmas})[position() lt 3] ! string()"),
            vec!["auto", "abeceda"],
        ),
        (format!("head({lemmas}) ! string()"), vec!["auto"]),
        (
            format!("subsequence({lemmas}, 2, 2) ! string()"),
            vec!["abeceda", "brána"],
        ),
        (
            format!("subsequence({lemmas}, 0, 2) ! string()"),
            vec!["auto"],
        ),
        (format!("({lemmas})[0] ! string()"), vec![]),
        (format!("({lemmas})[position() le 0] ! string()"), vec![]),
        // Looking around the first node reads its document whole.
        (format!("({lemmas})[1]/../@search ! string()"), vec!["auto"]),
        (
            format!("({lemmas})[1]/following::lemma ! string()"),
            vec!["abeceda"],
        ),
        (format!("count(root(({lemmas})[1])//entry)"), vec!["2"]),
        (
            "(doc('dict/dict/c.xml')//lemma)[2] ! string()".into(),
            vec!["celek"],
        ),
        (
            "(collection('dict/dict')//@search)[position() le 2] ! string()".into(),
            vec!["auto", "abeceda"],
        ),
        (
            "(collection('dict/dict/extra')//lemma)[1] ! string()".into(),
            vec!["xylofon"],
        ),
        (
            "(collection('dict/other')//lemma)[1] ! string()".into(),
            vec![],
        ),
        (
            format!("(# urdr:xpath1-compatibility yes #) {{ ({lemmas})[1] ! string() }}"),
            vec!["auto"],
        ),
    ] {
        let got = run(&a, &q).unwrap_or_else(|e| panic!("{q}: {e:?}"));
        assert_eq!(got, want, "{q}");
    }
    // More than there are: every hit, as before, which the limit stops.
    assert_eq!(
        code(run(&a, &format!("({lemmas})[position() le 100]"))),
        "urdr:LIMT0001"
    );
}

/// A scan both counted and used through its nodes, or used through a
/// position that is not among the first, is read as before.
#[test]
fn other_uses_still_read_the_hits() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let lemmas = "collection('dict/dict')//lemma";
    for (q, want) in [
        (
            format!("let $l := {lemmas} return (count($l), $l[last()] ! string())"),
            vec!["7", "xylofon"],
        ),
        (format!("({lemmas})[last()] ! string()"), vec!["xylofon"]),
        (
            format!("({lemmas})[position() ge 6] ! string()"),
            vec!["celek", "xylofon"],
        ),
        // A predicate of the step counts positions under each parent,
        // not in the whole scan.
        (
            format!("{lemmas}[1] ! string()"),
            vec![
                "auto", "abeceda", "brána", "bratr", "cesta", "celek", "xylofon",
            ],
        ),
        (
            "collection('dict/dict')//entry[2]/lemma ! string()".into(),
            vec!["abeceda", "bratr", "celek"],
        ),
        (
            "collection('dict/dict')/dict/entry[position() le 1]/lemma ! string()".into(),
            vec!["auto", "brána", "cesta", "xylofon"],
        ),
        (format!("count({lemmas}[1])"), vec!["7"]),
        (
            "collection('dict/dict')//entry[position() = last()]/lemma ! string()".into(),
            vec!["abeceda", "bratr", "celek", "xylofon"],
        ),
        (
            "count(collection('dict/dict')//entry[last() = 1])".into(),
            vec!["1"],
        ),
        (format!("count({lemmas}[position() le 1])"), vec!["7"]),
        (format!("count({lemmas}[starts-with(., 'b')])"), vec!["2"]),
        (format!("count({lemmas}[. = 'auto'])"), vec!["1"]),
        (format!("count#1({lemmas})"), vec!["7"]),
        (
            format!("(count({lemmas}), ({lemmas})[1] ! string())"),
            vec!["7", "auto"],
        ),
        (
            "(count(collection('dict/dict')), collection('dict/dict')[1]/dict/entry[1]/@search \
             ! string())"
                .into(),
            vec!["4", "auto"],
        ),
    ] {
        let got = run(&a, &q).unwrap_or_else(|e| panic!("{q}: {e:?}"));
        assert_eq!(got, want, "{q}");
    }
}

#[test]
fn what_is_missing_or_unreadable_still_raises_its_error() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    for q in [
        "count(collection('dict/nowhere')//lemma)",
        "exists(collection('dict/nowhere')//lemma)",
        "(collection('dict/nowhere')//lemma)[1]",
        "count(collection('dict/nowhere'))",
        "empty(collection('dict/nowhere'))",
        "count(collection('nodb/c')//lemma)",
        "count(collection('nodb/c'))",
        "count(doc('dict/dict/nowhere.xml')//lemma)",
        "(doc('dict/dict/nowhere.xml')//lemma)[1]",
        // A name the engine cannot know before the query runs.
        "count(collection(string-join(('dict', 'dict'), '/')))",
        // No context document, so no default collection.
        "count(collection())",
    ] {
        assert_eq!(code(run(&a, q)), "err:FODC0002", "{q}");
    }
    // Not a database's name: as without the count.
    assert_eq!(
        code(run(&a, "count(collection('not a name'))")),
        code(run(&a, "collection('not a name')"))
    );
    assert_eq!(
        code(run(&a, "count(collection(('dict/dict', 'dict/other')))")),
        "err:XPTY0004"
    );

    // A user who may read `other` only.
    a.create_user("u", PASSWORD).unwrap();
    a.create_role("r").unwrap();
    a.add_role("u", "r").unwrap();
    a.grant(
        "r",
        Grant::Collection {
            database: "dict".into(),
            collection: "other".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let u = engine.session("u");
    assert_eq!(one(&u, "count(collection('dict/other')//entry)"), "1");
    assert_eq!(one(&u, "count(collection('dict/other'))"), "1");
    // The whole database is what the user may read of it.
    assert_eq!(one(&u, "count(collection('dict')//entry)"), "1");
    assert_eq!(one(&u, "count(collection('dict')//lemma)"), "0");
    assert_eq!(one(&u, "count(collection('dict'))"), "1");
    assert_eq!(
        run(&u, "(collection('dict')//entry)[1]/@search ! string()").unwrap(),
        ["auto"]
    );
    for q in [
        "count(collection('dict/dict')//lemma)",
        "exists(collection('dict/dict')//lemma)",
        "(collection('dict/dict')//lemma)[1]",
        "count(collection('dict/dict'))",
        "count(doc('dict/dict/a.xml')//lemma)",
        "count(collection('misc/m')//lemma)",
        "count(collection('misc'))",
    ] {
        assert_eq!(code(run(&u, q)), "err:FODC0002", "{q}");
    }
}

/// An update whose target is the first node of a scan reads that node's
/// document whole and saves it whole.
#[test]
fn an_update_of_the_first_node_keeps_the_rest_of_its_document() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let update = |q: &str| {
        let request = QueryRequest {
            query: q.into(),
            ..QueryRequest::default()
        };
        a.execute_update(&request, &CancelToken::new())
            .unwrap()
            .items
            .for_each(|i| drop(i.unwrap()));
    };
    update("delete node (collection('dict/dict')//lemma)[1]");
    assert_eq!(one(&a, "count(collection('dict/dict')//lemma)"), "6");
    assert_eq!(
        run(
            &a,
            "doc('dict/dict/a.xml')/dict/entry ! (@search || ':' || lemma)"
        )
        .unwrap(),
        ["auto:", "abeceda:abeceda"]
    );
    assert_eq!(
        one(&a, "string-length(doc('dict/dict/a.xml')/dict/note) > 3000"),
        "true"
    );
    update(
        "if (count(collection('dict/dict')//lemma) = 6) \
         then rename node head(collection('dict/dict')//sub) as 'first' else ()",
    );
    assert_eq!(
        run(&a, "collection('dict/dict')//first/@n ! string()").unwrap(),
        ["auto"]
    );
    assert_eq!(one(&a, "count(collection('dict/dict')//sub)"), "6");
    // Its dict, two entries, one lemma left, two subs (one renamed) and
    // the note.
    assert_eq!(one(&a, "count(doc('dict/dict/a.xml')//*)"), "7");
}

fn t_run(t: &Transaction, query: &str) -> Vec<String> {
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    t.execute(&request, &CancelToken::new())
        .unwrap()
        .items
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect()
}

/// The counts are those of the snapshot the query reads: documents
/// stored, replaced or deleted since the last query count at once, and
/// an open transaction counts its own changes, which nobody else sees
/// before it commits.
#[test]
fn counts_follow_what_the_query_can_see() {
    // One letter fits, for the first nodes; a collection of them does not.
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(6_000),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    let seen = |s: &Session| {
        [
            "count(collection('dict/dict')//lemma)",
            "count(collection('dict/dict'))",
            "exists(collection('dict/none')//lemma)",
            "count(collection('dict/none'))",
        ]
        .map(|q| one(s, q))
    };
    assert_eq!(seen(&a), ["7", "4", "false", "0"]);
    a.store_document(
        "dict",
        "dict/d.xml",
        StoreMode::Create,
        letter(&["dům", "den", "dech"]).into_bytes(),
    )
    .unwrap();
    assert_eq!(seen(&a), ["10", "5", "false", "0"]);
    a.store_document(
        "dict",
        "dict/d.xml",
        StoreMode::Upsert,
        letter(&["dům"]).into_bytes(),
    )
    .unwrap();
    assert_eq!(seen(&a), ["8", "5", "false", "0"]);
    a.delete_document("dict", "dict/a.xml").unwrap();
    assert_eq!(seen(&a), ["6", "4", "false", "0"]);

    let t = a.begin("dict").unwrap();
    t.store_document(
        "none/n.xml",
        StoreMode::Create,
        letter(&["nic", "noc"]).into_bytes(),
    )
    .unwrap();
    t.delete_document("dict/b.xml").unwrap();
    let in_txn = |q: &str| t_run(&t, q).remove(0);
    assert_eq!(in_txn("count(collection('dict/dict')//lemma)"), "4");
    assert_eq!(in_txn("count(collection('dict/dict'))"), "3");
    assert_eq!(in_txn("exists(collection('dict/none')//lemma)"), "true");
    assert_eq!(in_txn("count(collection('dict/none')//lemma)"), "2");
    assert_eq!(in_txn("count(collection('dict/none'))"), "1");
    assert_eq!(
        t_run(
            &t,
            "(collection('dict/none')//lemma)[position() le 2] ! string()"
        ),
        ["nic", "noc"]
    );
    assert_eq!(
        t_run(&t, "(collection('dict/dict')//lemma)[1] ! string()"),
        ["cesta"]
    );
    // Outside, nothing has changed yet.
    assert_eq!(seen(&a), ["6", "4", "false", "0"]);
    t.commit().unwrap();
    assert_eq!(seen(&a), ["4", "3", "true", "1"]);

    let t = a.begin("dict").unwrap();
    t.delete_document("none/n.xml").unwrap();
    t.rollback().unwrap();
    assert_eq!(seen(&a), ["4", "3", "true", "1"]);
}

/// A small deterministic generator, so the test needs no dependency.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % n
    }
}

/// A random document of nested `a`, `b` and `c` elements, some in a
/// namespace, with `n` and `m` attributes, a few levels deep.
fn random_document(rng: &mut Rng) -> String {
    fn element(rng: &mut Rng, depth: usize, out: &mut String) {
        let name = ["a", "b", "c", "x:a"][rng.below(4)];
        out.push('<');
        out.push_str(name);
        if rng.below(3) == 0 {
            out.push_str(&format!(" n=\"{}\"", rng.below(5)));
        }
        if rng.below(5) == 0 {
            out.push_str(" m=\"1\"");
        }
        out.push('>');
        if depth < 4 {
            for _ in 0..rng.below(4) {
                element(rng, depth + 1, out);
            }
        }
        if rng.below(3) == 0 {
            out.push_str("text");
        }
        out.push_str(&format!("</{name}>"));
    }
    let mut out = String::from("<r xmlns:x=\"urn:x\">");
    for _ in 0..rng.below(6) {
        element(rng, 0, &mut out);
    }
    out.push_str("</r>");
    out
}

/// Each shortcut gives what the same question gives when it is asked so
/// that the engine must read the nodes, over random documents in a
/// collection with sub-collections, before and after documents are
/// replaced and deleted.
#[test]
fn shortcuts_agree_with_reading_the_nodes() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    for c in ["c", "c/sub", "c/sub/deep", "e"] {
        a.create_collection("d", c).unwrap();
    }
    let mut rng = Rng(20_261_125);
    let places = ["c", "c/sub", "c/sub/deep", "e"];
    let mut stored: Vec<String> = Vec::new();
    for round in 0..3 {
        // Store some new documents, replace some and delete some.
        for i in 0..8 {
            let path = format!(
                "{}/{}{i:02}.xml",
                places[rng.below(4)],
                ["k", "f", "z"][round % 3]
            );
            a.store_document(
                "d",
                &path,
                StoreMode::Upsert,
                random_document(&mut rng).into_bytes(),
            )
            .unwrap();
            if !stored.contains(&path) {
                stored.push(path);
            }
        }
        if round > 0 {
            for _ in 0..4 {
                let path = stored.swap_remove(rng.below(stored.len()));
                a.delete_document("d", &path).unwrap();
            }
        }
        let sources = [
            "collection('d/c')".to_owned(),
            "collection('d/c/sub')".to_owned(),
            "collection('d/c/sub/deep')".to_owned(),
            "collection('d/e')".to_owned(),
            "collection('d')".to_owned(),
            format!("doc('d/{}')", stored[rng.below(stored.len())]),
        ];
        let paths = [
            "//a",
            "/r/a/b",
            "//a//c",
            "/r//b/c",
            "//*:a",
            "//Q{urn:x}a/b",
            "//@n",
            "//b/@m",
            "/r/*",
            "//*",
            "//@*",
            "//nothing",
        ];
        // Several uses in one query, each of a scan of its own, with a
        // separator between their results.
        let all = |of: &str, uses: &[String]| {
            let query: Vec<String> = uses.iter().map(|u| u.replace("{}", of)).collect();
            run(&a, &query.join(", '|', ")).unwrap_or_else(|e| panic!("{of}: {e:?}"))
        };
        let counts: Vec<String> = ["count({})", "exists({})", "empty({})"]
            .map(str::to_owned)
            .to_vec();
        // The nodes are told apart by where they are.
        let show = "! (base-uri(.) || ' ' || path(.))";
        let firsts: Vec<String> = [
            "({})[1]",
            "({})[2]",
            "({})[7]",
            "({})[position() le 1]",
            "({})[position() le 5]",
            "({})[position() lt 30]",
            "({})[position() le 1000]",
            "head({})",
            "subsequence({}, 1, 4)",
            "subsequence({}, 3, 2)",
            "subsequence({}, 0, 2)",
            "subsequence({}, 9, 40)",
            "subsequence({}, 2, 0)",
        ]
        .iter()
        .map(|u| format!("{u} {show}"))
        .collect();
        // Staying inside the first nodes reads them in part.
        let in_part: Vec<String> = ["({})[1]", "({})[position() le 3]", "subsequence({}, 2, 3)"]
            .iter()
            .map(|u| format!("{u} ! string(.)"))
            .collect();
        for source in &sources {
            // The collection itself.
            if source.starts_with("collection") {
                // A step after it keeps it from being recognised.
                let documents = format!("{source}/self::node()");
                assert_eq!(
                    all(source, &counts),
                    all(&documents, &counts),
                    "round {round}: {source}"
                );
            }
            for path in paths {
                let scan = format!("{source}{path}");
                let nodes = format!("{scan}/self::node()");
                for uses in [&counts, &firsts, &in_part] {
                    assert_eq!(
                        all(&scan, uses),
                        all(&nodes, uses),
                        "round {round}: {scan} in {uses:?}"
                    );
                }
                // Alone, so that nothing else in the query reads the
                // documents.
                let alone = &firsts[rng.below(firsts.len())..][..1];
                assert_eq!(
                    all(&scan, alone),
                    all(&nodes, alone),
                    "round {round}: {scan} in {alone:?}"
                );
            }
        }
    }
}

/// A count with a condition the value index decides reads no document:
/// the index's hits are exactly the nodes the condition keeps.
#[test]
fn counted_conditions_read_no_document() {
    let (_dir, engine) = setup(nothing_fits());
    let a = engine.session("admin");
    let c = "collection('dict/dict')";
    let fold = "'urn:urdr:collation:fold'";
    // Asked so that the nodes are needed, the hit's document is read.
    assert_eq!(
        code(run(
            &a,
            &format!("count({c}//lemma[. = 'auto']/self::node())")
        )),
        "urdr:LIMT0001"
    );
    for (q, want) in [
        (format!("count({c}//lemma[. = 'auto'])"), "1"),
        (format!("count({c}//lemma['auto' = .])"), "1"),
        (format!("count({c}//lemma[. eq 'auto'])"), "1"),
        (format!("count({c}//lemma[. = 'nic'])"), "0"),
        (format!("exists({c}//lemma[. = 'bratr'])"), "true"),
        (format!("empty({c}//lemma[. = 'bratr'])"), "false"),
        (format!("exists({c}//lemma[. = 'nic'])"), "false"),
        (format!("count({c}//lemma[starts-with(., 'b')])"), "2"),
        (format!("count({c}//lemma[starts-with(., 'ce')])"), "2"),
        (format!("exists({c}//lemma[starts-with(., 'x')])"), "true"),
        // The condition on an attribute or a child of the counted node.
        // `other/o.xml` has an entry for "auto" too, outside the
        // collection.
        (format!("count({c}//entry[@search = 'auto'])"), "1"),
        (format!("count({c}//entry[@search eq 'auto'])"), "1"),
        (format!("count({c}//entry[starts-with(@search, 'a')])"), "2"),
        (format!("count({c}//entry[lemma = 'cesta'])"), "1"),
        (format!("count({c}//entry[@* = 'celek'])"), "1"),
        (format!("count({c}/dict/entry/sub[@n = 'bratr'])"), "1"),
        (
            "count(collection('dict')//entry[@search = 'auto'])".into(),
            "2",
        ),
        (
            "count(collection('dict/other')//entry[@search = 'auto'])".into(),
            "1",
        ),
        (
            "count(collection('dict/none')//entry[@search = 'auto'])".into(),
            "0",
        ),
        (
            "count(doc('dict/dict/a.xml')//lemma[starts-with(., 'a')])".into(),
            "2",
        ),
        (
            "count(doc('dict/dict/b.xml')//lemma[starts-with(., 'a')])".into(),
            "0",
        ),
        // Exact values tell case and accents apart; the fold collation
        // does not.
        (format!("count({c}//lemma[. = 'Auto'])"), "0"),
        (format!("count({c}//lemma[. = 'brana'])"), "0"),
        (
            format!("count({c}//lemma[starts-with(., 'BRA', {fold})])"),
            "2",
        ),
        (
            format!("declare default collation {fold}; count({c}//lemma[. = 'BRANA'])"),
            "1",
        ),
        (
            format!("declare default collation {fold}; count({c}//entry[@search = 'Brána'])"),
            "1",
        ),
        // Several in one query.
        (
            format!("count({c}//lemma[. = 'auto']) + count({c}//lemma[starts-with(., 'c')])"),
            "3",
        ),
        (
            format!(
                "(# urdr:xpath1-compatibility yes #) {{ count({c}//entry[@search = 'auto']) }}"
            ),
            "1",
        ),
        // The note is some 4 KB of text; the index holds its first 200
        // bytes, which decide a shorter value.
        (format!("count({c}//note[. = 'auto'])"), "0"),
        (format!("count({c}//note[starts-with(., '0 ')])"), "4"),
    ] {
        assert_eq!(one(&a, &q), want, "{q}");
    }
    // The value from an external variable.
    let with = |query: &str, value: Value| {
        run_with(
            &a,
            &QueryRequest {
                query: format!("declare variable $w external; {query}"),
                variables: vec![(String::new(), "w".into(), vec![value])],
                ..QueryRequest::default()
            },
        )
    };
    let counted = format!("count({c}//lemma[. = $w])");
    assert_eq!(with(&counted, Value::String("auto".into())).unwrap(), ["1"]);
    let untyped = Value::Atomic {
        type_name: "xs:untypedAtomic".into(),
        lexical: "auto".into(),
    };
    assert_eq!(with(&counted, untyped).unwrap(), ["1"]);
    // A value that does not compare as a string is the query's to
    // compare, with the documents.
    assert_eq!(code(with(&counted, Value::Integer(1))), "urdr:LIMT0001");
    let uri = Value::Atomic {
        type_name: "xs:anyURI".into(),
        lexical: "auto".into(),
    };
    assert_eq!(code(with(&counted, uri)), "urdr:LIMT0001");
}

/// The first nodes a condition keeps come from the value index too, and
/// only their documents are read.
#[test]
fn first_nodes_of_a_condition_read_only_their_documents() {
    // Two letters fit; lemmas starting with "a", "b" or "c" are in three.
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(10_500),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    let run = run_reading_first;
    let c = "collection('dict/dict')";
    // Every note starts alike, in four documents: asked so that all of
    // them are needed, they do not fit.
    let notes = format!("{c}//note[starts-with(., '0 ')]");
    assert_eq!(
        code(run(&a, &format!("({notes}/self::node())[1] ! name()"))),
        "urdr:LIMT0001"
    );
    assert_eq!(
        code(run(&a, &format!("{notes}[last()] ! name()"))),
        "urdr:LIMT0001"
    );
    for (q, want) in [
        (
            format!("({c}//lemma[starts-with(., 'c')])[1] ! string()"),
            vec!["cesta"],
        ),
        (
            format!("({c}//lemma[starts-with(., 'b')])[position() le 2] ! string()"),
            vec!["brána", "bratr"],
        ),
        (
            format!("head({c}//entry[@search = 'celek'])/lemma ! string()"),
            vec!["celek"],
        ),
        (
            format!("({c}//entry[lemma = 'xylofon'])[1]/@search ! string()"),
            vec!["xylofon"],
        ),
        // The first in path order: a.xml, then b.xml.
        (
            format!("({notes})[1] ! base-uri(.)"),
            vec!["/dict/dict/a.xml"],
        ),
        (
            format!("({notes})[position() le 2] ! (../entry[1]/@search ! string())"),
            vec!["auto", "brána"],
        ),
        (
            format!("subsequence({notes}, 2, 1) ! (../entry[2]/lemma ! string())"),
            vec!["bratr"],
        ),
    ] {
        let got = run(&a, &q).unwrap_or_else(|e| panic!("{q}: {e:?}"));
        assert_eq!(got, want, "{q}");
    }
}

/// What the value index cannot decide is still read and filtered by the
/// query: a wrapper element (no value entry), a value longer than the
/// index keeps, `eq` and `starts-with` on a child that may occur twice.
#[test]
fn conditions_the_index_cannot_decide_read_the_hits() {
    let c = "collection('dict/dict')";
    let long = padding();
    let undecided = [
        // `entry` has only element children: the index has a marker for
        // it, not its value.
        (format!("count({c}//entry[. = 'autoauto'])"), "0"),
        (format!("count({c}//entry[. = 'auto'])"), "1"),
        // The whole note, far past the 200 bytes the index holds.
        (format!("count({c}//note[. = '{long}'])"), "4"),
        (format!("count({c}//note[starts-with(., '{long}')])"), "4"),
        (format!("count({c}//entry[lemma eq 'auto'])"), "1"),
        (format!("count({c}//entry[starts-with(lemma, 'b')])"), "2"),
    ];
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    for (q, want) in &undecided {
        assert_eq!(one(&a, q), *want, "{q}");
    }
    let (_dir, engine) = setup(nothing_fits());
    let a = engine.session("admin");
    for (q, _) in &undecided {
        assert_eq!(code(run(&a, q)), "urdr:LIMT0001", "{q}");
    }
    // A child that occurs twice fails `eq` as it did before.
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    a.store_document(
        "dict",
        "dict/two.xml",
        StoreMode::Create,
        b"<dict><entry><lemma>dva</lemma><lemma>dvoje</lemma></entry></dict>".to_vec(),
    )
    .unwrap();
    assert_eq!(
        code(run(&a, &format!("count({c}//entry[lemma eq 'dva'])"))),
        "err:XPTY0004"
    );
    assert_eq!(
        code(run(
            &a,
            &format!("count({c}//entry[starts-with(lemma, 'dv')])")
        )),
        "err:XPTY0004"
    );
    // A general comparison is true for the entry once, whichever lemma
    // matches.
    assert_eq!(one(&a, &format!("count({c}//entry[lemma = 'dva'])")), "1");
    a.store_document(
        "dict",
        "dict/twice.xml",
        StoreMode::Create,
        b"<dict><entry><lemma>dva</lemma><lemma>dva</lemma></entry></dict>".to_vec(),
    )
    .unwrap();
    assert_eq!(one(&a, &format!("count({c}//entry[lemma = 'dva'])")), "2");
    assert_eq!(one(&a, &format!("count({c}//lemma[. = 'dva'])")), "3");
}

/// Words for [`valued_document`]: plain ones, some that differ only in
/// case, accents or white space, and two longer than the 200 bytes the
/// value index keeps of a value, alike in those bytes.
fn words() -> Vec<String> {
    let long = "dlouhé slovo ".repeat(20);
    let mut words: Vec<String> = [
        "auto", "Auto", "áuto", "aut", "automat", " auto", "auto ", "b", "", "chata", "CHATA",
    ]
    .map(str::to_owned)
    .to_vec();
    words.push(format!("{long}x"));
    words.push(format!("{long}y"));
    words
}

/// A random document of `e` elements with a `t` attribute and `l`
/// children, sometimes several, with values from `words`; some `l` have
/// their text in a child element (a wrapper, which the value index keeps
/// no value of) or around one (mixed content, which it does).
fn valued_document(rng: &mut Rng, words: &[String]) -> String {
    let mut out = String::from("<r>");
    for _ in 0..rng.below(7) {
        out.push_str("<e");
        if rng.below(4) > 0 {
            out.push_str(&format!(" t=\"{}\"", words[rng.below(words.len())]));
        }
        if rng.below(6) == 0 {
            out.push_str(&format!(" u=\"{}\"", words[rng.below(words.len())]));
        }
        out.push('>');
        for _ in 0..rng.below(4) {
            let w = &words[rng.below(words.len())];
            match rng.below(6) {
                0 => out.push_str(&format!("<l><i>{w}</i></l>")),
                1 => out.push_str(&format!("<l><i>a</i>{w}</l>")),
                _ => out.push_str(&format!("<l>{w}</l>")),
            }
        }
        if rng.below(8) == 0 {
            out.push_str(&words[rng.below(words.len())]);
        }
        out.push_str("</e>");
    }
    out.push_str("</r>");
    out
}

/// Counts and first nodes under a value condition give what filtering
/// every node gives: asked through a `self::` step, no index takes part
/// and the query compares every node itself. Values that differ in case,
/// accents and white space, values longer than the index keeps, wrapper
/// elements and repeated children are all among them.
#[test]
fn conditions_agree_with_filtering_every_node() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    for c in ["c", "c/sub", "e"] {
        a.create_collection("d", c).unwrap();
    }
    let words = words();
    let mut rng = Rng(20_261_126);
    let places = ["c", "c/sub", "e"];
    let fold = "'urn:urdr:collation:fold'";
    let outcome = |query: &str| run(&a, query).map_err(|e| e.code.to_string());
    for round in 0..2 {
        for i in 0..7 {
            let path = format!("{}/{}{i}.xml", places[rng.below(3)], ["k", "f"][round]);
            a.store_document(
                "d",
                &path,
                StoreMode::Upsert,
                valued_document(&mut rng, &words).into_bytes(),
            )
            .unwrap();
        }
        // The values asked for: the words, starts of them, and one in
        // capitals.
        let mut values: Vec<String> = words.clone();
        values.extend(["a", "au", "AU", "ch", "dlouhé", "nic"].map(str::to_owned));
        values.push(words[11].chars().take(150).collect());
        values.push(words[11].chars().take(230).collect());
        // The node tested, and the same node reached without an index.
        let nodes = [
            ("//l", "//self::l"),
            ("//e", "//self::e"),
            ("/r/e", "/r/self::node()/e"),
        ];
        for source in [
            "collection('d/c')",
            "collection('d')",
            "collection('d/c/sub')",
        ] {
            for value in &values {
                let (node, plain) = nodes[rng.below(nodes.len())];
                let of_e = node != "//l";
                let mut conditions = vec![
                    format!(". = '{value}'"),
                    format!("'{value}' = ."),
                    format!(". eq '{value}'"),
                    format!("starts-with(., '{value}')"),
                    format!("starts-with(., '{value}', {fold})"),
                ];
                if of_e {
                    conditions.extend([
                        format!("@t = '{value}'"),
                        format!("@t eq '{value}'"),
                        format!("starts-with(@t, '{value}')"),
                        format!("starts-with(@t, '{value}', {fold})"),
                        format!("@* = '{value}'"),
                        format!("l = '{value}'"),
                    ]);
                }
                for condition in &conditions {
                    for prolog in ["", "declare default collation 'urn:urdr:collation:fold'; "] {
                        let uses = |scan: &str| {
                            format!(
                                "{prolog}count({scan}), '|', exists({scan}), empty({scan}), '|', \
                                 ({scan})[1] ! path(.), '|', \
                                 ({scan})[position() le 3] ! (base-uri(.) || path(.)), '|', \
                                 subsequence({scan}, 2, 2) ! path(.)"
                            )
                        };
                        let scan = format!("{source}{node}[{condition}]");
                        let filtered = format!("{source}{plain}[{condition}]");
                        assert_eq!(
                            outcome(&uses(&scan)),
                            outcome(&uses(&filtered)),
                            "round {round}: {prolog}{scan}"
                        );
                    }
                }
                // A child that may occur twice: `eq` and `starts-with`
                // fail then, with or without the count. These are asked
                // as before, through the index and then the query.
                if of_e {
                    for condition in [
                        format!("l eq '{value}'"),
                        format!("starts-with(l, '{value}')"),
                    ] {
                        let scan = format!("{source}{node}[{condition}]");
                        assert_eq!(
                            outcome(&format!("count({scan})")),
                            outcome(&format!("count({scan}/self::node())")),
                            "round {round}: {scan}"
                        );
                    }
                }
            }
        }
    }
}

/// A stylesheet's `count(collection(...))` lists the collection too, in
/// XSLT 1.0 compatibility mode as well, and when the stylesheet strips
/// type annotations from what it reads.
#[test]
fn stylesheets_count_collections_without_reading_them() {
    let (_dir, engine) = setup(nothing_fits());
    for (version, more) in [
        ("3.0", ""),
        ("1.0", ""),
        ("3.0", " input-type-annotations=\"strip\""),
    ] {
        let stylesheet = format!(
            r#"<xsl:stylesheet version="{version}"{more}
                   xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                 <xsl:output method="text"/>
                 <xsl:template name="xsl:initial-template">
                   <xsl:value-of select="count(collection('/dict/dict'))"/>
                   <xsl:text> </xsl:text>
                   <xsl:value-of select="exists(collection('/dict/none'))"/>
                 </xsl:template>
               </xsl:stylesheet>"#
        );
        let r = TransformRequest {
            stylesheet_text: Some(stylesheet.into_bytes()),
            ..TransformRequest::default()
        };
        let out = engine
            .session("admin")
            .transform(&r, &CancelToken::new())
            .unwrap_or_else(|e| panic!("version {version}{more}: {e:?}"));
        assert_eq!(
            String::from_utf8(out.principal.data).unwrap().trim(),
            "4 false",
            "version {version}{more}"
        );
    }
}
