//! `fn:transform` inside queries (work package X-03, decision
//! `fn-transform`): stylesheets and the documents they name are read from
//! the databases when the call runs, with the caller's permissions.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, Grant, Privilege, QueryRequest,
    ScramCredential, StoreMode,
};

const PASSWORD: &str = "a long enough password";

const ENTRY: &str = r#"<entry id="e1"><form>water</form><sense>a clear liquid</sense></entry>"#;

const TO_TEXT: &str = r#"<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="text"/>
  <xsl:param name="label" select="'Entry'"/>
  <xsl:template match="entry"><xsl:value-of select="$label"/>: <xsl:value-of select="form"/></xsl:template>
</xsl:stylesheet>"#;

const WITH_PAGES: &str = r#"<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:import href="common.xsl"/>
  <xsl:template match="/">
    <index><xsl:value-of select="doc('../lookup/labels.xml')/labels/@title"/></index>
    <xsl:result-document href="pages/{entry/@id}.html" method="html">
      <p><xsl:call-template name="label"/></p>
    </xsl:result-document>
  </xsl:template>
</xsl:stylesheet>"#;

const COMMON: &str = r#"<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template name="label"><xsl:value-of select="entry/form"/></xsl:template>
</xsl:stylesheet>"#;

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
    let a = engine.session("admin");
    a.create_database("dict").unwrap();
    for c in ["entries", "xsl", "lookup"] {
        a.create_collection("dict", c).unwrap();
    }
    for (path, text) in [
        ("entries/e1.xml", ENTRY),
        ("xsl/text.xsl", TO_TEXT),
        ("xsl/pages.xsl", WITH_PAGES),
        ("xsl/common.xsl", COMMON),
        ("lookup/labels.xml", r#"<labels title="Dictionary"/>"#),
    ] {
        a.store_document("dict", path, StoreMode::Upsert, text.as_bytes().to_vec())
            .unwrap();
    }
    (dir, engine)
}

fn query(engine: &Engine, user: &str, q: &str) -> Result<Vec<String>, EngineError> {
    let r = QueryRequest {
        query: q.into(),
        ..QueryRequest::default()
    };
    engine
        .session(user)
        .execute(&r, &CancelToken::new())?
        .map(|i| i.map(|i| String::from_utf8(i.data).unwrap()))
        .collect()
}

#[test]
fn a_stored_stylesheet_runs_over_a_stored_document() {
    let (_dir, engine) = engine();
    let out = query(
        &engine,
        "admin",
        r#"fn:transform(map {
             "stylesheet-location": "/dict/xsl/text.xsl",
             "source-node": doc("/dict/entries/e1.xml"),
             "delivery-format": "serialized",
             "stylesheet-params": map { QName("", "label"): "Word" }
           })?output"#,
    )
    .unwrap();
    assert_eq!(out, vec!["Word: water".to_owned()]);
}

#[test]
fn whitespace_stripping_applies_to_the_documents_the_stylesheet_reads() {
    // Decision `strip-space-read-documents`: as for the `Transform`
    // request, stored documents read with `fn:doc` follow the
    // stylesheet's `xsl:strip-space`.
    let (_dir, engine) = engine();
    engine
        .session("admin")
        .store_document(
            "dict",
            "lookup/spaced.xml",
            StoreMode::Upsert,
            b"<labels>\n  <label>a</label>\n  <label>b</label>\n</labels>".to_vec(),
        )
        .unwrap();
    for (declaration, nodes) in [(r#"<xsl:strip-space elements="labels"/>"#, "2"), ("", "5")] {
        let out = query(
            &engine,
            "admin",
            &format!(
                r#"fn:transform(map {{
                     "stylesheet-text": '<xsl:stylesheet version="3.0"
                         xmlns:xsl="http://www.w3.org/1999/XSL/Transform">{declaration}
                       <xsl:output method="text"/>
                       <xsl:template name="xsl:initial-template">
                         <xsl:value-of select="count(doc(&apos;/dict/lookup/spaced.xml&apos;)/labels/node())"/>
                       </xsl:template>
                     </xsl:stylesheet>',
                     "stylesheet-base-uri": "/dict/xsl/",
                     "delivery-format": "serialized"
                   }})?output"#
            ),
        )
        .unwrap();
        assert_eq!(out, vec![nodes.to_owned()], "{declaration}");
    }
}

