//! Stored documents named with addresses a stylesheet or query computes,
//! read when it asks for them (decision `late-reads`).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, Grant, Privilege, QueryRequest,
    ScramCredential, StoreMode, TransformOutput, TransformRequest, Value,
};

const PASSWORD: &str = "a long enough password";

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
    let a = engine.session("admin");
    a.create_database("dict").unwrap();
    for c in ["entries", "xsl", "xsl/common", "lookup"] {
        a.create_collection("dict", c).unwrap();
    }
    store(
        &engine,
        "entries/e1.xml",
        r#"<entry ref="water"><form>water</form></entry>"#,
    );
    store(
        &engine,
        "lookup/water.xml",
        r#"<label lang="de">Wasser</label>"#,
    );
    store(
        &engine,
        "xsl/i18n.xml",
        r#"<i18n><entry key="Contents"><text xml:lang="de">Inhalt</text></entry></i18n>"#,
    );
    (dir, engine)
}

fn store(engine: &Engine, path: &str, text: &str) {
    engine
        .session("admin")
        .store_document("dict", path, StoreMode::Upsert, text.as_bytes().to_vec())
        .unwrap();
}

fn doc(path: &str) -> DocumentRef {
    DocumentRef {
        database: "dict".into(),
        path: path.into(),
    }
}

fn transform(
    engine: &Engine,
    user: &str,
    stylesheet: &str,
    source: Option<&str>,
    parameters: Vec<(String, String, Vec<Value>)>,
) -> Result<TransformOutput, EngineError> {
    let r = TransformRequest {
        stylesheet: doc(stylesheet),
        source: source.map(doc),
        parameters,
        ..TransformRequest::default()
    };
    engine.session(user).transform(&r, &CancelToken::new())
}

fn text(out: &TransformOutput) -> String {
    String::from_utf8(out.principal.data.clone()).unwrap()
}

fn query_with(
    engine: &Engine,
    user: &str,
    request: &QueryRequest,
) -> Result<Vec<String>, EngineError> {
    engine
        .session(user)
        .execute(request, &CancelToken::new())?
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

fn query(engine: &Engine, user: &str, q: &str) -> Result<Vec<String>, EngineError> {
    let request = QueryRequest {
        query: q.into(),
        ..QueryRequest::default()
    };
    query_with(engine, user, &request)
}

fn param(name: &str, value: &str) -> (String, String, Vec<Value>) {
    (
        String::new(),
        name.into(),
        vec![Value::String(value.into())],
    )
}

/// The pattern of the TEI stylesheets' `common/functions.xsl`: a module
/// in a sub-collection reads a file next to its parent through
/// `document('../i18n.xml', document(''))`.
#[test]
fn a_module_reads_a_document_relative_to_itself() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/common/functions.xsl",
        r#"<xsl:stylesheet version="3.0"
            xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
            xmlns:f="urn:f" xmlns:xs="http://www.w3.org/2001/XMLSchema">
          <xsl:function name="f:i18n" as="xs:string">
            <xsl:param name="key"/>
            <xsl:sequence select="string(document('../i18n.xml', document(''))
              //entry[@key = $key]/text[@xml:lang = 'de'])"/>
          </xsl:function>
          <xsl:function name="f:self" as="xs:string">
            <xsl:sequence select="local-name(document('')/*)"/>
          </xsl:function>
        </xsl:stylesheet>"#,
    );
    store(
        &engine,
        "xsl/main.xsl",
        r#"<xsl:stylesheet version="3.0"
            xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns:f="urn:f">
          <xsl:include href="common/functions.xsl"/>
          <xsl:output method="text"/>
          <xsl:template match="/">
            <xsl:value-of select="f:i18n('Contents'), f:self()"/>
          </xsl:template>
        </xsl:stylesheet>"#,
    );
    let out = transform(
        &engine,
        "admin",
        "xsl/main.xsl",
        Some("entries/e1.xml"),
        vec![],
    )
    .unwrap();
    assert_eq!(text(&out), "Inhalt stylesheet");
}

