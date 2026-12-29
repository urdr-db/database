//! Update queries that read only what is around the nodes they change
//! (work package U-10, decision `edit-reads`): the document they leave,
//! and its indexes, are those the same query leaves when it reads the
//! document whole.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, FullTextDef, KeyField, KeyType,
    QueryLimits, QueryRequest, ScramCredential, Session, StoreMode,
};

const PASSWORD: &str = "a long enough password";

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    (dir, engine)
}

fn index(s: &Session, name: &str, target: &str, keys: &[&str]) {
    let keys = keys
        .iter()
        .map(|k| KeyField {
            expr: (*k).into(),
            ty: KeyType::String { collation: None },
        })
        .collect();
    s.create_index("d", "c", name, target, keys).unwrap();
}

fn store(s: &Session, path: &str, xml: &str) {
    s.store_document("d", path, StoreMode::Upsert, xml.as_bytes().to_vec())
        .unwrap();
}

fn text(s: &Session, path: &str) -> String {
    let doc = s.retrieve_document("d", path).unwrap();
    String::from_utf8(doc.to_vec()).unwrap()
}

/// Runs an updating query: how many documents changed, or its error.
fn update(s: &Session, query: &str) -> Result<u64, String> {
    update_in(s, None, query)
}

/// [`update`] with a document of database `d` as context item.
fn update_in(s: &Session, context: Option<&str>, query: &str) -> Result<u64, String> {
    let request = QueryRequest {
        query: query.into(),
        context: context.map(|path| DocumentRef {
            database: "d".into(),
            path: path.into(),
        }),
        ..QueryRequest::default()
    };
    let done = s.execute_update(&request, &CancelToken::new());
    done.map(|d| {
        d.items.for_each(|i| drop(i.unwrap()));
        d.documents_changed
    })
    .map_err(|e: EngineError| e.code.to_string())
}

/// `query`, which changes a document found through an index, as a query
/// that has the document read whole: it may look anywhere.
fn whole(query: &str) -> String {
    format!("if (count(root(<a/>)) = 1) then ({query}) else ()")
}

/// A small random number generator (SplitMix64), so that a failing run
/// can be repeated from its seed.
struct Rng {
    state: u64,
    /// The next `id` for an entry.
    id: u64,
}

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let x = (self.state ^ (self.state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (x ^ (x >> 31)) % n
    }

    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len() as u64) as usize]
    }

    fn words(&mut self, most: u64) -> String {
        let n = self.below(most);
        let words = ["pes", "Věc", "kočka", "dům", "a", "Příliš žluťoučký"];
        let words: Vec<_> = (0..n).map(|_| self.pick(&words)).collect();
        words.join(" ")
    }

    fn entry(&mut self) -> String {
        self.id += 1;
        let id = self.id;
        let long = if self.below(20) == 0 { 700 } else { 6 };
        let words = self.words(long);
        match self.below(5) {
            0 => format!("<e id='{id}'/>"),
            1 => format!("<e id='{id}' n='{}'><k>v{id}</k></e>", self.below(4)),
            2 => format!(
                "<e id='{id}'>\n  <k>v{}</k>\n  <w>{words}</w>\n</e>",
                id % 7
            ),
            3 => format!(
                "<e id='{id}' xml:lang='cs'>{words}<k>v{id}</k> <w><i>{}</i>{words}</w></e>",
                self.words(3)
            ),
            _ => format!("<e id='{id}'><k>v{id}</k><!--c--><e id='i{id}'>{words}</e>x</e>"),
        }
    }

    /// What stands between two entries: nothing or white space where the
    /// document has one kind of content, text where it is mixed.
    fn between(&mut self, mixed: bool) -> &'static str {
        if mixed {
            self.pick(&["", " and ", "<![CDATA[ & ]]>", "\n", "<!--n-->", "<?p i?>"])
        } else {
            self.pick(&["", "\n  ", "\n  ", "<!--n-->", "\n<!--n-->\n"])
        }
    }

    fn document(&mut self) -> String {
        let mut out = String::from("<?xml version='1.0'?>\n<!--top-->\n<r xmlns:p='urn:p'>");
        for section in 0..1 + self.below(6) {
            let mixed = self.below(3) == 0;
            out.push_str(&format!("<s id='s{section}' lang='x'>"));
            for _ in 0..self.below(120) {
                out.push_str(self.between(mixed));
                out.push_str(&self.entry());
            }
            out.push_str(self.between(mixed));
            out.push_str("</s>");
        }
        out.push_str("</r>\n<!--end-->");
        out
    }

    /// An update of nodes an index finds in document `$doc`.
    fn update(&mut self) -> String {
        let id = 1 + self.below(self.id);
        let nodes = match self.below(12) {
            0..=4 => format!("//e[@id = '{id}']"),
            5 => format!("//e[@id = '{id}']/k"),
            6 => format!("//e[@id = '{id}']/@*"),
            7 => format!("//e[@id = '{id}']//text()"),
            8 => format!("//k[. = 'v{id}']"),
            9 => format!("//e[@id = ('{id}', '{}')]", id + 1),
            10 => format!("//e[@id = 'i{id}']"),
            _ => format!("//s[@id = 's{}']", self.below(6)),
        };
        let one = match self.below(15) {
            0..=2 => "delete node $n".to_owned(),
            3 => format!("insert node {} before $n", self.entry()),
            4 => format!("insert nodes ({}, {}) after $n", self.entry(), self.entry()),
            5 => format!("insert node {} as first into $n", self.entry()),
            6 => format!("insert nodes ({}, 'x', <k>1</k>) into $n", self.entry()),
            7 => format!("replace value of node $n with '{}'", self.words(5)),
            8 => format!("replace node $n with {}", self.entry()),
            9 => format!("rename node $n as '{}'", self.pick(&["e", "k", "w", "q"])),
            10 => format!("insert node attribute n {{ '{}' }} into $n", self.below(9)),
            11 => "insert node <!-- a note --> after $n".to_owned(),
            12 => format!("insert node text {{ '{} ' }} before $n", self.words(3)),
            13 => "insert node <p:x xmlns:p='urn:q' xmlns:z='urn:z'/> after $n".to_owned(),
            _ => "insert node text { ' ' } after $n".to_owned(),
        };
        format!("for $n in doc('d/c/$doc'){nodes} return {one}")
    }
}

