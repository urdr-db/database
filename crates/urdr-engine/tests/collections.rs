//! `fn:collection`, `fn:uri-collection`, `fn:doc` and `fn:doc-available`
//! over stored documents (decisions `collection-uris` and
//! `collection-reads`).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, Grant, Privilege, QueryLimits,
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

/// Database `dict`: collection `dict` with three letters, sub-collection
/// `dict/extra` with one more, and `other` with one document. Database
/// `misc` with one document.
fn setup(limits: QueryLimits) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin)))
        .unwrap()
        .with_limits(limits);
    let a = engine.session("admin");
    a.create_database("dict").unwrap();
    a.create_database("misc").unwrap();
    for c in ["dict", "dict/extra", "other"] {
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
        let entries: String = words
            .iter()
            .map(|w| {
                format!(
                    "<entry search=\"{w}\"><lemma>{w}</lemma><subEntry search=\"{w}-sub\"/></entry>"
                )
            })
            .collect();
        store(
            "dict",
            &format!("dict/{name}"),
            format!("<dict>{entries}<note>{}</note></dict>", padding()),
        );
    }
    store(
        "dict",
        "dict/extra/x.xml",
        format!(
            "<dict><entry search=\"auto\"><lemma>auto</lemma></entry><note>{}</note></dict>",
            padding()
        ),
    );
    store(
        "dict",
        "other/o.xml",
        "<other><entry search=\"auto\"/></other>".into(),
    );
    store("misc", "m/1.xml", "<misc/>".into());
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
    let mut items = run(s, query).unwrap();
    assert_eq!(items.len(), 1, "{query}: {items:?}");
    items.remove(0)
}

fn code(r: Result<Vec<String>, EngineError>) -> String {
    r.err().unwrap().code.to_string()
}

#[test]
fn a_collection_holds_its_documents_and_sub_collections_in_path_order() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    assert_eq!(
        run(&a, "collection('dict/dict') ! string(*/entry[1]/@search)").unwrap(),
        ["auto", "brána", "cesta", "auto"]
    );
    assert_eq!(
        run(&a, "uri-collection('/dict/dict/')").unwrap(),
        [
            "/dict/dict/a.xml",
            "/dict/dict/b.xml",
            "/dict/dict/c.xml",
            "/dict/dict/extra/x.xml"
        ]
    );
    // The database alone: every collection.
    assert_eq!(one(&a, "count(collection('dict'))"), "5");
    // Path results come out in the same order.
    assert_eq!(
        one(&a, "string-join(collection('dict/dict')//lemma, ' ')"),
        "auto abeceda brána bratr cesta celek auto"
    );
    // Another database in the same query.
    assert_eq!(
        one(&a, "count((collection('dict/other'), doc('misc/m/1.xml')))"),
        "2"
    );
}

#[test]
fn doc_gives_one_document_and_the_same_node_each_time() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    assert_eq!(
        one(&a, "doc('dict/dict/b.xml')/dict/entry[1]/@search/string()"),
        "brána"
    );
    assert_eq!(
        one(&a, "doc('dict/dict/b.xml') is doc('/dict/dict/b.xml')"),
        "true"
    );
    assert_eq!(
        one(&a, "doc('dict/dict/a.xml') is collection('dict/dict')[1]"),
        "true"
    );
    assert_eq!(one(&a, "doc-available('dict/dict/a.xml')"), "true");
    assert_eq!(one(&a, "doc-available('dict/dict/zzz.xml')"), "false");
    assert!(run(&a, "doc(())").unwrap().is_empty());
    // The context document is the same node as the one doc() names.
    let request = QueryRequest {
        query: "(. is doc('dict/dict/c.xml'), count(collection()))".into(),
        context: Some(DocumentRef {
            database: "dict".into(),
            path: "dict/c.xml".into(),
        }),
        ..QueryRequest::default()
    };
    assert_eq!(run_with(&a, &request).unwrap(), ["true", "4"]);
}

#[test]
fn missing_and_unreadable_documents_raise_fodc_errors() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    assert_eq!(code(run(&a, "doc('dict/dict/zzz.xml')")), "err:FODC0002");
    assert_eq!(code(run(&a, "collection('dict/nope')")), "err:FODC0002");
    assert_eq!(code(run(&a, "collection('nodb/x')")), "err:FODC0002");
    assert_eq!(code(run(&a, "collection('dict/..')")), "err:FODC0004");
    assert_eq!(code(run(&a, "doc('dict')")), "err:FODC0005");
    // No context document: no default collection.
    assert_eq!(code(run(&a, "collection()")), "err:FODC0002");
    // A name the engine cannot know before the query runs.
    assert_eq!(
        code(run(&a, "collection(concat('dict/', 'dict'))")),
        "err:FODC0002"
    );
    // A call that is never made does not fail the query.
    assert_eq!(
        one(&a, "if (1 = 2) then doc('dict/dict/zzz.xml') else 'ok'"),
        "ok"
    );
}