#[test]
fn a_stylesheet_text_runs_over_a_constructed_node() {
    let (_dir, engine) = engine();
    let out = query(
        &engine,
        "admin",
        r#"let $sheet := <xsl:stylesheet version="3.0"
               xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:template match="/"><n><xsl:value-of select="count(//w)"/></n></xsl:template>
           </xsl:stylesheet>
           return (
             fn:transform(map { "stylesheet-node": $sheet,
                                "source-node": document { <s><w/><w/></s> } })?output/n/string(),
             fn:transform(map { "stylesheet-text": serialize($sheet),
                                "source-node": document { <s><w/></s> } })?output/n/string()
           )"#,
    )
    .unwrap();
    assert_eq!(out, vec!["2".to_owned(), "1".to_owned()]);
}

#[test]
fn imports_documents_and_result_documents_resolve_in_the_database() {
    let (_dir, engine) = engine();
    let out = query(
        &engine,
        "admin",
        r#"let $r := fn:transform(map {
             "stylesheet-location": "/dict/xsl/pages.xsl",
             "source-node": doc("/dict/entries/e1.xml"),
             "base-output-uri": "urdr:/site/index.xml"
           })
           return (
             sort(map:keys($r)),
             $r?("urdr:/site/index.xml")/index/string(),
             $r?("urdr:/site/pages/e1.html")//p/string()
           )"#,
    )
    .unwrap();
    assert_eq!(
        out,
        vec![
            "urdr:/site/index.xml".to_owned(),
            "urdr:/site/pages/e1.html".to_owned(),
            "Dictionary".to_owned(),
            "water".to_owned(),
        ]
    );
}

#[test]
fn errors_have_the_fn_transform_codes() {
    let (_dir, engine) = engine();
    let code = |q: &str| query(&engine, "admin", q).unwrap_err().code.to_string();
    assert_eq!(code(r#"fn:transform(map {})"#), "err:FOXT0002");
    assert_eq!(
        code(r#"fn:transform(map { "stylesheet-location": "/dict/xsl/none.xsl" })"#),
        "err:FOXT0002"
    );
    assert_eq!(
        code(
            r#"fn:transform(map { "stylesheet-location": "/dict/xsl/text.xsl",
                                  "package-name": "p" })"#
        ),
        "err:FOXT0002"
    );
    // An initial function needs its arguments.
    assert_eq!(
        code(
            r#"fn:transform(map { "stylesheet-location": "/dict/xsl/text.xsl",
                                  "initial-function": QName("", "f") })"#
        ),
        "err:FOXT0002"
    );
    // A property Urdr answers differently.
    assert_eq!(
        code(
            r#"fn:transform(map { "stylesheet-location": "/dict/xsl/text.xsl",
                 "initial-template": QName("", "t"),
                 "requested-properties": map {
                   QName("http://www.w3.org/1999/XSL/Transform", "supports-streaming"): false() } })"#
        ),
        "err:FOXT0001"
    );
    // Asking for a processor that supports streaming turns the
    // streamability analysis on: this rule reads two branches at once.
    assert_eq!(
        code(
            r#"fn:transform(map { "stylesheet-text": "<xsl:stylesheet version='3.0'
             xmlns:xsl='http://www.w3.org/1999/XSL/Transform'><xsl:mode streamable='yes'/>
             <xsl:template match='/'><out><xsl:value-of select='x/y + x/z'/></out></xsl:template>
             <xsl:template name='t'>ok</xsl:template></xsl:stylesheet>",
                 "initial-template": QName("", "t"),
                 "requested-properties": map {
                   QName("http://www.w3.org/1999/XSL/Transform", "supports-streaming"): true() } })"#
        ),
        "err:XTSE3430"
    );
    // A wrong stylesheet raises its own XSLT code.
    assert_eq!(
        code(
            r#"fn:transform(map { "stylesheet-text": "<xsl:stylesheet version='3.0'
             xmlns:xsl='http://www.w3.org/1999/XSL/Transform'><xsl:bogus/></xsl:stylesheet>" })"#
        ),
        "err:XTSE0010"
    );
    // Text has no base URI: a relative include needs stylesheet-base-uri.
    let include = r#"<xsl:stylesheet version='3.0'
             xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
             <xsl:include href='common.xsl'/></xsl:stylesheet>"#;
    assert_eq!(
        code(&format!(
            r#"fn:transform(map {{ "stylesheet-text": "{include}",
                 "source-node": doc("/dict/entries/e1.xml") }})"#
        )),
        "err:XTSE0165"
    );
    let out = query(
        &engine,
        "admin",
        &format!(
            r#"fn:transform(map {{ "stylesheet-text": "{include}",
                 "stylesheet-base-uri": "/dict/xsl/",
                 "source-node": doc("/dict/entries/e1.xml"),
                 "initial-template": QName("", "label") }})?output/string()"#
        ),
    )
    .unwrap();
    assert_eq!(out, vec!["water".to_owned()]);
    // A query can catch the failure.
    let out = query(
        &engine,
        "admin",
        r#"try { fn:transform(map { "stylesheet-location": "/dict/xsl/none.xsl" }) }
           catch err:FOXT0002 { "caught" }"#,
    )
    .unwrap();
    assert_eq!(out, vec!["caught".to_owned()]);
}