/// `URDR_EDIT_RUNS` sets how many runs of 80 updates.
#[test]
fn an_update_that_reads_little_leaves_what_one_that_reads_all_does() {
    let runs = std::env::var("URDR_EDIT_RUNS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(6);
    let mut changed = 0;
    for seed in 0..runs {
        let (_dir, engine) = engine();
        let s = engine.session("admin");
        let mut rng = Rng { state: seed, id: 0 };
        // Every kind of index asks for other parts of the document.
        if seed % 2 == 1 {
            index(&s, "keys", "//e", &["k", "@n"]);
            index(&s, "sections", "//s", &["count(e)"]);
        }
        if seed % 3 == 1 {
            s.create_fulltext_index("d", "c", "words", FullTextDef::elements("e"))
                .unwrap();
        }
        if seed % 6 == 5 {
            index(&s, "all", "//k", &["count(//k)"]);
        }
        let first = rng.document();
        store(&s, "c/part", &first);
        store(&s, "c/whole", &first);
        for step in 0..80 {
            let query = rng.update();
            // Found from the document's name, or from the context item.
            let part = if step % 2 == 0 {
                update(&s, &query.replace("$doc", "part"))
            } else {
                let query = query.replace("doc('d/c/$doc')", "");
                update_in(&s, Some("c/part"), &query)
            };
            let all = update(&s, &whole(&query.replace("$doc", "whole")));
            let at = format!("seed {seed}, step {step}: {query}");
            assert_eq!(part, all, "{at}");
            changed += part.unwrap_or(0);
            assert_eq!(text(&s, "c/part"), text(&s, "c/whole"), "{at}");
            if step % 8 == 7 {
                let r = s.check_indexes("d", &CancelToken::new()).unwrap();
                assert!(r.problems.is_empty(), "{at}: {:#?}", r.problems);
            }
        }
    }
    assert!(changed > 30 * runs, "{changed} updates changed something");
}

/// An update found by an index needs memory for what it reads, not for
/// the document; one that may look anywhere needs all of it.
#[test]
fn an_update_an_index_finds_does_not_read_the_whole_document() {
    let (_dir, engine) = engine();
    let engine = engine.with_limits(QueryLimits {
        memory: Some(100_000),
        ..QueryLimits::default()
    });
    let s = engine.session("admin");
    let entries: String = (0..4000)
        .map(|i| format!("\n  <e id='{i}'><k>entry number {i}</k></e>"))
        .collect();
    store(&s, "c/big", &format!("<r><s>{entries}\n</s></r>"));
    index(&s, "keys", "//e", &["k"]);
    for query in [
        "replace value of node doc('d/c/big')//e[@id = '2000']/k with 'new'",
        "delete node doc('d/c/big')//e[@id = '2001']",
        "insert node <e id='x'/> after doc('d/c/big')//e[@id = '2002']",
        "insert node attribute n { 1 } into doc('d/c/big')//e[@id = '2003']",
        "replace node doc('d/c/big')//e[@id = '2004'] with <e id='y'>text</e>",
        "declare updating function local:f($n) { rename node $n as 'f' }; \
         local:f(doc('d/c/big')//e[@id = '2005'])",
    ] {
        if !query.starts_with("declare") {
            assert_eq!(update(&s, &whole(query)), Err("urdr:LIMT0001".into()));
        }
        assert_eq!(update(&s, query), Ok(1), "{query}");
    }
    let now = text(&s, "c/big");
    let from = now.find("<e id='1999'>").or(now.find("<e id=\"1999\">"));
    assert_eq!(
        now[from.unwrap()..]
            .replace('"', "'")
            .lines()
            .take(8)
            .map(str::trim)
            .collect::<Vec<_>>(),
        [
            "<e id='1999'><k>entry number 1999</k></e>",
            "<e id='2000'><k>new</k></e>",
            "",
            "<e id='2002'><k>entry number 2002</k></e><e id='x'/>",
            "<e id='2003' n='1'><k>entry number 2003</k></e>",
            "<e id='y'>text</e>",
            "<f id='2005'><k>entry number 2005</k></f>",
            "<e id='2006'><k>entry number 2006</k></e>",
        ]
    );
    let r = s.check_indexes("d", &CancelToken::new()).unwrap();
    assert!(r.problems.is_empty(), "{:#?}", r.problems);
}

/// Under `declare revalidation lax` the new version is validated whole,
/// so the document is read whole.
#[test]
fn an_update_that_revalidates_reads_the_whole_document() {
    let (_dir, engine) = engine();
    let engine = engine.with_limits(QueryLimits {
        memory: Some(100_000),
        ..QueryLimits::default()
    });
    let s = engine.session("admin");
    let entries: String = (0..4000)
        .map(|i| format!("<e id='{i}'><k>entry number {i}</k></e>"))
        .collect();
    store(&s, "c/big", &format!("<r>{entries}</r>"));
    let query = "delete node doc('d/c/big')//e[@id = '2000']";
    assert_eq!(
        update(&s, &format!("declare revalidation lax; {query}")),
        Err("urdr:LIMT0001".into())
    );
    assert_eq!(update(&s, query), Ok(1));
}

/// A condition that looks from the root sees the whole document, so it
/// picks the nodes to change as it would in one read whole.
#[test]
fn an_update_whose_condition_looks_from_the_root_sees_the_whole_document() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    let entries: String = (0..2000)
        .map(|i| format!("<e id='{i}'><k>v{i}</k></e>"))
        .collect();
    store(&s, "c/big", &format!("<r>{entries}</r>"));
    let of = |id: u32, when: &str| format!("doc('d/c/big')//e[@id = '{id}'][{when}]");
    let gone = format!("delete node {}", of(5, "empty(//k[. = 'v7'])"));
    assert_eq!(update(&s, &gone), Ok(0));
    let there = format!("delete node {}", of(5, "//k = 'v7'"));
    assert_eq!(update(&s, &there), Ok(1));
    let count = format!(
        "for $e in {} return replace value of node $e/k with $e/count(//e)",
        of(7, "k")
    );
    assert_eq!(update(&s, &count), Ok(1));
    let now = text(&s, "c/big");
    assert!(!now.contains("<k>v5</k>"));
    assert!(now.contains("<k>1999</k>"), "the entries it counted");
}