#[test]
fn names_can_come_from_external_variables() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let request = QueryRequest {
        query: "declare variable $c external; declare variable $w external; \
                collection($c)//entry[@search = $w]/lemma/string()"
            .into(),
        variables: vec![
            (
                String::new(),
                "c".into(),
                vec![Value::String("dict/dict".into())],
            ),
            (
                String::new(),
                "w".into(),
                vec![Value::String("cesta".into())],
            ),
        ],
        ..QueryRequest::default()
    };
    assert_eq!(run_with(&a, &request).unwrap(), ["cesta"]);
}

#[test]
fn indexed_lookups_read_only_the_documents_with_hits() {
    // Each letter is about 4 KB stored: the memory limit lets a query
    // read one or two of them, not the whole collection.
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(12_000),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    let run = run_reading_first;
    // Exact value, through the value index.
    assert_eq!(
        run(
            &a,
            "collection('dict/dict')//entry[@search = 'bratr']/lemma/string()"
        )
        .unwrap(),
        ["bratr"]
    );
    assert_eq!(
        run(
            &a,
            "collection('dict/dict')//subEntry[@search = 'celek-sub']/../@search/string()"
        )
        .unwrap(),
        ["celek"]
    );
    assert_eq!(
        run(
            &a,
            "collection('dict/dict')//lemma[. = 'auto'] ! (root(.) is doc('dict/dict/a.xml'))"
        )
        .unwrap(),
        ["true", "false"]
    );
    // Prefix.
    assert_eq!(
        run(
            &a,
            "collection('dict/dict')//entry[starts-with(lemma, 'ce')]/lemma/string()"
        )
        .unwrap(),
        ["cesta", "celek"]
    );
    // fn:doc as a source too.
    assert_eq!(
        one(
            &a,
            "count(doc('dict/dict/c.xml')//entry[@search = 'celek'])"
        ),
        "1"
    );
    assert!(
        run(&a, "collection('dict/dict')//entry[@search = 'nothing']")
            .unwrap()
            .is_empty()
    );
    // Without an index to narrow it, the whole collection would be read.
    assert_eq!(
        code(run(
            &a,
            "collection('dict/dict')//entry[contains(@search, 'r')]"
        )),
        "urdr:LIMT0001"
    );
}

/// The engine keeps each collection's list of documents between queries:
/// a document stored, replaced or deleted since the last query is seen by
/// the next, and a user who may read fewer sub-collections gets a list of
/// their own.
#[test]
fn queries_see_documents_changed_since_the_last_query() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let lookup = "collection('dict/dict')//entry[@search = 'auto'] ! base-uri(.)";
    let uris = "uri-collection('dict/dict')";
    assert_eq!(
        run(&a, lookup).unwrap(),
        ["/dict/dict/a.xml", "/dict/dict/extra/x.xml"]
    );
    assert_eq!(run(&a, uris).unwrap().len(), 4);
    a.store_document(
        "dict",
        "dict/d.xml",
        StoreMode::Create,
        b"<dict><entry search='auto'/></dict>".to_vec(),
    )
    .unwrap();
    assert_eq!(
        run(&a, lookup).unwrap(),
        [
            "/dict/dict/a.xml",
            "/dict/dict/d.xml",
            "/dict/dict/extra/x.xml"
        ]
    );
    assert_eq!(run(&a, uris).unwrap().len(), 5);
    a.delete_document("dict", "dict/a.xml").unwrap();
    assert_eq!(
        run(&a, lookup).unwrap(),
        ["/dict/dict/d.xml", "/dict/dict/extra/x.xml"]
    );
    assert_eq!(
        run(&a, uris).unwrap(),
        [
            "/dict/dict/b.xml",
            "/dict/dict/c.xml",
            "/dict/dict/d.xml",
            "/dict/dict/extra/x.xml"
        ]
    );
    a.store_document(
        "dict",
        "dict/d.xml",
        StoreMode::Replace,
        b"<dict><entry search='bratr'/></dict>".to_vec(),
    )
    .unwrap();
    assert_eq!(run(&a, lookup).unwrap(), ["/dict/dict/extra/x.xml"]);
    a.drop_collection("dict", "dict/extra").unwrap();
    assert!(run(&a, lookup).unwrap().is_empty());
    assert_eq!(run(&a, uris).unwrap().len(), 3);

    // The same collection, listed for a user who may read less.
    assert_eq!(one(&a, "count(collection('dict'))"), "4");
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
    assert_eq!(one(&u, "count(collection('dict'))"), "1");
    assert_eq!(
        run(
            &u,
            "collection('dict')//entry[@search = 'auto'] ! base-uri(.)"
        )
        .unwrap(),
        ["/dict/other/o.xml"]
    );
    assert_eq!(one(&a, "count(collection('dict'))"), "4");
}

