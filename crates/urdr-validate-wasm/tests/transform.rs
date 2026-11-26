//! The browser's transformation gives what the server's `Transform`
//! gives (decision `offline-transform`): the same stylesheets, run over
//! the same source by the engine and by this crate, make the same
//! outputs, messages and error codes. The browser's conversation (run,
//! fetch what is needed, run again) is played as Studio plays it.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, ScramCredential, StoreMode, TransformRequest,
    Value,
};
use urdr_validate_wasm::transform::{
    TransformFailure, TransformReport, TransformRequest as Offline, transform,
};

const MAIN: &str = r#"<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:include href="parts/names.xsl"/>
  <xsl:param name="greeting" select="'Dear'"/>
  <xsl:output method="html" html-version="5"/>
  <xsl:template match="/letters">
    <xsl:message>letters: <xsl:value-of select="count(letter)"/></xsl:message>
    <html><body>
      <xsl:apply-templates select="letter"/>
      <p class="place"><xsl:value-of select="doc('places.xml')/places/place[1]"/></p>
    </body></html>
    <xsl:result-document href="count.txt" method="text">
      <xsl:value-of select="count(letter)"/>
    </xsl:result-document>
  </xsl:template>
</xsl:stylesheet>"#;

const NAMES: &str = r#"<xsl:stylesheet version="3.0"
    xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template match="letter">
    <p><xsl:value-of select="$greeting"/>, <xsl:value-of select="upper-case(to)"/></p>
  </xsl:template>
</xsl:stylesheet>"#;

const PLACES: &str = "<places><place>Bern</place><place>Göttingen</place></places>";

/// A document with whitespace between its elements.
const SPACED: &str = "<places>\n  <place>Bern</place>\n  <place>Basel</place>\n</places>";

const SOURCE: &str =
    "<letters><letter><to>Haller</to></letter><letter><to>Gessner</to></letter></letters>";

/// Where the browser finds the files: a project.
const PROJECT: &str = "project:/";

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = e.session("admin");
    a.create_database("d").unwrap();
    for c in ["xslt", "xslt/parts"] {
        a.create_collection("d", c).unwrap();
    }
    for (path, text) in [
        ("xslt/parts/names.xsl", NAMES),
        ("xslt/places.xml", PLACES),
        ("xslt/spaced.xml", SPACED),
    ] {
        a.store_document("d", path, StoreMode::Upsert, text.as_bytes().to_vec())
            .unwrap();
    }
    (dir, e)
}

fn project() -> HashMap<String, String> {
    [
        ("xslt/parts/names.xsl", NAMES),
        ("xslt/places.xml", PLACES),
        ("xslt/spaced.xml", SPACED),
    ]
    .iter()
    .map(|(p, t)| (format!("{PROJECT}{p}"), (*t).to_owned()))
    .collect()
}

/// Runs `stylesheet` in the browser's way: starting with no files and
/// giving what each run needs, as Studio does.
fn offline(
    stylesheet: &str,
    source: Option<&str>,
    parameters: &[(&str, &str)],
) -> (Result<TransformReport, TransformFailure>, usize) {
    let project = project();
    let mut request = Offline {
        stylesheet: stylesheet.to_owned(),
        base: format!("{PROJECT}xslt/main.xsl"),
        source: source.map(str::to_owned),
        source_base: format!("{PROJECT}letters/one.xml"),
        parameters: parameters
            .iter()
            .map(|(n, v)| ((*n).to_owned(), (*v).to_owned()))
            .collect(),
        now: Some((1_700_000_000_000.0, 60)),
        ..Offline::default()
    };
    for rounds in 1..10 {
        let result = transform(&request);
        let needed = match &result {
            Ok(_) => Vec::new(),
            Err(f) => f.needed.clone(),
        };
        let new: Vec<&String> = needed
            .iter()
            .filter(|u| !request.files.contains_key(*u) && project.contains_key(*u))
            .collect();
        if new.is_empty() {
            return (result, rounds);
        }
        for u in new {
            request.files.insert(u.clone(), project[u].clone());
        }
    }
    panic!("the run kept needing more");
}

fn server(
    e: &Engine,
    stylesheet: &str,
    source: Option<&str>,
    parameters: &[(&str, &str)],
) -> (
    Result<urdr_engine::TransformOutput, urdr_engine::EngineError>,
    Vec<String>,
) {
    let request = TransformRequest {
        stylesheet: DocumentRef {
            database: "d".into(),
            path: "xslt/main.xsl".into(),
        },
        stylesheet_text: Some(stylesheet.as_bytes().to_vec()),
        source: source.map(|_| DocumentRef {
            database: "d".into(),
            path: "letters/one.xml".into(),
        }),
        source_text: source.map(|s| s.as_bytes().to_vec()),
        parameters: parameters
            .iter()
            .map(|(n, v)| {
                (
                    String::new(),
                    (*n).to_owned(),
                    vec![Value::String((*v).to_owned())],
                )
            })
            .collect(),
        ..TransformRequest::default()
    };
    let mut messages = Vec::new();
    let out =
        e.session("admin")
            .transform_with_messages(&request, &CancelToken::new(), &mut messages);
    (out, messages)
}

