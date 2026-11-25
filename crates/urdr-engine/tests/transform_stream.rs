//! Streamed transformations of stored documents (work package X-05,
//! decision `xslt-streaming-executor`): a source that a streamable mode
//! starts on is read a few chunks at a time and gives what the run on
//! the whole document gives.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, DocumentRef, Engine, EngineError, Grant, Privilege,
    ScramCredential, StoreMode, TransformOutput, TransformRequest,
};

const PASSWORD: &str = "a long enough password";

/// A stylesheet that copies the document but renames `b:e` elements and
/// drops the `skip` ones; streamable or not.
fn stylesheet(streamable: bool) -> String {
    format!(
        r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
    xmlns:b="urn:b" expand-text="yes">
  <xsl:mode streamable="{}" on-no-match="shallow-copy"/>
  <xsl:param name="tag" select="'item'"/>
  <xsl:template match="b:e[@n mod 100 = 0]">
    <xsl:element name="{{$tag}}"><xsl:attribute name="n" select="@n"/>{{string(.)}}</xsl:element>
  </xsl:template>
  <xsl:template match="skip"/>
  <xsl:template match="last"><xsl:message>last: {{.}}</xsl:message><xsl:copy-of select="."/></xsl:template>
</xsl:stylesheet>"#,
        if streamable { "yes" } else { "no" }
    )
}

/// A document of `n` records over many chunks, with namespaces,
/// comments, processing instructions and text that needs escaping.
fn document(n: usize) -> String {
    let mut xml = String::from(r#"<?xml version="1.0"?><!--start--><r xmlns:b="urn:b" a="1">"#);
    for i in 0..n {
        xml.push_str(&format!(
            r#"<b:e n="{i}" t="&quot;{i}&quot;">text {i} &amp; &lt;more&gt;<i>{i}</i></b:e><skip>{i}</skip><?p {i}?>"#
        ));
    }
    xml.push_str("<last>done</last></r><!--end-->");
    xml
}

fn engine() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access)).unwrap();
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    for c in ["src", "xsl"] {
        a.create_collection("d", c).unwrap();
    }
    for (path, text) in [
        ("src/big.xml", document(3_000)),
        ("xsl/stream.xsl", stylesheet(true)),
        ("xsl/whole.xsl", stylesheet(false)),
    ] {
        a.store_document("d", path, StoreMode::Upsert, text.into_bytes())
            .unwrap();
    }
    (dir, engine)
}

fn doc(path: &str) -> DocumentRef {
    DocumentRef {
        database: "d".into(),
        path: path.into(),
    }
}

fn run(
    engine: &Engine,
    user: &str,
    r: &TransformRequest,
) -> Result<(TransformOutput, Vec<String>), EngineError> {
    let mut messages = Vec::new();
    let out =
        engine
            .session(user)
            .transform_with_messages(r, &CancelToken::new(), &mut messages)?;
    Ok((out, messages))
}

fn request(stylesheet: &str) -> TransformRequest {
    TransformRequest {
        stylesheet: doc(stylesheet),
        source: Some(doc("src/big.xml")),
        parameters: vec![(
            String::new(),
            "tag".into(),
            vec![urdr_engine::Value::String("hit".into())],
        )],
        ..TransformRequest::default()
    }
}