#[test]
fn a_stylesheet_reads_documents_at_addresses_it_builds() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/lookup.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
          <xsl:output method="text"/>
          <xsl:template match="entry">
            <xsl:value-of select="doc(concat('../lookup/', @ref, '.xml'))/label,
              doc-available(concat('../lookup/', @ref, '-not.xml')),
              doc(concat('/dict/lookup/', @ref, '.xml')) is doc('/dict/lookup/water.xml')"/>
          </xsl:template>
        </xsl:stylesheet>"#,
    );
    let out = transform(
        &engine,
        "admin",
        "xsl/lookup.xsl",
        Some("entries/e1.xml"),
        vec![],
    )
    .unwrap();
    assert_eq!(text(&out), "Wasser false true");
}

/// The pattern of the TEI `odd2odd.xsl`: an address from a parameter,
/// checked with `doc-available` directly and through a variable.
#[test]
fn a_stylesheet_reads_the_document_a_parameter_names() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/param.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
          <xsl:output method="text"/>
          <xsl:param name="source"/>
          <xsl:param name="fallback" select="'/dict/lookup/none.xml'"/>
          <xsl:variable name="which">
            <xsl:choose>
              <xsl:when test="$source != ''"><xsl:value-of select="$source"/></xsl:when>
              <xsl:otherwise><xsl:value-of select="$fallback"/></xsl:otherwise>
            </xsl:choose>
          </xsl:variable>
          <xsl:template name="xsl:initial-template">
            <xsl:value-of select="doc-available($source), doc-available($which),
              doc($which)/label"/>
          </xsl:template>
        </xsl:stylesheet>"#,
    );
    let out = transform(
        &engine,
        "admin",
        "xsl/param.xsl",
        None,
        vec![param("source", "/dict/lookup/water.xml")],
    )
    .unwrap();
    assert_eq!(text(&out), "true true Wasser");
}

