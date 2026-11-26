//! Running XSLT stylesheets over stored documents (work package X-03,
//! decision `transform-request`).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, Grant, Privilege,
    ScramCredential, StoreMode, TransformOutput, TransformRequest, Value,
};

const PASSWORD: &str = "a long enough password";

const ENTRY: &str = r#"<entry id="e1">
  <form>water</form>
  <sense>a clear liquid</sense>
</entry>"#;

const TO_HTML: &str = r#"<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="html" html-version="5" omit-xml-declaration="yes"/>
  <xsl:param name="title" select="'Entry'"/>
  <xsl:template match="entry">
    <section id="{@id}"><h1><xsl:value-of select="$title"/>: <xsl:value-of select="form"/></h1>
      <p><xsl:value-of select="sense"/></p></section>
  </xsl:template>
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
    store(&engine, "entries/e1.xml", ENTRY);
    store(&engine, "xsl/html.xsl", TO_HTML);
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

fn request(stylesheet: &str, source: Option<&str>) -> TransformRequest {
    TransformRequest {
        stylesheet: doc(stylesheet),
        source: source.map(doc),
        ..TransformRequest::default()
    }
}

fn run(engine: &Engine, user: &str, r: &TransformRequest) -> Result<TransformOutput, EngineError> {
    engine.session(user).transform(r, &CancelToken::new())
}

fn text(out: &TransformOutput) -> String {
    String::from_utf8(out.principal.data.clone()).unwrap()
}

#[test]
fn a_stored_stylesheet_renders_a_stored_entry() {
    let (_dir, engine) = engine();
    let out = run(
        &engine,
        "admin",
        &request("xsl/html.xsl", Some("entries/e1.xml")),
    )
    .unwrap();
    assert_eq!(out.principal.method, "html");
    assert_eq!(out.principal.media_type, "text/html");
    assert!(out.result_documents.is_empty());
    let html = text(&out);
    assert!(html.contains(r#"<section id="e1">"#), "{html}");
    assert!(html.contains("<h1>Entry: water</h1>"), "{html}");
    assert!(html.contains("<p>a clear liquid</p>"), "{html}");
}

#[test]
fn parameters_reach_the_stylesheet() {
    let (_dir, engine) = engine();
    let mut r = request("xsl/html.xsl", Some("entries/e1.xml"));
    r.parameters = vec![(
        String::new(),
        "title".into(),
        vec![Value::String("Headword".into())],
    )];
    let html = text(&run(&engine, "admin", &r).unwrap());
    assert!(html.contains("<h1>Headword: water</h1>"), "{html}");
}

#[test]
fn a_sent_stylesheet_and_source_need_nothing_stored() {
    let (_dir, engine) = engine();
    let r = TransformRequest {
        stylesheet: doc("xsl/draft.xsl"),
        stylesheet_text: Some(
            br#"<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                  <xsl:output method="text"/>
                  <xsl:template match="/"><xsl:value-of select="count(//form)"/></xsl:template>
                </xsl:stylesheet>"#
                .to_vec(),
        ),
        source_text: Some(b"<r><form/><form/><form/></r>".to_vec()),
        ..TransformRequest::default()
    };
    let out = run(&engine, "admin", &r).unwrap();
    assert_eq!(out.principal.method, "text");
    assert_eq!(text(&out), "3");
}

#[test]
fn imports_and_documents_resolve_in_the_database() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/common.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:template name="label"><xsl:param name="code"/>
               <xsl:value-of select="doc('../lookup/labels.xml')//label[@code = $code]"/>
             </xsl:template>
           </xsl:stylesheet>"#,
    );
    store(
        &engine,
        "lookup/labels.xml",
        r#"<labels><label code="n">noun</label></labels>"#,
    );
    store(
        &engine,
        "xsl/main.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:import href="common.xsl"/>
             <xsl:output method="text"/>
             <xsl:template match="/">
               <xsl:call-template name="label"><xsl:with-param name="code" select="'n'"/></xsl:call-template>
               <xsl:text>/</xsl:text>
               <xsl:value-of select="count(doc('/dict/entries/e1.xml')//sense)"/>
             </xsl:template>
           </xsl:stylesheet>"#,
    );
    let out = run(
        &engine,
        "admin",
        &request("xsl/main.xsl", Some("entries/e1.xml")),
    )
    .unwrap();
    assert_eq!(text(&out).trim(), "noun/1");
}