#[test]
fn same_outputs_and_messages_as_the_server() {
    let (_dir, e) = engine();
    let (offline, rounds) = offline(MAIN, Some(SOURCE), &[("greeting", "Hello")]);
    let report = offline.unwrap();
    // One run to learn of the include, one for the document it reads.
    assert_eq!(rounds, 3);
    let (server, messages) = server(&e, MAIN, Some(SOURCE), &[("greeting", "Hello")]);
    let server = server.unwrap();
    let principal = &report.outputs[0];
    assert_eq!(
        principal.text,
        String::from_utf8(server.principal.data).unwrap()
    );
    assert!(
        principal.text.contains("<p>Hello, HALLER</p>"),
        "{}",
        principal.text
    );
    assert!(principal.text.contains("Bern"));
    assert_eq!(principal.method, server.principal.method);
    assert_eq!(principal.media_type, server.principal.media_type);
    assert_eq!(report.outputs.len(), 1 + server.result_documents.len());
    assert_eq!(report.outputs[1].href, server.result_documents[0].href);
    assert_eq!(report.outputs[1].text, "2");
    assert_eq!(report.messages, messages);
    assert_eq!(report.messages, ["letters: 2"]);
}

#[test]
fn same_errors_as_the_server() {
    let (_dir, e) = engine();
    for stylesheet in [
        // A static error.
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"><xsl:bogus/></xsl:stylesheet>"#,
        // A dynamic one.
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"><xsl:template match="/"><xsl:sequence select="1 div 0"/></xsl:template></xsl:stylesheet>"#,
        // A module nowhere to be found.
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"><xsl:include href="missing.xsl"/></xsl:stylesheet>"#,
    ] {
        let (offline, _) = offline(stylesheet, Some(SOURCE), &[]);
        let failure = offline.unwrap_err();
        let (server, _) = server(&e, stylesheet, Some(SOURCE), &[]);
        let server = server.unwrap_err();
        assert_eq!(failure.code, server.code.local_name, "{stylesheet}");
    }
}

#[test]
fn a_named_template_without_source_and_the_clock() {
    let stylesheet = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
      <xsl:output method="text"/>
      <xsl:template name="xsl:initial-template"><xsl:value-of select="year-from-dateTime(current-dateTime())"/></xsl:template>
    </xsl:stylesheet>"#;
    let (report, _) = offline(stylesheet, None, &[]);
    assert_eq!(report.unwrap().outputs[0].text, "2023");
}

#[test]
fn a_source_that_is_not_well_formed() {
    let (report, _) = offline(MAIN, Some("<letters>"), &[]);
    assert_eq!(report.unwrap_err().code, "DOC0001");
}

#[test]
fn documents_read_follow_strip_space_as_on_the_server() {
    // Decision `strip-space-read-documents`.
    let (_dir, e) = engine();
    for (declaration, nodes) in [(r#"<xsl:strip-space elements="places"/>"#, "2"), ("", "5")] {
        let stylesheet = format!(
            r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
                 {declaration}
                 <xsl:output method="text"/>
                 <xsl:template match="/">
                   <xsl:value-of select="count(doc('spaced.xml')/places/node())"/>
                 </xsl:template>
               </xsl:stylesheet>"#
        );
        let (offline, _) = offline(&stylesheet, Some(SOURCE), &[]);
        let (server, _) = server(&e, &stylesheet, Some(SOURCE), &[]);
        let offline = offline.unwrap().outputs.remove(0).text;
        assert_eq!(offline, nodes, "{declaration}");
        assert_eq!(
            offline,
            String::from_utf8(server.unwrap().principal.data).unwrap()
        );
    }
}

#[test]
fn a_source_without_an_address_has_the_stylesheets_as_on_the_server() {
    // Decision `sent-source-base-uri`.
    let (_dir, e) = engine();
    let stylesheet = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
             <xsl:output method="text"/>
             <!-- Named, so that the server reads it for the run. -->
             <xsl:variable name="read" select="doc('places.xml')"/>
             <xsl:template match="/">
               <xsl:value-of select="count(document(link/@href)/places/place intersect $read//place),
                                     substring-after(base-uri(link), ':/'),
                                     '[' || document-uri(/) || ']'"/>
             </xsl:template>
           </xsl:stylesheet>"#;
    let source = r#"<link href="places.xml"/>"#;
    let offline = transform(&Offline {
        stylesheet: stylesheet.to_owned(),
        base: format!("{PROJECT}xslt/main.xsl"),
        source: Some(source.to_owned()),
        files: project(),
        ..Offline::default()
    })
    .unwrap()
    .outputs
    .remove(0)
    .text;
    assert_eq!(offline, "2 xslt/main.xsl []");
    let server = e
        .session("admin")
        .transform(
            &TransformRequest {
                stylesheet: DocumentRef {
                    database: "d".into(),
                    path: "xslt/main.xsl".into(),
                },
                stylesheet_text: Some(stylesheet.as_bytes().to_vec()),
                source_text: Some(source.as_bytes().to_vec()),
                ..TransformRequest::default()
            },
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(
        String::from_utf8(server.principal.data).unwrap(),
        "2 d/xslt/main.xsl []"
    );
}
