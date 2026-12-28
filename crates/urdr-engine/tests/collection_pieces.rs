//! Collections read as the query comes to their documents (decision
//! `collection-pieces`): a query that works on one document at a time
//! needs memory for the documents it is at, and gives what it gives with
//! every document in memory, on any number of threads.
#![allow(clippy::unwrap_used)]

use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, Grant, Privilege, QueryLimits,
    QueryRequest, Sandbox, SandboxConfig, ScramCredential, Session, StoreMode, Transaction,
};

const PASSWORD: &str = "a long enough password";

/// Documents in the collection, of about 40 KB each: far more together
/// than a query reads before it runs, and than [`TIGHT`] allows at once.
const DOCS: usize = 60;

/// A memory limit that has room for some of the documents, not for all.
const TIGHT: usize = 1_000_000;

/// Document `n`: entries with words that do not compress well.
fn document(n: usize) -> String {
    let mut xml = format!("<doc xml:id=\"d{n}\" n=\"{n}\">");
    for e in 0..60 {
        let id = n * 60 + e;
        let _ = write!(
            xml,
            "<entry id=\"e{id}\" next=\"e{}\"><lemma>w{:05}</lemma><kind>k{}</kind>",
            (id * 7) % (DOCS * 60),
            (id * 7919) % 100_003,
            id % 7,
        );
        for w in 0..60_usize {
            let _ = write!(
                xml,
                "{:x} ",
                (id * 61 + w).wrapping_mul(2_654_435_761) % 99_991
            );
        }
        xml.push_str("</entry>");
    }
    xml.push_str("</doc>");
    xml
}

fn engine(memory: Option<usize>, cores: usize) -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access))
        .unwrap()
        .with_limits(QueryLimits {
            memory,
            cores: NonZeroUsize::new(cores),
            ..QueryLimits::default()
        })
        .with_query_helper_threads(8);
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    for c in ["c", "c/sub", "one"] {
        a.create_collection("d", c).unwrap();
    }
    let t = a.begin("d").unwrap();
    for n in 0..DOCS {
        // Some in a sub-collection, between the others in path order.
        let folder = if n % 5 == 4 { "c/sub" } else { "c" };
        t.store_document(
            &format!("{folder}/{n:03}.xml"),
            StoreMode::Create,
            document(n).into_bytes(),
        )
        .unwrap();
    }
    t.store_document(
        "one/x.xml",
        StoreMode::Create,
        b"<x><ref>e61</ref><ref>e3001</ref></x>".to_vec(),
    )
    .unwrap();
    t.commit().unwrap();
    (dir, engine)
}

fn request(query: &str) -> QueryRequest {
    QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    }
}

