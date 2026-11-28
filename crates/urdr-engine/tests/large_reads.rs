//! A large document a query or a transformation reads from outside the
//! database is read in parts side by side (decision `read-on-threads`),
//! on threads taken under the query's own number and the server's
//! count. What is read is the same on every number of threads: these
//! tests ask the same of an engine that has threads to lend and of one
//! that has none, which reads with the single reader.
#![allow(clippy::unwrap_used)]

use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, QueryLimits, QueryRequest,
    Sandbox, SandboxConfig, ScramCredential, StoreMode, TransformRequest,
};

const PASSWORD: &str = "a long enough password";

/// A document of at least `least` bytes with what a reader in parts has
/// to carry from one part to the next: nested sections that stay open
/// over many entries, namespaces declared on them and declared again
/// below, `xml:space`, `xml:lang`, `xml:base`, comments, processing
/// instructions and CDATA sections with markup in them, and mixed text.
fn document(least: usize, seed: usize) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- a dictionary -->\n\
         <d:dict xmlns:d=\"urn:dict\" xmlns=\"urn:plain\" xml:lang=\"en\">",
    );
    let mut n = seed;
    let mut entry = 0;
    while xml.len() < least {
        n += 1;
        let _ = write!(
            xml,
            "<d:part n=\"{n}\" xmlns:p=\"urn:part{}\" xml:base=\"part{n}/\">\
             <?part number {n}?><!-- <d:part> is not closed here: </d:part -->",
            n % 3
        );
        for section in 0..4 {
            let _ = write!(
                xml,
                "<section xml:space=\"{}\" xml:lang=\"l{section}\">",
                if section % 2 == 0 {
                    "preserve"
                } else {
                    "default"
                }
            );
            for _ in 0..40 {
                entry += 1;
                let _ = write!(
                    xml,
                    "<p:entry id=\"e{entry}\" p:kind=\"k{}\" xmlns:d=\"urn:other{}\">\
                     <form> word{entry} </form> and <![CDATA[<form>&amp;</form>]]> text \
                     <d:sense n=\"{}\">meaning &lt;{entry}&gt; &#x41;</d:sense>\
                     <empty/><!-- e{entry} --><?mark {entry}?>\n  </p:entry>",
                    entry % 5,
                    entry % 2,
                    entry % 7,
                );
            }
            xml.push_str("</section>");
        }
        xml.push_str("</d:part>");
    }
    xml.push_str("</d:dict>\n<?end?>");
    xml
}

/// What a query can see of the document `$d`: how many nodes of each
/// kind, their names and namespaces, the text, the namespaces in scope,
/// the base URIs and languages, and the order of the nodes.
const SEEN: &str = "\
    count($d//*), count($d//@*), count($d//text()), count($d//comment()), \
    count($d//processing-instruction()), count($d/node()), \
    string-length(string($d)), \
    sum(for $t in $d//text() return string-length($t)), \
    string-join(distinct-values($d//*/namespace-uri()), ' '), \
    string-join(distinct-values($d//*/name()), ' '), \
    string-join(distinct-values($d//@*/name()), ' '), \
    string-join(distinct-values($d//*/string-join(for $p in in-scope-prefixes(.) \
        order by $p return concat($p, '=', namespace-uri-for-prefix($p, .)), ',')), ' | '), \
    string-join(distinct-values($d//*/replace(base-uri(.), '^.*/open/', '')), ' ')[string-length() lt 4000], \
    count(distinct-values($d//*/base-uri(.))), \
    string-join(distinct-values($d//*/string(ancestor-or-self::*[@xml:lang][1]/@xml:lang)), ' '), \
    count($d//*:entry[*:form = concat(' word', substring(@id, 2), ' ')]), \
    count($d//*:entry[*:sense = concat('meaning <', substring(@id, 2), '> A')]), \
    count($d//*:entry[contains(., '<form>&amp;amp;</form>')]), \
    count($d//*:section[*:entry[1]/preceding-sibling::node()]), \
    (let $all := $d//*:entry return \
     every $i in 1 to count($all) satisfies $all[$i]/@id = concat('e', $i)), \
    every $p in $d/*/* satisfies count($p/*) = 4 and $p/processing-instruction() = concat('number ', $p/@n), \
    string-join(($d//*:entry)[position() = (1, 700, last())]/@id, ' '), \
    string(($d//comment())[last()]), string($d/processing-instruction()), \
    count($d//*:entry/*:sense/parent::*) = count($d//*:entry), \
    ($d//*:entry)[900]/*:form/.. is ($d//*:entry)[900], \
    (let $all := $d//node() return \
     every $i in (1, 450, 2000, count($all) - 1) satisfies $all[$i] << $all[$i + 1])";