#[test]
fn result_documents_come_back_with_the_result() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/split.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:template match="/">
               <index><xsl:value-of select="entry/@id"/></index>
               <xsl:result-document href="entries/{entry/@id}.html" method="html">
                 <p><xsl:value-of select="entry/form"/></p>
               </xsl:result-document>
             </xsl:template>
           </xsl:stylesheet>"#,
    );
    let out = run(
        &engine,
        "admin",
        &request("xsl/split.xsl", Some("entries/e1.xml")),
    )
    .unwrap();
    assert_eq!(out.principal.method, "xml");
    assert!(text(&out).contains("<index>e1</index>"), "{}", text(&out));
    assert_eq!(out.result_documents.len(), 1);
    let page = &out.result_documents[0];
    assert_eq!(page.href, "entries/e1.html");
    assert_eq!(page.method, "html");
    assert_eq!(String::from_utf8_lossy(&page.data).trim(), "<p>water</p>");
    // Nothing was stored.
    assert!(
        engine
            .session("admin")
            .list("dict", "entries")
            .unwrap()
            .iter()
            .all(|r| r.name != "e1.html")
    );
}

#[test]
fn whitespace_stripping_applies_to_stored_sources() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/count.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:strip-space elements="*"/>
             <xsl:output method="text"/>
             <xsl:template match="/"><xsl:value-of select="count(entry/node())"/></xsl:template>
           </xsl:stylesheet>"#,
    );
    let out = run(
        &engine,
        "admin",
        &request("xsl/count.xsl", Some("entries/e1.xml")),
    )
    .unwrap();
    assert_eq!(text(&out), "2");
}

/// A stylesheet that counts the children of the stored entry as it
/// reads it in each way, and says whether one URI names one node.
fn reads_the_entry(declarations: &str) -> String {
    format!(
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             {declarations}
             <xsl:output method="text"/>
             <xsl:template name="read" match="/">
               <xsl:value-of select="count(doc('/dict/entries/e1.xml')/entry/node()),
                                     count(document('../entries/e1.xml')/entry/node()),
                                     count(collection('/dict/entries')/entry/node()),
                                     doc('/dict/entries/e1.xml') is collection('/dict/entries')"/>
             </xsl:template>
           </xsl:stylesheet>"#
    )
}