#[test]
fn late_reads_need_read_access() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/lookup.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
          <xsl:output method="text"/>
          <xsl:template match="entry">
            <xsl:value-of select="doc-available(concat('../lookup/', @ref, '.xml'))"/>
          </xsl:template>
        </xsl:stylesheet>"#,
    );
    let a = engine.session("admin");
    a.create_user("u", PASSWORD).unwrap();
    a.create_role("r").unwrap();
    a.add_role("u", "r").unwrap();
    for c in ["entries", "xsl"] {
        a.grant(
            "r",
            Grant::Collection {
                database: "dict".into(),
                collection: c.into(),
                privilege: Privilege::Read,
            },
        )
        .unwrap();
    }
    let run = || {
        transform(
            &engine,
            "u",
            "xsl/lookup.xsl",
            Some("entries/e1.xml"),
            vec![],
        )
    };
    assert_eq!(text(&run().unwrap()), "false");
    let e = query(&engine, "u", "doc(concat('dict/lookup/', 'water.xml'))").unwrap_err();
    assert_eq!(e.code.to_string(), "err:FODC0002", "{e}");
    a.grant(
        "r",
        Grant::Collection {
            database: "dict".into(),
            collection: "lookup".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    assert_eq!(text(&run().unwrap()), "true");
}

#[test]
fn a_query_reads_documents_at_addresses_it_builds() {
    let (_dir, engine) = engine();
    assert_eq!(
        query(
            &engine,
            "admin",
            "let $p := concat('dict/lookup/', 'water.xml') \
             return (doc($p)/label/string(), doc($p) is doc('dict/lookup/water.xml'), \
                     doc-available(concat($p, '.not')))"
        )
        .unwrap(),
        ["Wasser", "true", "false"]
    );
    // Another database, named by no literal.
    engine.session("admin").create_database("other").unwrap();
    engine
        .session("admin")
        .create_collection("other", "c")
        .unwrap();
    engine
        .session("admin")
        .store_document("other", "c/a.xml", StoreMode::Upsert, b"<a>1</a>".to_vec())
        .unwrap();
    assert_eq!(
        query(
            &engine,
            "admin",
            "doc(concat('other', '/c/a.xml'))/a/string()"
        )
        .unwrap(),
        ["1"]
    );
    // Collections are still read only when named before the query runs.
    let e = query(&engine, "admin", "collection(concat('dict/', 'lookup'))").unwrap_err();
    assert_eq!(e.code.to_string(), "err:FODC0002", "{e}");
}

#[test]
fn a_document_read_late_is_the_context_document_node() {
    let (_dir, engine) = engine();
    let request = QueryRequest {
        query: "(. is doc(concat('dict/entries/', 'e1.xml')), \
                 //entry is doc(concat('dict/entries/', 'e1.xml'))/entry)"
            .into(),
        context: Some(doc("entries/e1.xml")),
        ..QueryRequest::default()
    };
    let items = query_with(&engine, "admin", &request).unwrap();
    assert_eq!(items, ["true", "true"]);
}

#[test]
fn documents_read_late_count_toward_the_memory_limit() {
    let (_dir, engine) = engine();
    let big = format!(
        "<big>{}</big>",
        (0..2000)
            .map(|i| format!("<e n='{i}'>entry {i}</e>"))
            .collect::<String>()
    );
    store(&engine, "lookup/big.xml", &big);
    let engine = engine.with_limits(urdr_engine::QueryLimits {
        memory: Some(4_000),
        ..urdr_engine::QueryLimits::default()
    });
    assert_eq!(
        query(
            &engine,
            "admin",
            "doc(concat('dict/lookup/', 'water.xml'))/label/string()"
        )
        .unwrap(),
        ["Wasser"]
    );
    let e = query(
        &engine,
        "admin",
        "count(doc(concat('dict/lookup/', 'big.xml'))//e)",
    )
    .unwrap_err();
    assert!(e.code.to_string().starts_with("urdr:LIMT"), "{e}");
}

/// An engine whose queries run on `cores` threads, with documents
/// `many/1.xml` to `many/24.xml` in the database.
fn engine_with_many(cores: usize) -> (tempfile::TempDir, Engine) {
    let (dir, engine) = engine();
    engine
        .session("admin")
        .create_collection("dict", "many")
        .unwrap();
    for n in 1..=24 {
        let entries: String = (0..40 + n).map(|i| format!("<e>{i}</e>")).collect();
        store(
            &engine,
            &format!("many/{n}.xml"),
            &format!("<d n='{n}'>{entries}</d>"),
        );
    }
    let engine = engine.with_limits(urdr_engine::QueryLimits {
        cores: std::num::NonZeroUsize::new(cores),
        ..urdr_engine::QueryLimits::default()
    });
    (dir, engine)
}

/// A loop whose turns each open a stored document of their own, at an
/// address the turn computes. The turns read them at the same time
/// (decision `late-reads`, "Several at once"), and the query gives the
/// same on every number of threads: each document once, the same node
/// whoever asks, and the documents in the order of their addresses
/// whatever order they were opened in.
#[test]
fn a_loop_that_opens_a_document_each_turn_gives_the_same_on_every_number_of_threads() {
    let q = "declare function local:each($s) { \
               for $x in $s \
               let $d := doc(concat('dict/many/', $x, '.xml')) \
               return (sum(for $i in 1 to 300 return $i mod 7)[. lt 0], \
                       count($d//e) * 100 + xs:integer($d/d/@n)) }; \
             declare function local:tried($s) { \
               try { sum(local:each($s)) } catch * { local-name-from-QName($err:code) } }; \
             let $order := (24, 3, 17, 9, 1, 12, 20, 5, 8, 22, 2, 15, 11, 19, 6, 23, 14, 4, 21, 10, \
                            13, 7, 18, 16) \
             let $r := local:each(($order, $order, $order)) \
             let $roots := (for $x in ($order, $order, $order) \
                            return (sum(for $i in 1 to 300 return $i mod 7)[. lt 0], \
                                    doc(concat('dict/many/', $x, '.xml'))/d)) \
             let $docs := for $x in reverse(1 to 24) return doc(concat('dict/many/', $x, '.xml')) \
             return (sum($r), \
                     string-join($docs/d/@n, ' '), \
                     every $i in 2 to 24 satisfies ($docs/d)[$i - 1] << ($docs/d)[$i], \
                     count(distinct-values($docs ! generate-id(.))), \
                     concat(count($roots), ' ', count($roots/.), ' ', \
                            count(distinct-values($roots ! generate-id(.)))), \
                     every $x in 1 to 24 satisfies \
                       $docs[25 - $x] is doc(concat('dict/', 'many/', $x, '.xml')), \
                     local:tried(($order, 25, $order)), \
                     local:tried((1 to 24) ! (. + 0)), \
                     doc-available(concat('dict/many/', 25, '.xml')))";
    let run = |cores: usize| {
        let (_dir, engine) = engine_with_many(cores);
        query(&engine, "admin", q).unwrap()
    };
    let one = run(1);
    // 24 documents of 40 + n entries each, three times over.
    let sum: usize = (1..=24).map(|n| (40 + n) * 100 + n).sum();
    assert_eq!(one[0], (3 * sum).to_string());
    // By address: "many/10.xml" is before "many/2.xml".
    assert_eq!(
        one[1],
        "1 10 11 12 13 14 15 16 17 18 19 2 20 21 22 23 24 3 4 5 6 7 8 9"
    );
    // Three turns that ask for one document get one node.
    assert_eq!(one[2..6], ["true", "24", "72 24 24", "true"]);
    assert_eq!(one[6..], ["FODC0002", &sum.to_string(), "false"]);
    assert_eq!(run(2), one);
    assert_eq!(run(4), one);
}

/// The same for a user who may read only some of the documents: a turn
/// that opens one the user may not read fails as on one thread, and
/// what other turns read meanwhile gives the user nothing more.
#[test]
fn turns_that_read_at_the_same_time_read_only_what_the_user_may() {
    let (_dir, engine) = engine_with_many(4);
    let a = engine.session("admin");
    a.create_collection("dict", "closed").unwrap();
    // Turn 13 opens document 14.
    store(&engine, "closed/14.xml", "<d n='14'><e>secret</e></d>");
    a.create_user("reader", PASSWORD).unwrap();
    a.grant_user(
        "reader",
        Grant::Collection {
            database: "dict".into(),
            collection: "many".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let q = |closed: &str| {
        format!(
            "declare function local:each($s) {{ \
               for $x in $s \
               let $c := if ($x eq 13) then '{closed}' else 'many' \
               return (sum(for $i in 1 to 300 return $i mod 7)[. lt 0], \
                       string(doc(concat('dict/', $c, '/', $x mod 24 + 1, '.xml'))/d/@n)) }}; \
             try {{ string-join(local:each(1 to 48), ' ') }} \
             catch * {{ local-name-from-QName($err:code), \
                       doc-available(concat('dict/closed/', '14.xml')) }}"
        )
    };
    let all: Vec<String> = (1..=48).map(|x| (x % 24 + 1).to_string()).collect();
    assert_eq!(
        query(&engine, "reader", &q("many")).unwrap(),
        [all.join(" ")]
    );
    assert_eq!(
        query(&engine, "reader", &q("closed")).unwrap(),
        ["FODC0002", "false"]
    );
    // The administrator may read it.
    assert_eq!(
        query(&engine, "admin", &q("closed")).unwrap(),
        [all.join(" ")]
    );
}