#[test]
fn explain_shows_scans_over_collections() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let plan = a
        .explain(&QueryRequest {
            query: "collection('dict/dict')//entry[@search = 'x']".into(),
            ..QueryRequest::default()
        })
        .unwrap();
    assert!(plan.contains("IndexScan #0 path-index //entry"), "{plan}");
    assert!(plan.contains("From"), "{plan}");
    assert!(plan.contains("Value-index @search equal to"), "{plan}");
}

#[test]
fn collections_hold_only_what_the_user_may_read() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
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
    assert_eq!(one(&u, "count(collection('dict/other'))"), "1");
    assert_eq!(one(&u, "count(collection('dict'))"), "1");
    assert_eq!(code(run(&u, "collection('dict/dict')")), "err:FODC0002");
    assert_eq!(code(run(&u, "doc('dict/dict/a.xml')")), "err:FODC0002");
    assert_eq!(
        code(run(&u, "collection('dict/dict')//entry[@search = 'auto']")),
        "err:FODC0002"
    );
    assert_eq!(code(run(&u, "doc('misc/m/1.xml')")), "err:FODC0002");
}

const FOLD: &str = "urn:urdr:collation:fold";

#[test]
fn the_fold_collation_ignores_accents_and_case() {
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    assert_eq!(
        one(&a, &format!("compare('VŠEMÍR', 'vsemir', '{FOLD}')")),
        "0"
    );
    assert_eq!(
        one(&a, &format!("starts-with('Brána', 'BRA', '{FOLD}')")),
        "true"
    );
    assert_eq!(
        one(&a, &format!("contains('Všemír', 'EMI', '{FOLD}')")),
        "true"
    );
    assert_eq!(
        one(
            &a,
            &format!(
                "declare default collation '{FOLD}'; \
                 string-join(('Brána' = 'BRANA', 'a' eq 'Á', 'a' lt 'B') ! string(.), ' ')"
            )
        ),
        "true true true"
    );
    assert_eq!(
        one(
            &a,
            &format!("declare default collation '{FOLD}'; count(distinct-values(('Á', 'a', 'b')))")
        ),
        "2"
    );
    // Czech order in order by.
    assert_eq!(
        one(
            &a,
            "string-join(for $w in ('chata', 'hrad', 'cesta', 'čas') \
             order by $w collation 'http://www.w3.org/2013/collation/UCA?lang=cs' return $w, ' ')"
        ),
        "cesta čas hrad chata"
    );
    assert_eq!(
        code(run(&a, "declare default collation 'urn:nope'; 1")),
        "err:XQST0038"
    );
    // Substring matching under UCA: some stretch of the text compares equal.
    assert_eq!(
        one(
            &a,
            "contains('Le Café', 'CAFE', 'http://www.w3.org/2013/collation/UCA?strength=primary')"
        ),
        "true"
    );
}

#[test]
fn folded_lookups_read_only_the_documents_with_hits() {
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(12_000),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    let run = run_reading_first;
    let exact = format!(
        "declare default collation '{FOLD}'; \
         collection('dict/dict')//lemma[. = 'BRANA']/string()"
    );
    assert_eq!(run(&a, &exact).unwrap(), ["brána"]);
    let prefix = format!(
        "collection('dict/dict')//entry[starts-with(lemma, 'CE', '{FOLD}')]/lemma/string()"
    );
    assert_eq!(run(&a, &prefix).unwrap(), ["cesta", "celek"]);
    let plan = a
        .explain(&QueryRequest {
            query: exact,
            ..QueryRequest::default()
        })
        .unwrap();
    assert!(plan.contains("Value-index . folded equal to"), "{plan}");
    // Another collation: no value key, so the whole collection is read.
    assert_eq!(
        code(run(
            &a,
            "collection('dict/dict')//entry[starts-with(lemma, 'ce', \
             'http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive')]"
        )),
        "urdr:LIMT0001"
    );
}