#[test]
fn whitespace_stripping_applies_to_the_documents_a_stylesheet_reads() {
    // Decision `strip-space-read-documents`: `xsl:strip-space` holds for
    // every document the stylesheet reads, not only for the source.
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/strips.xsl",
        &reads_the_entry(r#"<xsl:strip-space elements="*"/>"#),
    );
    store(&engine, "xsl/keeps.xsl", &reads_the_entry(""));
    store(
        &engine,
        "xsl/streams.xsl",
        &reads_the_entry(r#"<xsl:strip-space elements="entry"/><xsl:mode streamable="yes"/>"#),
    );
    let read = |stylesheet: &str, source: Option<&str>| {
        let mut r = request(stylesheet, source);
        if source.is_none() {
            r.initial_template = Some("read".into());
        }
        text(&run(&engine, "admin", &r).unwrap())
    };
    assert_eq!(read("xsl/strips.xsl", None), "2 2 2 true");
    assert_eq!(read("xsl/strips.xsl", Some("entries/e1.xml")), "2 2 2 true");
    // Without the declaration, stored documents are read as they are.
    assert_eq!(read("xsl/keeps.xsl", None), "5 5 5 true");
    // A streamed source changes nothing for the documents read beside it.
    assert_eq!(
        read("xsl/streams.xsl", Some("entries/e1.xml")),
        "2 2 2 true"
    );
}

#[test]
fn a_used_package_strips_the_documents_it_reads_by_its_own_rules() {
    let (_dir, engine) = engine();
    engine
        .session("admin")
        .create_collection("dict", "packages")
        .unwrap();
    store(
        &engine,
        "packages/reader.xsl",
        r#"<xsl:package name="http://example.org/reader" package-version="1.0" version="3.0"
             xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns:r="http://example.org/reader">
           <xsl:strip-space elements="*"/>
           <xsl:function name="r:children" visibility="public">
             <xsl:sequence select="count(doc('/dict/entries/e1.xml')/entry/node())"/>
           </xsl:function>
         </xsl:package>"#,
    );
    store(
        &engine,
        "xsl/uses-reader.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
             xmlns:r="http://example.org/reader">
           <xsl:output method="text"/>
           <xsl:use-package name="http://example.org/reader"/>
           <xsl:template name="xsl:initial-template">
             <xsl:value-of select="r:children(), count(doc('/dict/entries/e1.xml')/entry/node())"/>
           </xsl:template>
         </xsl:stylesheet>"#,
    );
    let out = run(&engine, "admin", &request("xsl/uses-reader.xsl", None)).unwrap();
    assert_eq!(text(&out), "2 5");
}

#[test]
fn an_initial_template_runs_without_a_source() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/hello.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:output method="text"/>
             <xsl:template name="hello">hello</xsl:template>
           </xsl:stylesheet>"#,
    );
    let mut r = request("xsl/hello.xsl", None);
    r.initial_template = Some("hello".into());
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()), "hello");
}

#[test]
fn errors_carry_xslt_codes() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/bad.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:template match="/"><xsl:frobnicate/></xsl:template>
           </xsl:stylesheet>"#,
    );
    let e = run(
        &engine,
        "admin",
        &request("xsl/bad.xsl", Some("entries/e1.xml")),
    )
    .unwrap_err();
    assert_eq!(e.code.to_string(), "err:XTSE0010", "{e}");
    assert!(e.message.contains("urdr:/dict/xsl/bad.xsl"), "{e}");

    store(
        &engine,
        "xsl/param.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:param name="p" required="yes"/>
             <xsl:template match="/"/>
           </xsl:stylesheet>"#,
    );
    let e = run(
        &engine,
        "admin",
        &request("xsl/param.xsl", Some("entries/e1.xml")),
    )
    .unwrap_err();
    assert_eq!(e.code.to_string(), "err:XTDE0050", "{e}");

    let e = run(
        &engine,
        "admin",
        &request("xsl/missing.xsl", Some("entries/e1.xml")),
    )
    .unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:RES0001", "{e}");

    let mut r = request("xsl/html.xsl", None);
    r.source_text = Some(b"<open>".to_vec());
    let e = run(&engine, "admin", &r).unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:DOC0001", "{e}");
}

#[test]
fn reading_needs_read_on_stylesheet_and_source() {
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
    let r = request("xsl/html.xsl", Some("entries/e1.xml"));
    let e = run(&engine, "u", &r).unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:PERM0001", "{e}");
    a.grant(
        "r",
        Grant::Collection {
            database: "dict".into(),
            collection: "xsl".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    assert!(run(&engine, "u", &r).is_ok());
}

#[test]
fn a_timeout_stops_a_runaway_stylesheet() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/loop.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:output method="text"/>
             <xsl:template match="/"><xsl:value-of select="sum((1 to 100000000000) ! (. mod 7))"/></xsl:template>
           </xsl:stylesheet>"#,
    );
    let mut r = request("xsl/loop.xsl", Some("entries/e1.xml"));
    r.timeout_ms = 200;
    let e = run(&engine, "admin", &r).unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:TIME0001", "{e}");
}