struct Setup {
    dir: tempfile::TempDir,
    engine: Engine,
}

impl Setup {
    /// An engine whose queries run on up to `cores` threads, with
    /// `helpers` threads beside their own for all queries together, and
    /// whose sandbox opens the folder `open`.
    fn new(cores: usize, helpers: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (data, open) = (dir.path().join("data"), dir.path().join("open"));
        for d in [&data, &open] {
            std::fs::create_dir_all(d).unwrap();
        }
        let sandbox = Sandbox::new(
            &SandboxConfig {
                folders: vec![open],
                ..SandboxConfig::default()
            },
            &[&data],
        )
        .unwrap();
        let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
        let engine = Engine::open(&data, Arc::new(AccessControl::in_memory(admin)))
            .unwrap()
            .with_limits(QueryLimits {
                cores: NonZeroUsize::new(cores),
                ..QueryLimits::default()
            })
            .with_query_helper_threads(helpers)
            .with_sandbox(sandbox);
        let a = engine.session("admin");
        a.create_database("dict").unwrap();
        a.create_collection("dict", "c").unwrap();
        Setup { dir, engine }
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join("open").join(name), text).unwrap();
    }

    /// The `file:` URI of the open folder.
    fn open(&self) -> String {
        let path = self.dir.path().canonicalize().unwrap().join("open");
        let text = path.to_string_lossy().replace('\\', "/");
        format!("file:///{}/", text.trim_start_matches('/'))
    }

    fn query(&self, query: &str) -> Result<String, EngineError> {
        let request = QueryRequest {
            query: query.into(),
            ..QueryRequest::default()
        };
        let mut out = Vec::new();
        for item in self
            .engine
            .session("admin")
            .execute(&request, &CancelToken::new())?
        {
            out.push(String::from_utf8(item?.data).unwrap());
        }
        Ok(out.join("\n"))
    }
}

/// The numbers of threads asked: one thread, which reads with the
/// single reader; several with none to lend, which does too; and
/// several with threads to lend, which read in parts.
const WAYS: [(usize, usize); 5] = [(1, 8), (4, 0), (2, 8), (4, 8), (8, 2)];

/// What `ask` answers on each of [`WAYS`], which must be the same.
fn same_on_every_number<T: PartialEq + std::fmt::Debug>(ask: impl Fn(&Setup) -> T) -> T {
    let mut answers = WAYS.iter().map(|&(cores, helpers)| {
        let answer = ask(&Setup::new(cores, helpers));
        (cores, helpers, answer)
    });
    let (_, _, first) = answers.next().unwrap();
    for (cores, helpers, answer) in answers {
        assert_eq!(
            answer, first,
            "{cores} cores with {helpers} threads to lend"
        );
    }
    first
}