fn run(s: &Session, query: &str) -> Result<Vec<String>, EngineError> {
    s.execute(&request(query), &CancelToken::new())?
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

/// In an open transaction every document is read before the query runs.
fn run_whole(t: &Transaction, request: &QueryRequest) -> Vec<String> {
    t.execute(request, &CancelToken::new())
        .unwrap()
        .items
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect()
}

fn code(r: Result<Vec<String>, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

/// Queries that take the documents one after the other, in every way a
/// query can, and queries that hold some or all of them.
const QUERIES: &[&str] = &[
    // Loops over the documents, whose turns run on several threads.
    "for $d in collection('d/c') return concat($d/doc/@n, ':', count($d//entry[contains(., 'a1')]))",
    "for $d at $p in collection('d/c') return ($p, base-uri($d))",
    "sum(for $d in collection('d/c') return count($d//entry[string-length(.) > 390]))",
    "for $d in collection('d/c') where $d/doc/@n = '7' return <hit>{$d//lemma[1]}</hit>",
    "<all>{for $d in collection('d/c') return <n of='{$d/doc/@n}'>{max($d//lemma)}</n>}</all>",
    "for $d in collection('d/c') return $d//lemma[ends-with(., '77')]",
    // Paths, maps, filters and conditions.
    "count(collection('d/c')/doc/entry/kind[. = 'k3'])",
    "collection('d/c') ! string(doc/@n)",
    "collection('d/c')[doc/@n = '11'] ! count(.//entry)",
    "collection('d/c')[17]/doc/@n/string()",
    "(collection('d/c')//entry[contains(., 'zz')])[1]",
    "some $d in collection('d/c') satisfies $d/doc/@n = '59'",
    "string-join(collection('d/c')//entry[@id = 'e100']/ancestor-or-self::*/name(), '/')",
    "collection('d/c')//entry[contains(., 'b2')]/../@n/string()",
    "collection('d/c')/doc/entry[position() le 2]/following-sibling::entry[1]/@id/string()",
    "collection('d/c')//entry[last()]/preceding::lemma[1]/string()",
    "(collection('d/c')//entry)[position() = (61, 3000)]/ancestor::doc/@n/string()",
    "collection('d/c')//kind[. = 'k5']/(.., ../lemma)/name()",
    "collection('d/c')//entry[@id = ('e7', 'e2000')]/root()/doc/@n/string()",
    // Nodes an index finds, many in each document.
    "for $e in collection('d/c')//entry return if (ends-with($e/lemma, '99')) then $e/@id/string() else ()",
    "count(for $e in collection('d/c')//entry where $e/kind = 'k1' return root($e))",
    "sum(collection('d/c')//entry[kind = 'k2'] ! string-length(.))",
    "for $k in collection('d/c')//kind[. = 'k5'] return $k/../lemma/string()",
    // Held until the end: sorted, grouped, bound and used twice.
    "for $d in collection('d/c') order by string($d/doc/entry[1]/lemma) return $d/doc/@n/string()",
    "for $e in collection('d/c')//entry group by $k := string($e/kind) order by $k \
     return concat($k, ':', count($e), ':', min($e/lemma))",
    "let $all := collection('d/c') return (count($all), count($all//entry), $all[last()]/doc/@n/string())",
    // Read more than once.
    "for $a in collection('d/c')[position() le 3], $b in collection('d/c') \
     where $a is $b return $b/doc/@n/string()",
    "for $r in doc('d/one/x.xml')//ref return collection('d/c')//entry[@id = $r]/lemma/string()",
    "count((collection('d/c'), collection('d/c')) | collection('d/c/sub'))",
    "count(collection('d/c') intersect collection('d/c/sub'))",
    // One node by several names.
    "every $d in collection('d/c') satisfies $d is doc(base-uri($d))",
    "doc('d/c/010.xml') is collection('d/c')[doc/@n = '10']",
    "for $n in (3, 1, 2) return doc(concat('d/c/00', $n, '.xml')) is collection('d/c')[doc/@n = string($n)]",
    "every $i in 1 to 59 satisfies (let $c := collection('d/c') return $c[$i] << $c[$i + 1])",
    "count(distinct-values(collection('d/c')//entry ! generate-id()))",
    "let $new := <n/> return collection('d/c')[1] << $new",
    // Errors come from the same place.
    "try { for $d in collection('d/c') return if ($d/doc/@n = '30') then error(xs:QName('x')) else 1 } \
     catch * { 'caught' }",
    "collection('d/nothing')",
];

#[test]
fn the_answers_are_those_of_a_collection_read_whole() {
    for cores in [1, 4] {
        let (_dir, engine) = engine(None, cores);
        let a = engine.session("admin");
        for query in QUERIES {
            let context = Some(DocumentRef {
                database: "d".into(),
                path: "c/002.xml".into(),
            });
            for context in [None, context] {
                let request = QueryRequest {
                    context,
                    ..request(query)
                };
                let pieces = a
                    .execute(&request, &CancelToken::new())
                    .map(|r| r.map(|i| i.unwrap().data).collect::<Vec<_>>());
                let t = a.begin("d").unwrap();
                match pieces {
                    Ok(items) => {
                        let items: Vec<String> = items
                            .into_iter()
                            .map(|i| String::from_utf8(i).unwrap())
                            .collect();
                        assert_eq!(items, run_whole(&t, &request), "{cores} threads: {query}");
                    }
                    Err(e) => {
                        let whole = t.execute(&request, &CancelToken::new()).err().unwrap();
                        assert_eq!(e.code, whole.code, "{cores} threads: {query}");
                    }
                }
                // A query that failed may have ended the transaction.
                let _ = t.rollback();
            }
        }
    }
}

/// A query over a collection larger than its memory limit gives what it
/// gives without a limit: one that lets go of each document, and one that
/// holds nodes of all of them, whose documents are put back and read
/// again (decision `documents-put-back`).
#[test]
fn a_query_that_holds_more_than_its_limit_gives_the_same() {
    for cores in [1, 4] {
        let (_dir, roomy) = engine(None, cores);
        let (_dir2, tight) = engine(Some(TIGHT), cores);
        let (roomy, tight) = (roomy.session("admin"), tight.session("admin"));
        let whole = [
            "collection('d/c')",
            "for $d in collection('d/c') order by $d/doc/@n descending return $d",
            "reverse(collection('d/c')) ! <n>{.//entry[2]}</n>",
            "sum(collection('d/c') ! count(.//entry[lemma]))",
            "let $s := sort(collection('d/c')//entry, (), function($e) { string($e/lemma) }) \
             return ($s[1]/@id/string(), $s[last()]/preceding-sibling::entry[1]/@id/string(), \
             count($s/..))",
            "collection('d/c')//entry[1]/namespace-node() ! string()",
            "for $d in reverse(collection('d/c')) return document-uri($d)",
            "for $d in reverse(collection('d/c')) return id('e' || 60 * $d/doc/@n, $d)/lemma/string()",
        ];
        for query in QUERIES.iter().chain(&whole) {
            let expected = run(&roomy, query).map_err(|e| e.code);
            let got = run(&tight, query).map_err(|e| e.code);
            assert!(got == expected, "{cores} threads: {query}: {:?}", got.err());
        }
    }
}

/// A document that alone is larger than the limit is still refused.
#[test]
fn a_document_larger_than_the_limit_is_refused() {
    let (_dir, engine) = engine(Some(20_000), 1);
    let a = engine.session("admin");
    assert_eq!(
        code(run(
            &a,
            "count(collection('d/c')//entry[string-length(.) > 0])"
        )),
        "urdr:LIMT0001"
    );
}

/// A collection read again and again inside a loop is kept while there is
/// room, and read again where there is none: the answer is the same.
#[test]
fn a_collection_inside_a_loop_is_read_again() {
    let query = "for $i in 1 to 6 return \
                 sum(for $d in collection('d/c') return count($d//entry[ends-with(lemma, string($i))]))";
    let (_dir, roomy) = engine(None, 2);
    let expected = run(&roomy.session("admin"), query).unwrap();
    assert_eq!(expected.len(), 6);
    let (_dir, tight) = engine(Some(TIGHT), 2);
    assert_eq!(run(&tight.session("admin"), query).unwrap(), expected);
}

/// The user sees the documents of the collections they may read, and a
/// document that is read while the query runs is no way around that.
#[test]
fn only_readable_documents_are_read() {
    let (_dir, engine) = engine(None, 4);
    let a = engine.session("admin");
    a.create_user("u", PASSWORD).unwrap();
    a.create_role("r").unwrap();
    a.add_role("u", "r").unwrap();
    a.grant(
        "r",
        Grant::Collection {
            privilege: Privilege::Read,
            database: "d".into(),
            collection: "c/sub".into(),
        },
    )
    .unwrap();
    let u = engine.session("u");
    let all = "for $d in collection('d/c/sub') return count($d//entry[lemma])";
    assert_eq!(run(&u, all).unwrap(), vec!["60"; DOCS / 5]);
    assert_eq!(
        code(run(
            &u,
            "for $d in collection('d/c') return $d/doc/@n/string()"
        )),
        "err:FODC0002"
    );
    assert_eq!(
        code(run(
            &u,
            "for $d in collection('d/c/sub') return doc(concat('d/c/', $d/doc/@n - 1, '.xml'))"
        )),
        "err:FODC0002"
    );
}

/// The snapshot a query held is let go when it ends, however it ends: a
/// compaction, which waits for such queries, then runs.
#[test]
fn the_snapshot_is_let_go_when_the_query_ends() {
    let (_dir, engine) = engine(Some(TIGHT), 4);
    let a = engine.session("admin");
    run(&a, "count(collection('d/c')//entry[lemma])").unwrap();
    run(&a, "(collection('d/c')//entry[lemma])[1]").unwrap();
    run(&a, "let $all := collection('d/c') return ($all, $all)").unwrap();
    run(&a, "for $d in collection('d/c') return error()").unwrap_err();
    let cancelled = CancelToken::new();
    cancelled.cancel();
    let r = request("for $d in collection('d/c') return count($d//entry[lemma])");
    assert!(a.execute(&r, &cancelled).is_err());
    assert!(a.compact_database("d").unwrap().records > 0);
    assert_eq!(
        run(&a, "count(collection('d/c')//entry[lemma])").unwrap(),
        [(DOCS * 60).to_string()]
    );
}

/// A query that can no longer read a document back takes it for an empty
/// one until it ends. It writes no file in that time: what a file held
/// before is worth more.
#[test]
fn no_file_is_written_from_documents_that_cannot_be_read_back() {
    let (dir, engine) = engine(Some(TIGHT), 1);
    let root = crate::real_path(dir.path());
    let out = root.join("out");
    std::fs::create_dir(&out).unwrap();
    let config = SandboxConfig {
        write_folders: vec![out.clone()],
        ..SandboxConfig::default()
    };
    let engine = engine.with_sandbox(Sandbox::new(&config, &[&root.join("db")]).unwrap());
    let a = engine.session("admin");
    let file = |name: &str| out.join(name);
    std::fs::write(file("all.xml"), "before").unwrap();
    let path = |name: &str| file(name).to_string_lossy().into_owned();
    // Holds every document, says so, and waits until the database is gone.
    let query = format!(
        "declare variable $all := for $d in collection('d/c') order by number($d/doc/@n) descending return $d; \
         (sum($all/doc/@n)[. lt 0], file:write-text('{}', ''), \
          (some $i in 1 to 100000000 satisfies file:exists(concat('{}', $i[. lt 0])))[not(.)], \
          file:write('{}', $all))",
        path("held"),
        path("gone"),
        path("all.xml"),
    );
    std::thread::scope(|scope| {
        let ran = scope.spawn(|| run(&engine.session("admin"), &query));
        while !file("held").exists() && !ran.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        a.drop_database("d").unwrap();
        std::fs::write(file("gone"), "").unwrap();
        assert_eq!(code(ran.join().unwrap()), "urdr:STOR0001");
    });
    assert!(file("held").exists());
    assert_eq!(std::fs::read(file("all.xml")).unwrap(), b"before");
}
