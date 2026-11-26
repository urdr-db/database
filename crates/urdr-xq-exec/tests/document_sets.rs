//! `urdr:documents N`: code that reads another of the host's document
//! sets than the available documents of the dynamic context
//! (`DynamicContext::document_sets`), as XSLT needs for a package with
//! whitespace rules of its own.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xdm::NodeHandle;
use urdr_xml_parse::ParseOptions;
use urdr_xml_parse::tree::parse_tree;
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{AvailableDocuments, DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

/// A set of documents that says which set it is: every URI but `none`
/// names `<d set="NAME" uri="URI"/>`, and every collection has `members`
/// documents.
#[derive(Debug)]
struct Set {
    name: &'static str,
    members: usize,
}

impl Set {
    fn document(&self, uri: &str) -> NodeHandle {
        let text = format!(r#"<d set="{}" uri="{uri}"/>"#, self.name);
        parse_tree(text.as_bytes(), ParseOptions::default())
            .unwrap()
            .root_handle()
    }
}

impl AvailableDocuments for Set {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        if uri.ends_with("none") {
            return Err(DynamicError::w3c(
                "FODC0002",
                "no such document",
                urdr_xq_syntax::Span::default(),
            ));
        }
        Ok(self.document(uri))
    }

    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        Ok((0..self.members)
            .map(|_| self.document(uri.unwrap_or("")))
            .collect())
    }

    fn uri_collection(&self, _uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        Ok((0..self.members)
            .map(|i| format!("{}{i}", self.name))
            .collect())
    }
}

fn set(name: &'static str, members: usize) -> Arc<dyn AvailableDocuments> {
    Arc::new(Set { name, members })
}

fn run(q: &str) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let dc = DynamicContext {
        documents: Some(set("main", 1)),
        document_sets: vec![set("one", 2), set("two", 3)],
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).map_err(|e| e.code.to_string())?;
    let mut params = Params::for_method(Method::Text);
    params.item_separator = Some(" ".into());
    Ok(serialize(&seq, &params).unwrap())
}

const SET: &str = "/d/@set/string()";

#[test]
fn the_pragma_names_the_set_its_body_reads() {
    assert_eq!(run(&format!("doc('a'){SET}")).unwrap(), "main");
    assert_eq!(
        run(&format!(
            "(# urdr:documents 1 #) {{ doc('a'){SET} }}, (# urdr:documents 2 #) {{ doc('a'){SET} }}, doc('a'){SET}"
        ))
        .unwrap(),
        "one two main"
    );
    // The other functions that read by URI follow.
    assert_eq!(
        run(
            "(# urdr:documents 2 #) { count(collection('c')), collection('c')[1]/d/@set/string(), \
             uri-collection('c')[1], doc-available('a'), doc-available('none') }"
        )
        .unwrap(),
        "3 two two0 true false"
    );
    // 0 is the context's own again, and so is a set the host did not
    // give.
    assert_eq!(
        run(&format!(
            "(# urdr:documents 1 #) {{ (# urdr:documents 0 #) {{ doc('a'){SET} }}, doc('a'){SET} }}, \
             (# urdr:documents 9 #) {{ doc('a'){SET} }}"
        ))
        .unwrap(),
        "main one main"
    );
}

#[test]
fn other_scoping_pragmas_inside_keep_the_set() {
    // The base URI and the construction mode make scopes of their own:
    // the set an outer pragma named still holds in them.
    assert_eq!(
        run(
            "(# urdr:documents 1 #) { (# urdr:static-base-uri http://example.com/b/ #) { \
               doc('a')/d/(@set || ' ' || @uri) } }"
        )
        .unwrap(),
        "one http://example.com/b/a"
    );
    assert_eq!(
        run(&format!(
            "(# urdr:documents 2 #) {{ (# urdr:construction strip #) {{ doc('a'){SET} }} }}"
        ))
        .unwrap(),
        "two"
    );
    // And the base URI an outer pragma set holds inside this one.
    assert_eq!(
        run(
            "(# urdr:static-base-uri http://example.com/b/ #) { (# urdr:documents 1 #) { \
               doc('a')/d/(@set || ' ' || @uri) } }"
        )
        .unwrap(),
        "one http://example.com/b/a"
    );
}

#[test]
fn the_set_goes_with_the_code_and_not_with_the_call() {
    // A function item made in the body reads the body's set wherever it
    // is called.
    assert_eq!(
        run(&format!(
            "let $f := (# urdr:documents 1 #) {{ doc#1 }}, \
                 $g := (# urdr:documents 2 #) {{ function($u) {{ doc($u) }} }} \
             return ($f('a'){SET}, $g('a'){SET})"
        ))
        .unwrap(),
        "one two"
    );
    // A declared function reads what its own body says, whoever calls
    // it.
    assert_eq!(
        run(&format!(
            "declare function local:plain() {{ doc('a'){SET} }}; \
             declare function local:one() {{ (# urdr:documents 1 #) {{ doc('a'){SET} }} }}; \
             (# urdr:documents 2 #) {{ local:plain(), local:one(), doc('a'){SET} }}"
        ))
        .unwrap(),
        "main one two"
    );
    // A document bound outside is not read again inside.
    assert_eq!(
        run(&format!(
            "let $d := doc('a') return (# urdr:documents 1 #) {{ $d{SET}, doc('a'){SET} }}"
        ))
        .unwrap(),
        "main one"
    );
}

#[test]
fn the_pragma_takes_a_number() {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query("(# urdr:documents first #) { 1 }", &ctx, &NoModules).unwrap();
    assert_eq!(lower(&module).unwrap_err().code, "XQST0013");
}