#[test]
fn a_large_file_is_the_same_document_on_every_number_of_threads() {
    let xml = document(1_200_000, 0);
    let seen = same_on_every_number(|s| {
        s.write("big.xml", &xml);
        s.query(&format!(
            "let $d := doc('{}big.xml') return ({SEEN})",
            s.open()
        ))
        .unwrap()
    });
    // The answers are of the document and not of an error or of nothing.
    let lines: Vec<&str> = seen.lines().collect();
    let entries = xml.matches("<p:entry ").count();
    assert!(entries > 2000, "{entries}");
    assert_eq!(
        lines[1],
        (2 * entries
            + xml.matches("<d:part ").count() * 2
            + xml.matches("<section ").count() * 2
            + xml.matches("<d:sense ").count()
            + 1)
        .to_string()
    );
    assert_eq!(
        lines[3],
        (entries + xml.matches("<d:part ").count() + 1).to_string()
    );
    assert!(seen.contains("urn:dict urn:plain urn:part1"), "{seen}");
    // The entries whose form, sense and CDATA section read as written.
    let all = entries.to_string();
    assert_eq!(lines[15..18], [&all, &all, &all], "{seen}");
    assert_eq!(lines[18..21], ["0", "true", "true"], "{seen}");
    assert_eq!(lines[21], format!("e1 e700 e{entries}"), "{seen}");
    assert_eq!(
        lines[22..],
        [&format!(" e{entries} "), "", "true", "true", "true"],
        "{seen}"
    );
}

/// A file the reader in parts leaves to the single reader gives what it
/// gave: one with a document type declaration, one that is not
/// well-formed (the error names the same place), and a small one.
#[test]
fn what_is_not_read_in_parts_is_read_as_before() {
    let body = document(700_000, 3);
    let (declaration, rest) = body.split_once('\n').unwrap();
    let typed = format!(
        "{declaration}\n<!DOCTYPE d:dict [<!ENTITY who \"somebody\">\
         <!ATTLIST section kind CDATA \"plain\">]>\n{rest}"
    );
    let broken = body.replacen("<empty/><!-- e1900 -->", "<empty><!-- e1900 -->", 1);
    assert_ne!(broken, body);
    let seen = same_on_every_number(|s| {
        s.write("typed.xml", &typed);
        s.write("broken.xml", &broken);
        s.write("small.xml", "<a xmlns='urn:plain'><b/> <b/></a>");
        let open = s.open();
        let typed = s
            .query(&format!(
                "let $d := doc('{open}typed.xml') return \
                 (count($d//*:section[@kind = 'plain']), {SEEN})"
            ))
            .unwrap();
        let broken = s
            .query(&format!("count(doc('{open}broken.xml')//*)"))
            .unwrap_err();
        let small = s
            .query(&format!("count(doc('{open}small.xml')//node())"))
            .unwrap();
        (
            typed,
            (
                broken.code.to_string(),
                broken.message.replace(&open, "open/"),
            ),
            small,
        )
    });
    assert!(
        seen.0
            .starts_with(&format!("{}\n", body.matches("<section ").count()))
    );
    assert_eq!(seen.1.0, "err:FODC0002");
    assert!(seen.1.1.contains("'open/broken.xml'"), "{}", seen.1.1);
    assert_eq!(seen.2, "4");
}

/// The turns of a loop that each open a large file read them on the
/// threads the loop left free, and a file two turns ask for is read
/// once. The documents stand in the order of their URIs.
#[test]
fn a_loop_whose_turns_open_large_files_gives_the_same_on_every_number() {
    let files: Vec<String> = (0..5)
        .map(|n| document(560_000 + n * 9_000, n * 11))
        .collect();
    let seen = same_on_every_number(|s| {
        for (n, xml) in files.iter().enumerate() {
            s.write(&format!("f{n}.xml"), xml);
        }
        s.query(&format!(
            "declare variable $open := '{}'; \
             declare function local:each($s) {{ \
               for $x in $s \
               let $d := doc(concat($open, 'f', $x mod 5, '.xml')) \
               return (sum(for $i in 1 to 200 return $i mod 7)[. lt 0], \
                       count($d//*) + count($d//@*) * 3 + string-length(string(($d//*:form)[last()]))) }}; \
             let $r := local:each((3, 1, 4, 0, 2, 3, 0, 1, 4, 2, 2, 3)) \
             let $docs := for $x in reverse(0 to 4) return doc(concat($open, 'f', $x, '.xml')) \
             return (string-join($r ! string(), ' '), \
                     every $i in 2 to 5 satisfies ($docs/*)[$i - 1] << ($docs/*)[$i], \
                     string-join($docs/*/*[1]/@n, ' '), \
                     every $x in 0 to 4 satisfies $docs[5 - $x] is doc(concat($open, 'f', $x, '.xml')))",
            s.open()
        ))
        .unwrap()
    });
    let lines: Vec<&str> = seen.lines().collect();
    assert_eq!(lines[0].split(' ').count(), 12, "{seen}");
    assert_eq!(&lines[1..], ["true", "1 12 23 34 45", "true"], "{seen}");
}