/// A stylesheet that imports `xsl/common.xsl` and prints its `label`.
const IMPORTER: &str = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
     <xsl:import href="common.xsl"/>
     <xsl:output method="text"/>
     <xsl:template name="xsl:initial-template"><xsl:call-template name="label"/></xsl:template>
   </xsl:stylesheet>"#;

fn common(label: &str) -> String {
    format!(
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:template name="label">{label}</xsl:template>
           </xsl:stylesheet>"#
    )
}

#[test]
fn a_kept_stylesheet_sees_changed_modules() {
    // The compiled stylesheet is kept between runs, but a changed import
    // is read and compiled again (decision `stylesheet-cache`).
    let (_dir, engine) = engine();
    store(&engine, "xsl/common.xsl", &common("one"));
    store(&engine, "xsl/main.xsl", IMPORTER);
    let r = request("xsl/main.xsl", None);
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()).trim(), "one");
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()).trim(), "one");
    store(&engine, "xsl/common.xsl", &common("two"));
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()).trim(), "two");
    // The principal module too.
    store(
        &engine,
        "xsl/main.xsl",
        &IMPORTER.replace("method=\"text\"", "method=\"xml\""),
    );
    let out = run(&engine, "admin", &r).unwrap();
    assert_eq!(out.principal.method, "xml");
}