#[test]
fn initial_functions_parameters_and_post_processing() {
    let (_dir, engine) = engine();
    let out = query(
        &engine,
        "admin",
        r#"let $sheet := <xsl:stylesheet version="3.0"
               xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
               xmlns:f="urn:f">
             <xsl:function name="f:pair" visibility="public">
               <xsl:param name="a"/><xsl:param name="b"/>
               <xsl:sequence select="$a + $b"/>
             </xsl:function>
             <xsl:template name="main">
               <xsl:param name="p" select="'none'"/>
               <xsl:param name="t" tunnel="yes" select="'none'"/>
               <out><xsl:value-of select="$p, $t"/></out>
             </xsl:template>
           </xsl:stylesheet>
           return (
             fn:transform(map { "stylesheet-node": $sheet,
                                "initial-function": QName("urn:f", "pair"),
                                "function-params": [1, 2],
                                "delivery-format": "raw" })?output,
             fn:transform(map { "stylesheet-node": $sheet,
                                "initial-template": QName("", "main"),
                                "template-params": map { QName("", "p"): "given" },
                                "tunnel-params": map { QName("", "t"): "tunnelled" } })?output/out/string(),
             fn:transform(map { "stylesheet-node": $sheet,
                                "initial-template": QName("", "main"),
                                "delivery-format": "serialized",
                                "serialization-params": map { "omit-xml-declaration": true() },
                                "post-process": function($key, $value) {
                                  $key || "=" || starts-with($value, "<out") } })?output
           )"#,
    )
    .unwrap();
    assert_eq!(
        out,
        vec![
            "3".to_owned(),
            "given tunnelled".to_owned(),
            "output=true".to_owned(),
        ]
    );
}

/// With raw delivery the query gets the stylesheet's own items, function
/// items too. The stylesheet ran as a program of its own, whose run the
/// query keeps (decision `static-expressions-transform`): a function it
/// declares is called there, and not the query's function that happens
/// to stand in the same place. Until that decision only an inline
/// function that uses nothing of the stylesheet could be called, and
/// the others were `XPTY0004`.
#[test]
fn function_items_of_a_stylesheet() {
    let (_dir, engine) = engine();
    let call = |function: &str| {
        query(
            &engine,
            "admin",
            &format!(
                r#"declare function local:mine($x) {{ "mine" }};
                   let $sheet := <xsl:stylesheet version="3.0"
                       xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
                       xmlns:f="urn:f">
                     <xsl:function name="f:inc" visibility="public">
                       <xsl:param name="a"/>
                       <xsl:sequence select="$a + 1"/>
                     </xsl:function>
                     <xsl:function name="f:named" visibility="public">
                       <xsl:sequence select="f:inc#1"/>
                     </xsl:function>
                     <xsl:function name="f:calling" visibility="public">
                       <xsl:sequence select="function($x) {{{{ f:inc($x) }}}}"/>
                     </xsl:function>
                     <xsl:function name="f:inline" visibility="public">
                       <xsl:sequence select="function($x) {{{{ $x + 1 }}}}"/>
                     </xsl:function>
                   </xsl:stylesheet>
                   let $f := fn:transform(map {{ "stylesheet-node": $sheet,
                                                 "initial-function": QName("urn:f", "{function}"),
                                                 "function-params": [],
                                                 "delivery-format": "raw" }})?output
                   return (local:mine(0), $f(1))"#
            ),
        )
    };
    for function in ["named", "calling", "inline"] {
        assert_eq!(
            call(function).unwrap(),
            vec!["mine".to_owned(), "2".to_owned()],
            "{function}"
        );
    }
}

