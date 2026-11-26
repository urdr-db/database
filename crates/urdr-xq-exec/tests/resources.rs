//! Text resources and the static base URI (P1-03, P1-05):
//! `unparsed-text`, `json-doc`, `static-base-uri`, `resolve-uri`, and
//! collections of any items, named by relative URIs.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xdm::{AtomicValue, Item, NodeHandle};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{AvailableDocuments, DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::{Span, lower_with_base};
use urdr_xq_syntax::{Language, Version};

/// One text resource, `http://x.org/r/a.txt`.
#[derive(Debug)]
struct Texts;

impl AvailableDocuments for Texts {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        Err(DynamicError::w3c(
            "FODC0002",
            format!("no {uri}"),
            Span::default(),
        ))
    }
    fn collection(&self, _: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        Ok(Vec::new())
    }
    fn collection_items(&self, uri: Option<&str>) -> Result<Vec<Item>, DynamicError> {
        match uri {
            Some("http://x.org/r/numbers") => Ok(vec![
                Item::Atomic(AtomicValue::integer(1)),
                Item::Atomic(AtomicValue::string("two")),
            ]),
            _ => Err(DynamicError::w3c(
                "FODC0002",
                format!("no collection {uri:?}"),
                Span::default(),
            )),
        }
    }
    fn uri_collection(&self, _: Option<&str>) -> Result<Vec<String>, DynamicError> {
        Ok(Vec::new())
    }
    fn unparsed_text(&self, uri: &str, _: Option<&str>) -> Result<String, DynamicError> {
        match uri {
            "http://x.org/r/a.txt" => Ok("one\r\ntwo\n".into()),
            "http://x.org/r/a.json" => Ok(r#"{"a": [1, 2]}"#.into()),
            "http://x.org/r/bad.txt" => Ok("\u{1}".into()),
            "http://x.org/r/e/bar.ent" => Ok("<bar>baz</bar>".into()),
            "http://x.org/r/e/d.dtd" => Ok("<!ATTLIST a k CDATA 'v'>".into()),
            _ => Err(DynamicError::w3c(
                "FOUT1170",
                format!("no {uri}"),
                Span::default(),
            )),
        }
    }
    fn resource_bytes(&self, uri: &str) -> Result<Vec<u8>, DynamicError> {
        match uri {
            // `[1]` in UTF-16LE, without a byte order mark.
            "http://x.org/r/u16.json" => Ok(vec![b'[', 0, b'1', 0, b']', 0]),
            "http://x.org/r/bad.json" => Ok(vec![b'[', 0xff, b']']),
            _ => self.unparsed_text(uri, None).map(String::into_bytes),
        }
    }
}

fn run(q: &str, base: Option<&str>) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower_with_base(&analyze_query(q, &ctx, &NoModules).unwrap(), &[], base)
        .map_err(DynamicError::from)?;
    let dc = DynamicContext {
        documents: Some(Arc::new(Texts)),
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc)?;
    Ok(seq
        .iter()
        .map(|i| match i {
            Item::Atomic(a) => urdr_xsd_types::to_string(a),
            _ => "?".into(),
        })
        .collect::<Vec<_>>()
        .join("|"))
}

const BASE: Option<&str> = Some("http://x.org/r/q.xq");

fn eval(q: &str) -> String {
    run(q, BASE).unwrap_or_else(|e| panic!("{q}: {e}"))
}