#[test]
fn a_kept_stylesheet_still_needs_read_on_its_modules() {
    // Admin's run keeps the compiled stylesheet; a user who may read the
    // principal module but not its import still cannot run it.
    let (_dir, engine) = engine();
    store(&engine, "xsl/common.xsl", &common("one"));
    store(
        &engine,
        "lookup/main.xsl",
        &IMPORTER.replace("common.xsl", "../xsl/common.xsl"),
    );
    let r = request("lookup/main.xsl", None);
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()).trim(), "one");
    let a = engine.session("admin");
    a.create_user("u", PASSWORD).unwrap();
    a.create_role("r").unwrap();
    a.add_role("u", "r").unwrap();
    a.grant(
        "r",
        Grant::Collection {
            database: "dict".into(),
            collection: "lookup".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let e = run(&engine, "u", &r).unwrap_err();
    assert!(e.to_string().contains("PERM0001"), "{e}");
}

const MESSAGES: &str = r#"<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:param name="stop" select="false()"/>
  <xsl:template name="xsl:initial-template">
    <xsl:message>starting</xsl:message>
    <xsl:message><checked n="{1 + 1}"/></xsl:message>
    <xsl:assert test="1 = 2">one is not two</xsl:assert>
    <xsl:message terminate="{if ($stop) then 'yes' else 'no'}" error-code="Q{{urn:x}}STOP">stopping</xsl:message>
    <done/>
  </xsl:template>
</xsl:stylesheet>"#;

fn run_messages(
    engine: &Engine,
    r: &TransformRequest,
) -> (Result<TransformOutput, EngineError>, Vec<String>) {
    let mut messages = Vec::new();
    let result =
        engine
            .session("admin")
            .transform_with_messages(r, &CancelToken::new(), &mut messages);
    (result, messages)
}

#[test]
fn messages_come_back_in_order_and_assertions_are_off_by_default() {
    let (_dir, engine) = engine();
    store(&engine, "xsl/messages.xsl", MESSAGES);
    let r = request("xsl/messages.xsl", None);
    let (result, messages) = run_messages(&engine, &r);
    assert!(text(&result.unwrap()).contains("<done/>"));
    assert_eq!(messages, ["starting", r#"<checked n="2"/>"#, "stopping"]);
}

#[test]
fn a_terminating_message_comes_back_with_the_error() {
    let (_dir, engine) = engine();
    store(&engine, "xsl/messages.xsl", MESSAGES);
    let mut r = request("xsl/messages.xsl", None);
    r.parameters = vec![(String::new(), "stop".into(), vec![Value::Boolean(true)])];
    let (result, messages) = run_messages(&engine, &r);
    let e = result.unwrap_err();
    assert!(e.to_string().contains("STOP"), "{e}");
    assert_eq!(messages.last().map(String::as_str), Some("stopping"));
}

#[test]
fn assertions_are_checked_when_asked() {
    let (_dir, engine) = engine();
    store(&engine, "xsl/messages.xsl", MESSAGES);
    let mut r = request("xsl/messages.xsl", None);
    r.assertions = true;
    let (result, messages) = run_messages(&engine, &r);
    let e = result.unwrap_err();
    assert!(e.to_string().contains("XTMM9001"), "{e}");
    assert_eq!(
        messages,
        ["starting", r#"<checked n="2"/>"#, "one is not two"]
    );
}

#[test]
fn mode_warnings_come_back_as_messages_in_order() {
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/warnings.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
          <xsl:mode name="m" warning-on-no-match="yes"/>
          <xsl:template name="xsl:initial-template">
            <xsl:message>before</xsl:message>
            <xsl:variable name="e"><e/></xsl:variable>
            <xsl:apply-templates select="$e" mode="m"/>
            <xsl:message>after</xsl:message>
          </xsl:template>
        </xsl:stylesheet>"#,
    );
    let r = request("xsl/warnings.xsl", None);
    let (result, messages) = run_messages(&engine, &r);
    result.unwrap();
    assert_eq!(messages.len(), 4, "{messages:?}");
    assert_eq!(messages[0], "before");
    assert!(messages[1].starts_with("warning: no template rule matches"));
    assert_eq!(messages[3], "after");
}

fn labels_package(version: &str, label: &str) -> String {
    format!(
        r#"<xsl:package name="http://example.org/labels" package-version="{version}" version="3.0"
             xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
           <xsl:template name="label" visibility="public">{label}</xsl:template>
         </xsl:package>"#
    )
}

const USES_LABELS: &str = r#"<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="text"/>
  <xsl:use-package name="http://example.org/labels" package-version="1.*"/>
  <xsl:template name="xsl:initial-template"><xsl:call-template name="label"/></xsl:template>
</xsl:stylesheet>"#;

#[test]
fn use_package_finds_packages_in_the_packages_folder() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    a.create_collection("dict", "packages").unwrap();
    a.create_collection("dict", "packages/old").unwrap();
    store(
        &engine,
        "packages/labels.xsl",
        &labels_package("1.2", "one-two"),
    );
    store(
        &engine,
        "packages/old/labels.xsl",
        &labels_package("1.0", "one"),
    );
    store(&engine, "packages/next.xsl", &labels_package("2.0", "two"));
    store(&engine, "packages/notes.xml", "<notes/>");
    store(&engine, "xsl/uses.xsl", USES_LABELS);
    let r = request("xsl/uses.xsl", None);
    // The highest version in the range.
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()), "one-two");

    // A changed package is noticed by the kept stylesheet.
    store(
        &engine,
        "packages/labels.xsl",
        &labels_package("1.2", "changed"),
    );
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()), "changed");

    // A package the user may not read is not found.
    a.create_user("u", PASSWORD).unwrap();
    a.create_role("r").unwrap();
    a.add_role("u", "r").unwrap();
    for collection in ["xsl", "packages/old"] {
        a.grant(
            "r",
            Grant::Collection {
                database: "dict".into(),
                collection: collection.into(),
                privilege: Privilege::Read,
            },
        )
        .unwrap();
    }
    assert_eq!(text(&run(&engine, "u", &r).unwrap()), "one");

    // Without a package in the range, the compile fails.
    a.delete_document("dict", "packages/old/labels.xsl")
        .unwrap();
    let e = run(&engine, "u", &r).unwrap_err();
    assert!(e.to_string().contains("XTSE3000"), "{e}");
}