#[test]
fn lookups_that_stay_inside_their_hits_give_whole_answers() {
    // These read only the hits' subtrees and ancestors (decision
    // `partial-reads`); the answers must be those of whole documents.
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    a.store_document(
        "dict",
        "dict/ns.xml",
        StoreMode::Create,
        r#"<d:dict xmlns:d="urn:d" xmlns="urn:x"><d:entry search="zebra"><d:lemma>zebra</d:lemma><sense n="1">pruhy</sense></d:entry><d:entry search="zeď"/></d:dict>"#
            .as_bytes()
            .to_vec(),
    )
    .unwrap();
    // The whole subtree, serialized with the namespaces its ancestors
    // declare.
    assert_eq!(
        one(
            &a,
            "declare namespace d = 'urn:d'; collection('dict/dict')//d:entry[@search = 'zebra']"
        ),
        r#"<d:entry xmlns:d="urn:d" xmlns="urn:x" search="zebra"><d:lemma>zebra</d:lemma><sense n="1">pruhy</sense></d:entry>"#
    );
    // Down the subtree, values, counts, ordering and positions.
    assert_eq!(
        one(
            &a,
            "declare namespace x = 'urn:x'; \
             collection('dict/dict')//*:entry[@search = 'zebra']//x:sense/@n/string()"
        ),
        "1"
    );
    // Through declared functions: one whose body stays inside the hit
    // reads it in part; one whose body steps up to the parent, also by
    // way of another function, gets the whole document.
    assert_eq!(
        one(
            &a,
            "declare namespace d = 'urn:d'; \
             declare function local:lemma($e) { $e/d:lemma/string() }; \
             collection('dict/dict')//d:entry[@search = 'zebra'] ! local:lemma(.)"
        ),
        "zebra"
    );
    assert_eq!(
        one(
            &a,
            "declare namespace d = 'urn:d'; \
             declare function local:siblings($e) { local:up($e)/d:entry/@search/string() }; \
             declare function local:up($e) { $e/.. }; \
             string-join(collection('dict/dict')//d:entry[@search = 'zebra'] ! local:siblings(.), ',')"
        ),
        "zebra,zeď"
    );
    assert_eq!(
        run(
            &a,
            "(for $l in collection('dict/dict')//lemma[starts-with(., 'b')] \
             order by string($l) descending return string($l))[position() le 1]"
        )
        .unwrap(),
        // Codepoint order: `á` sorts after `t`.
        ["brána"]
    );
    assert_eq!(
        one(
            &a,
            "count(doc('dict/dict/b.xml')//entry[@search = 'brána']/lemma)"
        ),
        "1"
    );
    // Hits from several documents come back in document order.
    assert_eq!(
        run(
            &a,
            "collection('dict/dict')//lemma[. = 'auto' or . = 'cesta' or . = 'brána']/string()"
        )
        .unwrap(),
        ["auto", "brána", "cesta", "auto"]
    );
    // Queries that leave the hits still see whole documents.
    assert_eq!(
        one(
            &a,
            "count(collection('dict/dict')//lemma[. = 'bratr']/../preceding-sibling::entry)"
        ),
        "1"
    );
    assert_eq!(
        one(
            &a,
            "count(root(collection('dict/dict')//lemma[. = 'bratr'])//entry)"
        ),
        "2"
    );
    assert_eq!(
        one(
            &a,
            "let $f := function($n) { $n/ancestor::dict } \
             return count($f(collection('dict/dict')//lemma[. = 'bratr'])/note)"
        ),
        "1"
    );
    // A path from the root looks at the whole document it is asked in,
    // also where the plan has an index scan for it, and so may a path
    // only known when the query runs.
    for (query, answer) in [
        ("//entry[@search = 'bratr']/count(//lemma)", "2"),
        (
            "//entry[@search = 'bratr'][//lemma = 'brána']/lemma/string()",
            "bratr",
        ),
        (
            "//entry[@search = 'bratr']/(//entry[@search = 'brána'])/lemma/string()",
            "brána",
        ),
        ("//entry[@search = 'bratr'] ! count(/dict/entry)", "2"),
        (
            "//entry[@search = 'bratr'] ! \
             Q{urn:urdr:xpath}evaluate('count(../entry)', map { 'context-item': . })",
            "2",
        ),
    ] {
        for from in ["doc('dict/dict/b.xml')", "collection('dict/dict')"] {
            assert_eq!(one(&a, &format!("{from}{query}")), answer, "{from}{query}");
        }
    }
    // A document also named whole elsewhere in the query is read whole.
    assert_eq!(
        one(
            &a,
            "count(doc('dict/dict/b.xml')//entry[@search = 'bratr']) + count(doc('dict/dict/b.xml')/dict/note)"
        ),
        "2"
    );
}