fn error(q: &str) -> String {
    match run(q, BASE) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

#[test]
fn unparsed_text() {
    assert_eq!(eval("unparsed-text('a.txt')"), "one\r\ntwo\n");
    assert_eq!(
        eval("unparsed-text('http://x.org/r/a.txt')"),
        "one\r\ntwo\n"
    );
    assert_eq!(eval("unparsed-text-lines('a.txt')"), "one|two");
    assert_eq!(eval("unparsed-text(())"), "");
    assert_eq!(
        eval("unparsed-text-available('a.txt'), unparsed-text-available('b.txt')"),
        "true|false"
    );
    assert_eq!(error("unparsed-text('b.txt')"), "err:FOUT1170");
    assert_eq!(error("unparsed-text('a.txt#f')"), "err:FOUT1170");
    assert_eq!(error("unparsed-text('bad.txt')"), "err:FOUT1190");
    assert_eq!(eval("json-doc('a.json')?a?2"), "2");
    // Without a host, there are no text resources.
    let q = "unparsed-text('http://x.org/r/a.txt')";
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower_with_base(&analyze_query(q, &ctx, &NoModules).unwrap(), &[], None).unwrap();
    let e = evaluate_to_sequence(&plan, &DynamicContext::default()).unwrap_err();
    assert_eq!(e.prefixed_code(), "err:FOUT1170");
}

/// `fn:parse-xml` reads external entities and DTD subsets as text
/// resources, and parses without them when they cannot be read.
#[test]
fn parse_xml_reads_external_entities_as_resources() {
    let q = |doctype: &str, body: &str| {
        format!(
            "serialize(parse-xml('<!DOCTYPE a {doctype}><a>{body}</a>'))",
            doctype = doctype.replace('\'', "''"),
        )
    };
    assert_eq!(
        eval(&q("[<!ENTITY e SYSTEM 'e/bar.ent'>]", "&amp;e;")),
        "<a><bar>baz</bar></a>"
    );
    assert_eq!(eval(&q("SYSTEM 'e/d.dtd'", "")), r#"<a k="v"/>"#);
    // Neither is a resource: the text is parsed without them.
    assert_eq!(eval(&q("[<!ENTITY e SYSTEM 'no.ent'>]", "&amp;e;")), "<a/>");
    assert_eq!(eval(&q("SYSTEM 'no.dtd'", "")), "<a/>");
}

#[test]
fn base_uri() {
    assert_eq!(eval("static-base-uri()"), "http://x.org/r/q.xq");
    assert_eq!(
        eval("declare base-uri 'sub/'; static-base-uri()"),
        "http://x.org/r/sub/"
    );
    assert_eq!(run("static-base-uri()", None).unwrap(), "");
    assert_eq!(eval("resolve-uri('../a/./b')"), "http://x.org/a/b");
    assert_eq!(
        eval("resolve-uri('c', 'http://y.org/a/b')"),
        "http://y.org/a/c"
    );
    // Spaces are taken and kept, as in a legacy extended IRI.
    assert_eq!(
        eval("resolve-uri('this doc.html', 'http://y.org/that doc.html')"),
        "http://y.org/this doc.html"
    );
    assert_eq!(eval("base-uri(<a/>)"), "http://x.org/r/q.xq");
    assert_eq!(
        eval("base-uri(<a xml:base='../t/'><b/></a>/b)"),
        "http://x.org/t/"
    );
    assert_eq!(eval("base-uri(comment { 'c' })"), "");
    assert_eq!(error("resolve-uri('c', 'rel')"), "err:FORG0002");
    match run("resolve-uri('c')", None) {
        Err(e) => assert_eq!(e.prefixed_code(), "err:FONS0005"),
        Ok(v) => panic!("returned {v}"),
    }
    assert_eq!(eval("encode-for-uri('a b/é')"), "a%20b%2F%C3%A9");
}

#[test]
fn json_doc_bytes() {
    assert_eq!(eval("json-doc('a.json')?a?2"), "2");
    assert_eq!(eval("json-doc('u16.json')?1"), "1");
    assert_eq!(error("json-doc('bad.json')"), "err:FOUT1200");
}

#[test]
fn argument_errors() {
    assert_eq!(error("unparsed-text('a.txt', ())"), "err:XPTY0004");
    assert_eq!(error("resolve-uri('%gg', 'http://y.org/')"), "err:FORG0002");
    assert_eq!(eval("resolve-uri('a:b/c', 'http://y.org/')"), "a:b/c");
    assert_eq!(error("error(1)"), "err:XPTY0004");
    assert_eq!(error("error(xs:untypedAtomic('x'))"), "err:XPTY0117");
    assert_eq!(error("string-length(count#1)"), "err:FOTY0013");
    assert_eq!(error("string(count#1)"), "err:FOTY0014");
}

#[test]
fn collections_hold_any_items_and_resolve_relative_uris() {
    // A relative collection URI resolves against the static base URI.
    assert_eq!(eval("collection('numbers')"), "1|two");
    assert_eq!(eval("collection('http://x.org/r/numbers')"), "1|two");
    assert_eq!(
        eval("collection('numbers')[1] instance of xs:integer"),
        "true"
    );
    assert_eq!(error("collection('other')"), "err:FODC0002");
    // A URI that cannot be resolved is not a valid collection name.
    assert_eq!(error("collection('%%')"), "err:FODC0004");
}