#[test]
fn reading_needs_read_on_the_stylesheet() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    a.create_user("u", PASSWORD).unwrap();
    a.create_role("r").unwrap();
    a.add_role("u", "r").unwrap();
    a.grant(
        "r",
        Grant::Collection {
            database: "dict".into(),
            collection: "entries".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let q = r#"fn:transform(map {
                 "stylesheet-location": "/dict/xsl/text.xsl",
                 "source-node": doc("/dict/entries/e1.xml"),
                 "delivery-format": "serialized" })?output"#;
    let e = query(&engine, "u", q).unwrap_err();
    assert_eq!(e.code.to_string(), "err:FOXT0002", "{e}");
    assert!(e.message.contains("PERM0001"), "{e}");
    a.grant(
        "r",
        Grant::Collection {
            database: "dict".into(),
            collection: "xsl".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    assert_eq!(
        query(&engine, "u", q).unwrap(),
        vec!["Entry: water".to_owned()]
    );
}

#[test]
fn the_query_timeout_stops_the_transformation() {
    let (_dir, engine) = engine();
    let r = QueryRequest {
        query: r#"fn:transform(map { "stylesheet-text": "<xsl:stylesheet version='3.0'
             xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>
             <xsl:template name='xsl:initial-template'>
               <xsl:value-of select='sum((1 to 100000000000) ! (. mod 7))'/>
             </xsl:template></xsl:stylesheet>" })"#
            .into(),
        timeout_ms: 200,
        ..QueryRequest::default()
    };
    let e = engine
        .session("admin")
        .execute(&r, &CancelToken::new())
        .map(|_| ())
        .unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:TIME0001", "{e}");
}

#[test]
fn a_kept_stylesheet_sees_changed_imports() {
    // fn:transform keeps compiled stylesheets too, and still reads the
    // imports on each call (decision `stylesheet-cache`).
    let (_dir, engine) = engine();
    let q = r#"fn:transform(map {
        "stylesheet-location": "/dict/xsl/pages.xsl",
        "source-node": doc("/dict/entries/e1.xml"),
        "base-output-uri": "urdr:/site/index.xml"
      })?("urdr:/site/pages/e1.html")//p/string()"#;
    for form in ["entry/form", "entry/sense"] {
        let common = COMMON.replace("entry/form", form);
        engine
            .session("admin")
            .store_document(
                "dict",
                "xsl/common.xsl",
                StoreMode::Upsert,
                common.into_bytes(),
            )
            .unwrap();
        let out = query(&engine, "admin", q).unwrap().join("|");
        let expected = if form == "entry/form" {
            "water"
        } else {
            "a clear liquid"
        };
        assert_eq!(out, expected);
    }
}

#[test]
fn use_package_finds_packages_in_the_packages_folder() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    a.create_collection("dict", "packages").unwrap();
    for (path, text) in [
        (
            "packages/labels.xsl",
            r#"<xsl:package name="urn:labels" package-version="1.0" version="3.0"
                 xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
               <xsl:template name="label" visibility="public">from a package</xsl:template>
             </xsl:package>"#,
        ),
        (
            "xsl/uses.xsl",
            r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                 <xsl:output method="text"/>
                 <xsl:use-package name="urn:labels"/>
                 <xsl:template name="xsl:initial-template"><xsl:call-template name="label"/></xsl:template>
               </xsl:stylesheet>"#,
        ),
    ] {
        a.store_document("dict", path, StoreMode::Upsert, text.as_bytes().to_vec())
            .unwrap();
    }
    let out = query(
        &engine,
        "admin",
        r#"fn:transform(map {
             "stylesheet-location": "/dict/xsl/uses.xsl",
             "initial-template": QName("http://www.w3.org/1999/XSL/Transform", "initial-template"),
             "delivery-format": "serialized"
           })?output"#,
    )
    .unwrap();
    assert_eq!(out, vec!["from a package".to_owned()]);
}