#[test]
fn top_n_lookups_give_the_first_hits_of_the_whole_order() {
    // `(for … order by … return $l)[position() le N]` sorts the hits from
    // the index before reading; the answer must
    // be the first N of sorting them all. Each is checked against the
    // same order cut with `subsequence`, which takes the plain path.
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let words = [
        ["čočka", "cedr", "Cesta", "chata", "cibule"],
        ["cesta", "čáp", "celek", "cedr", "hrad"],
        ["ceník", "Čech", "cesta", "cín", "chléb"],
    ];
    for (i, ws) in words.iter().enumerate() {
        let lemmas: String = ws
            .iter()
            .map(|w| format!("<entry><lemma>{w}</lemma></entry>"))
            .collect();
        a.store_document(
            "dict",
            &format!("dict/w{i}.xml"),
            StoreMode::Create,
            format!("<dict>{lemmas}</dict>").into_bytes(),
        )
        .unwrap();
    }
    let fold = "'urn:urdr:collation:fold'";
    let cs = "'http://www.w3.org/2013/collation/UCA?lang=cs'";
    // Lemmas carry their document and position so ties are visible.
    let show = "concat(string($l), '@', string((root($l)//lemma)[1]), '#', \
                count($l/../preceding-sibling::entry))";
    for (prefix, order, n) in [
        ("c", format!("collation {cs}"), 4),
        ("c", format!("descending collation {cs}"), 3),
        ("ce", String::new(), 2),
        ("ce", "descending".to_owned(), 5),
        ("c", format!("collation {cs}"), 100),
        ("č", format!("collation {cs}"), 1),
        ("c", format!("collation {fold}"), 3),
    ] {
        let hits = format!("collection('dict/dict')//lemma[starts-with(., '{prefix}', {fold})]");
        let top = format!(
            "for $l in (for $l in {hits} order by string($l) {order} return $l)[position() le {n}] \
             return {show}"
        );
        let all = format!(
            "for $l in subsequence((for $l in {hits} order by string($l) {order} return $l), 1, {n}) \
             return {show}"
        );
        let got = run(&a, &top).unwrap();
        assert_eq!(got, run(&a, &all).unwrap(), "{prefix} {order} {n}");
        assert!(
            !got.is_empty() && got.len() <= n,
            "{prefix} {order} {n}: {got:?}"
        );
        // The shape the comparison sends, which also reads only the hits.
        let plain =
            format!("(for $l in {hits} order by string($l) {order} return $l)[position() le {n}]");
        let strings: Vec<String> = got
            .iter()
            .map(|g| format!("<lemma>{}</lemma>", g.split('@').next().unwrap()))
            .collect();
        assert_eq!(run(&a, &plain).unwrap(), strings, "{prefix} {order} {n}");
    }
    // Exact matches with ties: every `cesta` is equal under the fold.
    let q = format!(
        "count((for $l in collection('dict/dict')//lemma[. = 'cesta'] order by $l collation {fold} \
         return $l)[position() lt 3])"
    );
    assert_eq!(
        one(&a, &format!("declare default collation {fold}; {q}")),
        "2"
    );
}

#[test]
fn top_n_lookups_over_hits_the_index_cannot_order() {
    // A value longer than the index keeps has no whole value there, and a
    // wrapper element's hits are candidates to re-check: a top-N lookup
    // that meets either must still give the first N of the whole order.
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let long = format!("ce{}", "x".repeat(300));
    let words = [
        vec!["čočka", "cedr", long.as_str(), "chata", "cibule"],
        vec!["cesta", "čáp", "celek", "cedr", "hrad"],
    ];
    for (i, ws) in words.iter().enumerate() {
        let lemmas: String = ws
            .iter()
            .map(|w| format!("<entry><lemma>{w}</lemma></entry>"))
            .collect();
        a.store_document(
            "dict",
            &format!("dict/w{i}.xml"),
            StoreMode::Create,
            format!("<dict>{lemmas}</dict>").into_bytes(),
        )
        .unwrap();
    }
    let fold = "'urn:urdr:collation:fold'";
    let cs = "'http://www.w3.org/2013/collation/UCA?lang=cs'";
    let show = "concat(substring(string($l), 1, 8), '@', string((root($l)//lemma)[1]), '#', \
                count($l/preceding::lemma))";
    for (step, prefix, order, n) in [
        ("lemma", "ce", format!("collation {cs}"), 2),
        ("lemma", "ce", format!("collation {cs}"), 3),
        ("lemma", "c", format!("collation {cs}"), 4),
        ("lemma", "ce", "descending".to_owned(), 2),
        ("entry", "ce", format!("collation {cs}"), 2),
        ("entry", "c", String::new(), 3),
    ] {
        let hits = format!("collection('dict/dict')//{step}[starts-with(., '{prefix}', {fold})]");
        let top = format!(
            "for $l in (for $l in {hits} order by string($l) {order} return $l)[position() le {n}] \
             return {show}"
        );
        let all = format!(
            "for $l in subsequence((for $l in {hits} order by string($l) {order} return $l), 1, {n}) \
             return {show}"
        );
        let got = run(&a, &top).unwrap();
        assert_eq!(got, run(&a, &all).unwrap(), "{step} {prefix} {order} {n}");
        assert_eq!(got.len(), n, "{step} {prefix} {order} {n}: {got:?}");
    }
    // The long lemma is among the first in Czech order.
    let q = format!(
        "(for $l in collection('dict/dict')//lemma[starts-with(., 'ce', {fold})] \
         order by string($l) collation {cs} return string-length($l))[position() le 3]"
    );
    assert_eq!(run(&a, &q).unwrap(), ["4", "4", "5"].map(String::from));
}