#[test]
fn a_database_without_a_packages_folder_has_no_packages() {
    let (_dir, engine) = engine();
    store(&engine, "xsl/uses.xsl", USES_LABELS);
    let e = run(&engine, "admin", &request("xsl/uses.xsl", None)).unwrap_err();
    assert!(e.to_string().contains("XTSE3000"), "{e}");
}

#[test]
fn a_sent_stylesheet_without_a_place_reads_stored_documents() {
    // No database and no path: the base URI is `urdr:/`, so
    // `/database/path` still names a stored document.
    let (_dir, engine) = engine();
    let r = TransformRequest {
        stylesheet_text: Some(
            br#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                  <xsl:output method="text"/>
                  <xsl:template name="xsl:initial-template">
                    <xsl:value-of select="doc('/dict/entries/e1.xml')//form"/>
                  </xsl:template>
                </xsl:stylesheet>"#
                .to_vec(),
        ),
        ..TransformRequest::default()
    };
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()), "water");
}

#[test]
fn a_stylesheet_stored_in_latin_1_keeps_its_accents() {
    // Read back as UTF-8, its declaration must not still say ISO-8859-1.
    let (_dir, engine) = engine();
    let mut latin = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>\n".to_vec();
    latin.extend_from_slice(
        b"<xsl:stylesheet version=\"3.0\" xmlns:xsl=\"http://www.w3.org/1999/XSL/Transform\">\
          <xsl:output method=\"text\"/>\
          <xsl:template name=\"xsl:initial-template\">caf\xe9</xsl:template>\
          </xsl:stylesheet>",
    );
    engine
        .session("admin")
        .store_document("dict", "xsl/latin.xsl", StoreMode::Upsert, latin)
        .unwrap();
    let stored = engine
        .session("admin")
        .retrieve_document("dict", "xsl/latin.xsl")
        .unwrap();
    assert!(stored.starts_with(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    let out = run(&engine, "admin", &request("xsl/latin.xsl", None)).unwrap();
    assert_eq!(text(&out), "café");
}

#[test]
fn a_source_sent_without_a_place_has_the_stylesheets_base_uri() {
    // Decision `sent-source-base-uri`: `document()` resolves a relative
    // reference a node holds against the node's base URI. A source that
    // is sent and names no place has the stylesheet's, and no document
    // URI.
    let (_dir, engine) = engine();
    let links = |declarations: &str| {
        format!(
            r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                 {declarations}
                 <xsl:output method="text"/>
                 <!-- Named, so that the server reads them for the run. -->
                 <xsl:variable name="read" select="doc('/dict/entries/e1.xml'), doc('/dict/lookup/e1.xml')"/>
                 <xsl:template match="/">
                   <xsl:value-of select="exists(document(link/@href)/entry intersect $read/entry), base-uri(link),
                                         '[' || document-uri(/) || ']'"/>
                 </xsl:template>
               </xsl:stylesheet>"#
        )
    };
    store(&engine, "xsl/links.xsl", &links(""));
    store(
        &engine,
        "xsl/streams.xsl",
        &links(r#"<xsl:mode streamable="yes"/>"#),
    );
    store(&engine, "lookup/e1.xml", "<entry/>");
    for stylesheet in ["xsl/links.xsl", "xsl/streams.xsl"] {
        // No place: the reference resolves from the stylesheet.
        let mut r = request(stylesheet, None);
        r.source_text = Some(br#"<link href="../entries/e1.xml"/>"#.to_vec());
        assert_eq!(
            text(&run(&engine, "admin", &r).unwrap()),
            format!("true urdr:/dict/{stylesheet} []"),
            "{stylesheet}"
        );
        // A place of its own: from there, and that is its document URI.
        let mut r = request(stylesheet, Some("lookup/unsaved.xml"));
        r.source_text = Some(br#"<link href="e1.xml"/>"#.to_vec());
        assert_eq!(
            text(&run(&engine, "admin", &r).unwrap()),
            "true urdr:/dict/lookup/unsaved.xml [urdr:/dict/lookup/unsaved.xml]",
            "{stylesheet}"
        );
    }
    // A node without a base URI has nothing to resolve against.
    store(
        &engine,
        "xsl/parentless.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:variable name="t" as="text()"><xsl:value-of select="'../entries/e1.xml'"/></xsl:variable>
             <xsl:template match="/"><xsl:copy-of select="document($t), doc('/dict/entries/e1.xml')"/></xsl:template>
           </xsl:stylesheet>"#,
    );
    let e = run(
        &engine,
        "admin",
        &request("xsl/parentless.xsl", Some("entries/e1.xml")),
    )
    .unwrap_err();
    assert!(e.to_string().contains("XTDE1162"), "{e}");
}

#[test]
fn a_static_expression_runs_a_stored_stylesheet() {
    // Decision `static-expressions-transform`: `fn:transform` in a
    // `use-when` or a static variable runs for the same user. A
    // stylesheet that did so is compiled again on the next run, since
    // the kept form would not notice a change of the stylesheet it ran.
    let (_dir, engine) = engine();
    let answer = |n: u32| {
        format!(
            r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                 <xsl:template name="n"><xsl:sequence select="{n}"/></xsl:template>
               </xsl:stylesheet>"#
        )
    };
    store(&engine, "xsl/answer.xsl", &answer(42));
    store(
        &engine,
        "xsl/asks.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:output method="text"/>
             <xsl:variable name="n" static="yes" select="transform(map {
                 'stylesheet-location': 'answer.xsl', 'initial-template': QName('', 'n'),
                 'delivery-format': 'raw' })?output"/>
             <xsl:template name="main">
               <xsl:text use-when="$n = 42">forty-two</xsl:text>
               <xsl:text use-when="$n != 42">something else</xsl:text>
             </xsl:template>
           </xsl:stylesheet>"#,
    );
    let mut r = request("xsl/asks.xsl", None);
    r.initial_template = Some("main".into());
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()), "forty-two");
    store(&engine, "xsl/answer.xsl", &answer(7));
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()), "something else");
}