const COUNTING: &str = r#"<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns:d="urn:dict"
    xpath-default-namespace="urn:plain">
  <xsl:strip-space elements="section d:part"/>
  <xsl:preserve-space elements="form"/>
  <xsl:output method="text"/>
  <xsl:template match="/">
    <xsl:value-of select="count(//*), count(//@*), count(//text()), count(//comment()),
        count(//section/text()), count(//d:part/text()), count(//*:entry/text()),
        string-length(string(.)), string-join(distinct-values(//*/namespace-uri()), ' '),
        count(//form[starts-with(., ' word')]), count(//*:entry[*:sense[contains(., '&lt;')]]),
        string((//*:entry)[last()]/@id), string(/processing-instruction())"/>
  </xsl:template>
</xsl:stylesheet>"#;

/// The source of a transformation, sent with the request or stored and
/// read again with the stylesheet's whitespace rules, is the same
/// source on every number of threads, and one that is not well-formed
/// is refused with the same message.
#[test]
fn a_large_source_is_the_same_on_every_number_of_threads() {
    let xml = document(1_100_000, 5);
    let broken = xml.replacen("<empty/><!-- e2100 -->", "<empty><!-- e2100 -->", 1);
    assert_ne!(broken, xml);
    let seen = same_on_every_number(|s| {
        let a = s.engine.session("admin");
        let stylesheet = DocumentRef {
            database: "dict".into(),
            path: "c/count.xsl".into(),
        };
        let run = |source: Option<&str>, source_text: Option<&str>, cores: u32| {
            let request = TransformRequest {
                stylesheet: stylesheet.clone(),
                stylesheet_text: Some(COUNTING.as_bytes().to_vec()),
                source: source.map(|path| DocumentRef {
                    database: "dict".into(),
                    path: path.into(),
                }),
                source_text: source_text.map(|text| text.as_bytes().to_vec()),
                cores,
                ..TransformRequest::default()
            };
            a.transform(&request, &CancelToken::new())
                .map(|out| String::from_utf8(out.principal.data).unwrap())
                .map_err(|e| (e.code.to_string(), e.message.clone()))
        };
        a.store_document(
            "dict",
            "c/big.xml",
            StoreMode::Upsert,
            xml.as_bytes().to_vec(),
        )
        .unwrap();
        let sent = run(None, Some(&xml), 0).unwrap();
        // A request may ask for fewer threads than the server gives.
        assert_eq!(run(None, Some(&xml), 1).unwrap(), sent);
        assert_eq!(run(None, Some(&xml), 2).unwrap(), sent);
        (
            sent,
            run(Some("c/big.xml"), None, 0).unwrap(),
            run(None, Some(&broken), 0).unwrap_err(),
        )
    });
    let entries = xml.matches("<p:entry ").count();
    assert!(
        seen.0
            .contains(&format!(" {entries} {entries} e{entries} ")),
        "{}",
        seen.0
    );
    // Whitespace alone is stripped in `section` and `d:part`: none of
    // their text is left, the text of the entries is.
    let counts: Vec<&str> = seen.0.split(' ').collect();
    assert_eq!(&counts[4..6], ["0", "0"], "{}", seen.0);
    assert_eq!(seen.1, seen.0);
    assert_eq!(seen.2.0, "urdr:DOC0001");
}