#[test]
fn documents_read_in_part_count_their_hits_toward_the_memory_limit() {
    // Twelve big documents with one hit each: read whole they break the
    // limit, read in part (a few kilobytes each) they stay well under it.
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(150_000),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    let run = run_reading_first;
    let notes = format!("<note>{}</note>", padding()).repeat(5);
    for i in 0..12 {
        a.store_document(
            "dict",
            &format!("dict/z{i:02}.xml"),
            StoreMode::Create,
            format!("<dict><entry><lemma>zz{i:02}</lemma></entry>{notes}</dict>").into_bytes(),
        )
        .unwrap();
    }
    let hits = "collection('dict/dict')//lemma[starts-with(., 'zz', 'urn:urdr:collation:fold')]";
    let got = run(&a, &format!("{hits} ! string(.)")).unwrap();
    assert_eq!(got.len(), 12, "{got:?}");
    // Looking outside the hits reads the documents whole, which the limit
    // still stops.
    assert_eq!(
        code(run(&a, &format!("{hits} ! count(root(.)//note)"))),
        "urdr:LIMT0001"
    );
}

#[test]
fn top_n_lookups_leave_out_long_values_that_sort_last_and_answer_the_same() {
    // Long lemmas, which the index holds only the start of, that sort
    // after the first hits (`č` after every `c` in Czech) or among them.
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let long = |head: &str| format!("{head}\n\t\t{}", "x ".repeat(150));
    let lemmas = (0..8).map(|i| format!("ce{i:02}")).chain([
        long("čep"),
        long("čert a"),
        long("ce00"),
        long("ce99"),
    ]);
    for (i, w) in lemmas.enumerate() {
        a.store_document(
            "dict",
            &format!("dict/l{i:02}.xml"),
            StoreMode::Create,
            format!("<dict><entry><lemma>{w}</lemma></entry></dict>").into_bytes(),
        )
        .unwrap();
    }
    let sorted = "for $l in collection('dict/dict')//lemma\
         [starts-with(., 'ce', 'urn:urdr:collation:fold')] \
         order by string($l) collation 'http://www.w3.org/2013/collation/UCA?lang=cs' \
         return $l";
    for n in [1, 3, 9, 12] {
        let top = run(
            &a,
            &format!("({sorted})[position() le {n}] ! substring(., 1, 6)"),
        )
        .unwrap();
        let all = run(
            &a,
            &format!("subsequence(({sorted}), 1, {n}) ! substring(., 1, 6)"),
        )
        .unwrap();
        assert_eq!(top, all, "{n}");
    }
}

#[test]
fn top_n_lookups_read_only_the_first_hits_and_those_the_index_cannot_order() {
    // Twenty documents start with `ce`, and one more holds a value longer
    // than the index keeps. The first three in Czech order are read, and
    // the long one, which the query orders itself: well under a memory
    // limit that every hit's document would break.
    let (_dir, engine) = setup(QueryLimits {
        memory: Some(30_000),
        ..QueryLimits::default()
    });
    let a = engine.session("admin");
    let run = run_reading_first;
    let long = format!("ce{}", "x".repeat(300));
    let lemmas = (0..20).map(|i| format!("ce{i:02}")).chain([long]);
    for (i, w) in lemmas.enumerate() {
        a.store_document(
            "dict",
            &format!("dict/p{i:02}.xml"),
            StoreMode::Create,
            format!(
                "<dict><entry><lemma>{w}</lemma></entry><note>{}</note></dict>",
                padding()
            )
            .into_bytes(),
        )
        .unwrap();
    }
    let fold = "'urn:urdr:collation:fold'";
    let cs = "'http://www.w3.org/2013/collation/UCA?lang=cs'";
    let sorted = format!(
        "for $l in collection('dict/dict')//lemma[starts-with(., 'ce', {fold})] \
         order by string($l) collation {cs} return $l"
    );
    assert_eq!(
        run(&a, &format!("({sorted})[position() le 3] ! string(.)")).unwrap(),
        ["ce00", "ce01", "ce02"]
    );
    // Cut another way, the order is sorted in the query, from every hit.
    assert_eq!(
        code(run(
            &a,
            &format!("subsequence(({sorted}), 1, 3) ! string(.)")
        )),
        "urdr:LIMT0001"
    );
}