#[test]
fn a_stored_stylesheet_calls_a_function_of_another() {
    // Decision `static-expressions-transform`: a static expression can
    // call a function that a transformation with raw delivery returned
    // to an earlier one.
    let (_dir, engine) = engine();
    store(
        &engine,
        "xsl/functions.xsl",
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
               xmlns:f="f">
             <xsl:variable name="limit" select="10"/>
             <xsl:template name="get"><xsl:sequence select="f:below#1"/></xsl:template>
             <xsl:function name="f:below">
               <xsl:param name="n"/>
               <xsl:sequence select="$n lt $limit"/>
             </xsl:function>
           </xsl:stylesheet>"#,
    );
    const GET: &str = "transform(map { 'stylesheet-location': 'functions.xsl', \
        'initial-template': QName('', 'get'), 'delivery-format': 'raw' })?output";
    store(
        &engine,
        "xsl/calls.xsl",
        &format!(
            r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                 <xsl:output method="text"/>
                 <xsl:variable name="below" static="yes" select="{GET}"/>
                 <xsl:template name="main">
                   <xsl:text use-when="$below(4)">below, </xsl:text>
                   <xsl:text use-when="$below(40)">wrong, </xsl:text>
                   <xsl:text>done</xsl:text>
                 </xsl:template>
               </xsl:stylesheet>"#
        ),
    );
    let mut r = request("xsl/calls.xsl", None);
    r.initial_template = Some("main".into());
    assert_eq!(text(&run(&engine, "admin", &r).unwrap()), "below, done");
}