#[test]
fn a_streamed_stored_document_gives_the_whole_run_result() {
    let (_dir, engine) = engine();
    let (streamed, streamed_messages) = run(&engine, "admin", &request("xsl/stream.xsl")).unwrap();
    let (whole, whole_messages) = run(&engine, "admin", &request("xsl/whole.xsl")).unwrap();
    let text = String::from_utf8(streamed.principal.data.clone()).unwrap();
    assert_eq!(text, String::from_utf8(whole.principal.data).unwrap());
    assert!(
        text.contains(r#"<hit n="2900">text 2900 &amp; &lt;more&gt;2900</hit>"#),
        "{}",
        &text[..300]
    );
    assert!(!text.contains("<skip>"));
    assert_eq!(streamed_messages, whole_messages);
    assert_eq!(streamed_messages, ["last: done"]);
    assert_eq!(streamed.principal.media_type, "application/xml");
}

#[test]
fn a_sent_source_streams_too() {
    let (_dir, engine) = engine();
    let mut r = request("xsl/stream.xsl");
    r.source_text = Some(document(200).into_bytes());
    let (streamed, _) = run(&engine, "admin", &r).unwrap();
    r.stylesheet = doc("xsl/whole.xsl");
    let (whole, _) = run(&engine, "admin", &r).unwrap();
    assert_eq!(streamed.principal.data, whole.principal.data);
    r.stylesheet = doc("xsl/stream.xsl");
    r.source_text = Some(b"<r><b:e".to_vec());
    let e = run(&engine, "admin", &r).unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:DOC0001", "{e}");
}

#[test]
fn a_streamed_source_needs_read_access_and_must_exist() {
    let (_dir, engine) = engine();
    let a = engine.session("admin");
    a.create_user("u", PASSWORD).unwrap();
    a.create_role("r").unwrap();
    a.add_role("u", "r").unwrap();
    a.grant(
        "r",
        Grant::Collection {
            database: "d".into(),
            collection: "xsl".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let e = run(&engine, "u", &request("xsl/stream.xsl")).unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:PERM0001", "{e}");
    let mut r = request("xsl/stream.xsl");
    r.source = Some(doc("src/none.xml"));
    let e = run(&engine, "admin", &r).unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:RES0001", "{e}");
}

#[test]
fn the_result_size_limit_applies_to_streamed_output() {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access))
        .unwrap()
        .with_limits(urdr_engine::QueryLimits {
            result_size: Some(10_000),
            ..urdr_engine::QueryLimits::default()
        });
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    a.store_document(
        "d",
        "c/big.xml",
        StoreMode::Upsert,
        document(1_000).into_bytes(),
    )
    .unwrap();
    a.store_document(
        "d",
        "c/s.xsl",
        StoreMode::Upsert,
        stylesheet(true).into_bytes(),
    )
    .unwrap();
    let r = TransformRequest {
        stylesheet: doc("c/s.xsl"),
        source: Some(doc("c/big.xml")),
        ..TransformRequest::default()
    };
    let e = run(&engine, "admin", &r).unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:LIMT0002", "{e}");
}

/// The streamed run never holds the source as a tree: under a memory
/// limit the whole document exceeds, it still runs.
#[test]
fn a_streamed_source_is_never_read_whole() {
    let dir = tempfile::tempdir().unwrap();
    let access = AccessControl::in_memory(ScramCredential::new(PASSWORD, 4096).unwrap());
    let engine = Engine::open(dir.path().join("db"), Arc::new(access))
        .unwrap()
        .with_limits(urdr_engine::QueryLimits {
            memory: Some(200_000),
            ..urdr_engine::QueryLimits::default()
        });
    let a = engine.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    for (path, text) in [
        ("c/big.xml", document(5_000)),
        ("c/stream.xsl", stylesheet(true)),
        ("c/whole.xsl", stylesheet(false)),
    ] {
        a.store_document("d", path, StoreMode::Upsert, text.into_bytes())
            .unwrap();
    }
    let request = |s: &str| TransformRequest {
        stylesheet: doc(s),
        source: Some(doc("c/big.xml")),
        ..TransformRequest::default()
    };
    let e = run(&engine, "admin", &request("c/whole.xsl")).unwrap_err();
    assert_eq!(e.code.to_string(), "urdr:LIMT0001", "{e}");
    let (out, _) = run(&engine, "admin", &request("c/stream.xsl")).unwrap();
    assert!(
        out.principal.data.len() > 300_000,
        "{}",
        out.principal.data.len()
    );
}