#[test]
fn top_n_prefix_lookups_that_stop_early_give_the_first_hits_of_the_whole_order() {
    // An ascending top-N prefix lookup in a collation with a folded bound
    // stops reading the index once nothing later can come first. Words
    // that sort before what their folded keys say are planted among a
    // thousand random ones: a combining letter (`bͣzz` sorts as `bazz`),
    // an isolated Arabic vowel mark, `čh`, which is not the Czech `ch`,
    // and bytes the bound does not order (`_`, `,`, Cyrillic). Each answer
    // must be the first N of sorting every hit.
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    let letters = [
        "a", "á", "b", "c", "č", "ch", "d", "e", "é", "ě", "h", "i", "í", "k", "l", "m", "n", "o",
        "p", "r", "ř", "s", "š", "t", "u", "ú", "ů", "v", "y", "z", "ž",
    ];
    let mut seed = 11u64;
    let mut next = |m: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).unwrap() % m
    };
    let mut words: Vec<String> = Vec::new();
    for _ in 0..1200 {
        let mut w = String::new();
        for _ in 0..1 + next(5) {
            let l = letters[next(letters.len())];
            if next(9) == 0 {
                w.push_str(&l.to_uppercase());
            } else {
                w.push_str(l);
            }
            match next(40) {
                0 => w.push(' '),
                1 => w.push('-'),
                2 => w.push('.'),
                3 => w.push_str(&next(10).to_string()),
                _ => {}
            }
        }
        words.push(w);
    }
    for w in [
        "b\u{363}zz",
        "a\u{366}zz",
        "u\u{366}",
        "a\u{FE70}zz",
        "čhzz",
        "Čhz",
        "c\u{301}hz",
        "a_z",
        "c_z",
        "a,b",
        "c,",
        "aя",
        "cя",
        "c{",
        "chž",
        "ch",
        "CH",
        "Ch",
        "cH",
        "bb",
    ] {
        words.push(w.to_owned());
    }
    words.push(format!("c{}", "x".repeat(300)));
    // Prefixes where the planted word must come first, behind more words
    // than the index reads before it first asks whether it can stop.
    for i in 0..100 {
        words.push(format!("xb{i:02}"));
        words.push(format!("q a{i:02}"));
        words.push(format!("chb{i:02}"));
    }
    words.extend(["x\u{363}zz", "q\u{FE70}", "čhzz"].map(str::to_owned));
    let lemmas = |ws: &[String]| -> String {
        ws.iter()
            .enumerate()
            .map(|(i, w)| {
                // Some lemmas start with a usage label, as dictionaries do.
                let w = w.replace('&', "&amp;").replace('<', "&lt;");
                if i % 17 == 0 {
                    format!("<entry><lemma><usg>astr.</usg> {w}</lemma></entry>")
                } else {
                    format!("<entry><lemma>{w}</lemma></entry>")
                }
            })
            .collect()
    };
    for (i, ws) in words.chunks(250).enumerate() {
        a.store_document(
            "dict",
            &format!("dict/t{i}.xml"),
            StoreMode::Create,
            format!("<dict>{}</dict>", lemmas(ws)).into_bytes(),
        )
        .unwrap();
    }
    let fold = "'urn:urdr:collation:fold'";
    let show = "concat(string($l), '@', string((root($l)//lemma)[1]), '#', \
                count($l/../preceding-sibling::entry))";
    let uca = "http://www.w3.org/2013/collation/UCA";
    let collations = [
        format!("{uca}?lang=cs"),
        format!("{uca}?lang=sk"),
        format!("{uca}?lang=en"),
        uca.to_owned(),
    ];
    let mut compared = 0;
    for prefix in ["", "a", "b", "c", "ch", "u", "as", "astr. c", "s", "x", "q"] {
        let hits = format!("collection('dict/dict')//lemma[starts-with(., '{prefix}', {fold})]");
        let count: usize = one(&a, &format!("count({hits})")).parse().unwrap();
        for c in &collations {
            for (order, n) in [("", 1), ("", 13), ("", 50), ("", 300), ("descending", 13)] {
                let order = format!("{order} collation '{c}'");
                let top = format!(
                    "for $l in (for $l in {hits} order by string($l) {order} return $l)\
                     [position() le {n}] return {show}"
                );
                let all = format!(
                    "for $l in subsequence((for $l in {hits} order by string($l) {order} \
                     return $l), 1, {n}) return {show}"
                );
                let got = run(&a, &top).unwrap();
                assert_eq!(got, run(&a, &all).unwrap(), "{prefix:?} {order} {n}");
                assert_eq!(got.len(), n.min(count), "{prefix:?} {order} {n}");
                compared += 1;
            }
        }
    }
    assert_eq!(compared, 11 * 4 * 5);
    // The planted words come first where they should.
    let cs = format!("collation '{uca}?lang=cs'");
    let first = |prefix: &str, n: usize| {
        run(
            &a,
            &format!(
                "(for $l in collection('dict/dict')//lemma[starts-with(., '{prefix}', {fold})] \
                 order by string($l) {cs} return $l)[position() le {n}] ! string(.)"
            ),
        )
        .unwrap()
    };
    assert_eq!(first("x", 1), ["x\u{363}zz"]);
    assert_eq!(first("q", 1), ["q\u{FE70}"]);
    assert!(
        first("ch", 3)
            .iter()
            .any(|w| w.starts_with("čh") || w.starts_with("Čh"))
    );
    // `bͣzz` sorts as `bazz`, before `bb`, though its folded key is `bzz`.
    let b = first("b", 300);
    let at = |w: &str| b.iter().position(|x| x == w).unwrap();
    assert!(at("b\u{363}zz") < at("bb"), "{b:?}");
}