/// The answer of a query with document `c/x` as context item.
fn ask(s: &Session, query: &str) -> Result<Vec<String>, String> {
    let request = QueryRequest {
        query: query.into(),
        context: Some(DocumentRef {
            database: "d".into(),
            path: "c/x".into(),
        }),
        ..QueryRequest::default()
    };
    let items = s
        .execute(&request, &CancelToken::new())
        .map_err(|e| e.code.to_string())?;
    items
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect::<Result<_, _>>()
        .map_err(|e| e.code.to_string())
}

/// Queries of a big context document, which is read in part when only
/// index scans look at it, answer as when it is read whole. The document
/// is changed before each pair, so that no whole one is kept.
#[test]
fn a_context_document_read_in_part_answers_as_a_whole_one() {
    let (_dir, engine) = engine();
    let s = engine.session("admin");
    index(&s, "keys", "//e", &["@id"]);
    let mut rng = Rng { state: 7, id: 0 };
    let mut entries = String::new();
    while entries.len() < 1_500_000 {
        entries.push_str(&rng.entry());
    }
    store(
        &s,
        "c/x",
        &format!("<r xmlns:p='urn:p'>{entries}<e id='touch' n=''/></r>"),
    );
    store(&s, "c/y", "<r><e id='7'><k>v1</k></e></r>");
    let mut version = 0;
    let mut touch = || {
        version += 1;
        let n = "doc('d/c/x')//e[@id = 'touch']/@n";
        let changed = update(&s, &format!("replace value of node {n} with {version}"));
        assert_eq!(changed, Ok(1));
    };
    for query in [
        "//e[@id = '$1']",
        "//e[@id = '$1']/k/string()",
        "//e[@id = '$1']/(k, w, @*)[last()]/string()",
        "//e[@id = '$1'][//e[@id = '$2']/k]/@id/string()",
        "//e[@id = '$1'][empty(//e[@id = 'none'])]/@id/string()",
        "for $e in (//e[@id = '$1'], //e[@id = '$2']) order by $e/k return name($e/..)",
        "//e[@id = '$1'] << //e[@id = '$2']",
        "(//e[@id = '$1'] | //e[@id = '$2'] | //e[@id = '$1'])/k",
        "//e[@id = 'none']/k",
        "exists(//e[@id = 'none']), exists(//e[@id = '$1'])",
        "count(//k), //e[@id = '$1']/k",
        "(//e)[3]/@id/string()",
        "(//k)[last()]",
        "//e[@id = '$1']/ancestor::r/@*",
        "//e[@id = '$1']/../e[1]",
        "doc('d/c/y')//e[@id = '7'] ! (k, //e[@id = '7']/k)",
        "//e[@id = '7']/k, doc('d/c/y')//e[@id = '7']/k",
        "doc('d/c/x')//e[@id = '$1']/k, //e[@id = '$2']/k",
        "declare variable $e := //e[@id = '$1']; doc('d/c/y')//e/$e/k",
        "declare function local:f($n) { $n/k }; local:f(//e[@id = '$1'])",
        "//e[@id = '$1']/k transform with { rename node . as 'q' }",
        "base-uri(//e[@id = '$1']), path(//e[@id = '$1'])",
        "in-scope-prefixes(//e[@id = '$1'])",
        "xpath:evaluate('count(../e)', map { 'context-item': //e[@id = '$1'] })",
        "collection()//e[@id = '7']/k",
        "//e[@id = '$1']/string(), document-uri(.)",
    ] {
        let (a, b) = (1 + rng.below(rng.id), 1 + rng.below(rng.id));
        let query = query
            .replace("$1", &a.to_string())
            .replace("$2", &b.to_string())
            .replace("xpath:", "Q{urn:urdr:xpath}");
        // Asked with `.` as well, which has the document read whole.
        let (head, body) = query
            .rfind("; ")
            .map_or(("", &*query), |at| query.split_at(at + 2));
        touch();
        let part = ask(&s, &query);
        touch();
        let whole = ask(
            &s,
            &format!("{head}let $dot := . return ({body})[count($dot) = 1]"),
        );
        assert_eq!(part, whole, "{query}");
        assert!(part.is_ok(), "{query}: {part:?}");
    }
}