#[test]
fn a_package_runs_by_its_name() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    a.create_collection("dict", "packages").unwrap();
    for (path, version) in [("packages/one.xsl", "1.0.5"), ("packages/two.xsl", "2.0")] {
        let text = format!(
            r#"<xsl:package name="urn:labels" package-version="{version}" version="3.0"
                 xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
               <xsl:output method="text"/>
               <xsl:template name="label" visibility="public">version {version}</xsl:template>
               <xsl:template name="hidden">private</xsl:template>
             </xsl:package>"#
        );
        a.store_document("dict", path, StoreMode::Upsert, text.into_bytes())
            .unwrap();
    }
    // The database is the one `stylesheet-base-uri` names; the highest
    // version in the range runs, any version without a range.
    let run = |more: &str| {
        query(
            &engine,
            "admin",
            &format!(
                r#"fn:transform(map {{
                     "package-name": "urn:labels", "stylesheet-base-uri": "/dict/",
                     "delivery-format": "serialized"{more}
                   }})?output"#
            ),
        )
    };
    let label = r#", "initial-template": QName("", "label")"#;
    assert_eq!(run(label).unwrap(), vec!["version 2.0".to_owned()]);
    assert_eq!(
        run(&format!(r#"{label}, "package-version": "1.*""#)).unwrap(),
        vec!["version 1.0.5".to_owned()]
    );
    // No such version, no such package, and a query that names no
    // database.
    let code = |r: Result<Vec<String>, EngineError>| r.unwrap_err().code.to_string();
    assert_eq!(
        code(run(&format!(r#"{label}, "package-version": "3.*""#))),
        "err:FOXT0002"
    );
    assert_eq!(
        code(query(
            &engine,
            "admin",
            r#"fn:transform(map { "package-name": "urn:labels",
                 "initial-template": QName("", "label") })"#
        )),
        "err:FOXT0002"
    );
    assert_eq!(
        code(run(&format!(r#"{label}, "package-version": "one""#))),
        "err:FOXT0002"
    );
    // A template that is not public cannot start the transformation.
    assert_eq!(
        code(run(r#", "initial-template": QName("", "hidden")"#)),
        "err:XTDE0040"
    );
}

#[test]
fn a_raw_result_holds_the_copies_the_stylesheet_makes() {
    // `xsl:copy-of` makes new nodes; with `"delivery-format": "raw"` no
    // result tree copies them, so the stylesheet's own copy is what the
    // query gets, not a node of the stored document.
    let (_dir, engine) = engine();
    let out = query(
        &engine,
        "admin",
        r#"let $entry := doc("/dict/entries/e1.xml")
           let $result := fn:transform(map {
             "stylesheet-text": '<xsl:stylesheet version="3.0"
                 xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
               <xsl:template match="/"><xsl:copy-of select="entry/form"/></xsl:template>
             </xsl:stylesheet>',
             "source-node": $entry,
             "delivery-format": "raw"
           })?output
           return (string($result), exists($result/..), $result is $entry/entry/form)"#,
    )
    .unwrap();
    assert_eq!(out, ["water", "false", "false"]);
}

#[test]
fn a_query_calls_a_function_a_stylesheet_returned() {
    // Decision `static-expressions-transform`: the run behind a function
    // that comes back with raw delivery is kept while the query runs.
    let (_dir, engine) = engine();
    engine
        .session("admin")
        .store_document(
            "dict",
            "xsl/functions.xsl",
            StoreMode::Upsert,
            br#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
                    xmlns:f="f">
                  <xsl:variable name="limit" select="10"/>
                  <xsl:template name="get"><xsl:sequence select="f:below#1"/></xsl:template>
                  <xsl:function name="f:below">
                    <xsl:param name="n"/>
                    <xsl:sequence select="$n lt $limit"/>
                  </xsl:function>
                </xsl:stylesheet>"#
                .to_vec(),
        )
        .unwrap();
    let out = query(
        &engine,
        "admin",
        r#"let $below := fn:transform(map {
             "stylesheet-location": "/dict/xsl/functions.xsl",
             "initial-template": QName("", "get"),
             "delivery-format": "raw"
           })?output
           return ($below(1), $below(11))"#,
    )
    .unwrap();
    assert_eq!(out, vec!["true".to_owned(), "false".to_owned()]);
}