#[test]
fn top_n_exact_matches_keep_ties_in_document_order() {
    // Every `cesta` is equal under the fold, in the setup's documents and
    // these: the first N are the first in document order, across
    // documents, as sorting them all gives.
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    for (i, ws) in [["CESTA", "cesta"], ["Cesta", "cesta"]].iter().enumerate() {
        let lemmas: String = ws
            .iter()
            .map(|w| format!("<entry><lemma>{w}</lemma></entry>"))
            .collect();
        a.store_document(
            "dict",
            &format!("dict/w{i}.xml"),
            StoreMode::Create,
            format!("<dict>{lemmas}</dict>").into_bytes(),
        )
        .unwrap();
    }
    let sorted = "for $l in collection('dict/dict')//lemma[. = 'cesta'] order by $l return $l";
    let fold = "declare default collation 'urn:urdr:collation:fold';";
    let all = run(&a, &format!("{fold} ({sorted}) ! string(.)")).unwrap();
    assert_eq!(all.len(), 5, "{all:?}");
    for n in 1..=6 {
        let top = format!("{fold} ({sorted})[position() le {n}] ! string(.)");
        assert_eq!(run(&a, &top).unwrap(), all[..n.min(5)], "{n}");
    }
}

#[test]
fn documents_with_many_hits_are_read_whole_and_answer_the_same() {
    // One document with more hits than a partial read takes, split over
    // two scans, and one with a few: the first is read whole, the second
    // in part, and both answer as a walk would.
    let (_dir, engine) = setup(QueryLimits::default());
    let a = engine.session("admin");
    for (name, n) in [("many", 60), ("few", 3)] {
        let entries: String = (0..n)
            .map(|i| {
                format!("<entry><lemma>q{name}{i:03}</lemma><form>r{name}{i:03}</form></entry>")
            })
            .collect();
        a.store_document(
            "dict",
            &format!("dict/{name}.xml"),
            StoreMode::Create,
            format!("<dict>{entries}</dict>").into_bytes(),
        )
        .unwrap();
    }
    let fold = "'urn:urdr:collation:fold'";
    let q = format!(
        "count((collection('dict/dict')//lemma[starts-with(., 'q', {fold})], \
         collection('dict/dict')//form[starts-with(., 'r', {fold})]))"
    );
    assert_eq!(one(&a, &q), "126");
    let q = format!(
        "for $l in collection('dict/dict')//lemma[starts-with(., 'q', {fold})] \
         return count($l/preceding::lemma)"
    );
    let got = run(&a, &q).unwrap();
    let want: Vec<String> = (0..60).chain(0..3).map(|i| i.to_string()).collect();
    let mut got_sorted = got.clone();
    got_sorted.sort();
    let mut want_sorted = want.clone();
    want_sorted.sort();
    assert_eq!(got_sorted, want_sorted, "{got:?}");
}
