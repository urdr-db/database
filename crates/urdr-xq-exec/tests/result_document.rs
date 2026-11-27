//! `evaluate_to_document` builds a query's result into a document node
//! without building the nodes of the result first and copying them. The
//! document must be the one `document { $value }` makes of the result,
//! so each query here is asked both ways.

use std::collections::HashMap;

use urdr_xdm::Sequence;
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, VarName, evaluate_to_document, evaluate_to_sequence};
use urdr_xq_plan::{Op, lower};
use urdr_xq_syntax::{Language, Version};

use crate::built_in_place::{NAMESPACED, PROLOG};

const BASE: &str = "http://example.com/out/result.xml";

fn plan(q: &str) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    lower(&module).unwrap()
}

fn with(name: &str, value: Sequence) -> DynamicContext {
    let name = VarName {
        namespace: "".into(),
        local: name.into(),
    };
    DynamicContext {
        variables: HashMap::from([(name, value)]),
        ..DynamicContext::default()
    }
}

/// The document written out: its base URI, then its nodes with their
/// names, types, namespaces and attributes.
fn written(document: Sequence) -> String {
    let q = format!(
        "{PROLOG}declare variable $r external; \
         concat(count($r), ' ', base-uri($r), ' ', local:d($r))"
    );
    let seq = evaluate_to_sequence(&plan(&q), &with("r", document)).unwrap();
    serialize(&seq, &Params::for_method(Method::Text)).unwrap()
}

/// The query's result built straight into a document node.
fn built(q: &str) -> Result<String, String> {
    evaluate_to_document(&plan(q), &DynamicContext::default(), Some(BASE))
        .map(written)
        .map_err(|e| e.code.to_string())
}

/// The query's result collected, then made the content of a document
/// constructor, as an XSLT host made its result trees.
fn copied(q: &str) -> Result<String, String> {
    let value = evaluate_to_sequence(&plan(q), &DynamicContext::default())
        .map_err(|e| e.code.to_string())?;
    let wrap =
        format!("declare base-uri '{BASE}'; declare variable $v external; document {{ $v }}");
    evaluate_to_sequence(&plan(&wrap), &with("v", value))
        .map(written)
        .map_err(|e| match &*e.code.to_string() {
            "XQTY0105" => "SENR0001".to_owned(),
            code => code.to_owned(),
        })
}

fn both_under(prolog: &str, body: &str) -> Result<String, String> {
    let q = format!("{prolog}{PROLOG}{body}");
    let (a, b) = (built(&q), copied(&q));
    assert_eq!(a, b, "{q}");
    a
}

fn both(body: &str) -> Result<String, String> {
    both_under("", body)
}

#[test]
fn the_document_is_the_one_a_constructor_makes_of_the_result() {
    for prolog in ["", "declare construction strip;"] {
        for content in NAMESPACED {
            for body in [
                (*content).to_owned(),
                format!("for $i in 1 to 2 return ({content})"),
                format!("'a', ({content}), 1, 2, $one ! ({content}), text {{ 't' }}"),
                format!("let $v := ({content}) return ($v, $v)"),
                format!("<top xmlns:t='urn:t' xmlns='urn:d'>{{ {content} }}</top>/node()"),
            ] {
                both_under(prolog, &body).unwrap_or_else(|e| panic!("{prolog} {body}: {e}"));
            }
        }
    }
    for (body, expected) in [
        ("()", "doc()"),
        ("<e/>", "doc(<e{}></>)"),
        ("1, 2, 'x'", "doc([1 2 x])"),
        (
            "for $i in 1 to 2 return (<e>{$i}</e>, $i, $i)",
            "doc(<e{}>[1]</>[1 1]<e{}>[2]</>[2 2])",
        ),
        (
            "text {'a'}, document { text {'b'}, <e/> }, comment {'c'}, processing-instruction p {'d'}",
            "doc([ab]<e{}></><!--c--><?p d?>)",
        ),
        ("[1, [<e/>, 2]], 3", "doc([1]<e{}></>[2 3])"),
    ] {
        assert_eq!(both(body), Ok(format!("1 {BASE} {expected}")), "{body}");
    }
}

#[test]
fn nodes_keep_the_types_their_constructors_give_them() {
    // The document's own constructor keeps types (`preserve`), whatever
    // the mode of the code that built the nodes.
    assert_eq!(
        both_under("declare construction strip;", "<e><f/></e>"),
        Ok(format!(
            "1 {BASE} doc(<e{{}}!untyped><f{{}}!untyped></></>)"
        ))
    );
    assert_eq!(
        both("<e><f/></e>"),
        Ok(format!("1 {BASE} doc(<e{{}}><f{{}}></></>)"))
    );
    let source = "let $s := <s><k/></s> return ";
    for prolog in ["", "declare construction strip;"] {
        for pragma in [
            "(# urdr:construction preserve #)",
            "(# urdr:construction strip #)",
        ] {
            for body in [
                format!("{pragma} {{ <e><f/></e> }}, <g/>"),
                format!("{source}{pragma} {{ $s, <e>{{ $s, $s/k, <f/> }}</e> }}"),
                format!("<e>{{ {pragma} {{ {source}($s, $one ! <f>{{ $s/k }}</f>) }} }}</e>"),
                format!("{pragma} {{ document {{ {source}($s, <e>{{ $s }}</e>) }} }}"),
                // What a document copies it copies under its own mode.
                format!("{source}{pragma} {{ $one ! document {{ $s, <e>{{ $s }}</e> }} }}"),
                format!(
                    "{pragma} {{ for $i in 1 to 2 return \
                     (# urdr:construction preserve #) {{ <e>{{ {source}$s }}</e> }} }}"
                ),
            ] {
                both_under(prolog, &body).unwrap_or_else(|e| panic!("{prolog} {body}: {e}"));
            }
        }
    }
    // A function compiled under `strip` that gives a node it did not
    // construct: the node keeps the types it has where the node it goes
    // into is built under `preserve`, the result or an element, and
    // loses them in an element the function constructs.
    let functions = "declare function local:same($n) { $n }; \
         declare function local:in($n) { <w>{ $n }</w> }; \
         declare variable $typed := (# urdr:construction preserve #) { <s><k/></s> };";
    for (body, expected) in [
        ("local:same($typed)", "<s{}><k{}></></>"),
        (
            "local:in($typed)",
            "<w{}!untyped><s{}!untyped><k{}!untyped></></></>",
        ),
        (
            "for $i in 1 to 2 return local:same($typed/k)",
            "<k{}></><k{}></>",
        ),
        (
            "(# urdr:construction preserve #) { <p>{ local:same($typed), local:in($typed/k) }</p> }",
            "<p{}><s{}><k{}></></><w{}!untyped><k{}!untyped></></></>",
        ),
        (
            "<p>{ local:same($typed) }</p>",
            "<p{}!untyped><s{}!untyped><k{}!untyped></></></>",
        ),
    ] {
        let q = format!("declare construction strip;{PROLOG}{functions}{body}");
        let (a, b) = (built(&q), copied(&q));
        assert_eq!(a, b, "{q}");
        assert_eq!(a, Ok(format!("1 {BASE} doc({expected})")), "{q}");
    }
}

#[test]
fn what_a_document_cannot_hold_is_an_error() {
    for (body, code) in [
        ("map {}", "SENR0001"),
        ("<e/>, abs#1", "SENR0001"),
        ("[map {}]", "SENR0001"),
        ("attribute a {1}", "XPTY0004"),
        ("<e/>, namespace p {'urn:p'}", "XPTY0004"),
        ("<e a='1'/>/@a", "XPTY0004"),
        // Inside a node of the result the errors are the constructors'.
        ("<e>{ map {} }</e>", "XQTY0105"),
        ("document { map {} }", "XQTY0105"),
        ("document { attribute a {1} }", "XPTY0004"),
        ("<e>{ <f/>, attribute a {1} }</e>", "XQTY0024"),
        ("<e/>, error()", "FOER0000"),
        (
            "for $i in 1 to 3 return if ($i = 3) then error() else <e/>",
            "FOER0000",
        ),
    ] {
        assert_eq!(both(body), Err(code.to_owned()), "{body}");
    }
    // The messages tell the result tree from a document node in it.
    let message = |q: &str| {
        evaluate_to_document(&plan(q), &DynamicContext::default(), None)
            .unwrap_err()
            .message
    };
    assert!(message("attribute a {1}").starts_with(urdr_xq_exec::RESULT_CONTENT));
    assert!(message("document { attribute a {1} }").starts_with(urdr_xq_exec::DOCUMENT_CONTENT));
    assert!(
        message("for $i in 1 return document { attribute a {1} }")
            .starts_with(urdr_xq_exec::DOCUMENT_CONTENT)
    );
    // An item that cannot be added is found when it comes, before a
    // later item is computed. (Collected first, the later error wins.)
    let q = format!("{PROLOG}map {{}}, error()");
    assert_eq!(built(&q), Err("SENR0001".to_owned()));
    assert_eq!(copied(&q), Err("FOER0000".to_owned()));
}

#[test]
fn the_document_has_the_base_uri_it_is_given() {
    let q = "<e/>";
    let doc = evaluate_to_document(&plan(q), &DynamicContext::default(), None).unwrap();
    let asked = "declare variable $r external; empty(base-uri($r))";
    let seq = evaluate_to_sequence(&plan(asked), &with("r", doc)).unwrap();
    assert_eq!(
        serialize(&seq, &Params::for_method(Method::Text)).unwrap(),
        "true"
    );
    // Not the static base URI of the query.
    let q = "declare base-uri 'http://example.com/query/'; <e/>";
    assert!(built(q).unwrap().starts_with(&format!("1 {BASE} ")));
}

#[test]
fn the_nodes_of_the_result_are_not_built_apart() {
    // One tree for the document. Trees other tests make at the same time
    // are counted too, so a count is only ever too high: try a few times.
    let _counting = crate::counting_trees::begin();
    const N: u64 = 20_000;
    for body in [
        "<a b='{$i}'><c>{$i}</c></a>",
        "if ($i mod 2 = 0) then <a/> else document { <a>{ $i }</a> }",
        "(# urdr:construction strip #) { <a>{ $i ! <d/> }</a> }",
    ] {
        let q = format!("for $i in 1 to {N} return {body}");
        let plan = plan(&q);
        let fewest = (0..5)
            .map(|_| {
                let before = urdr_xdm::TreeId::allocated();
                evaluate_to_document(&plan, &DynamicContext::default(), None).unwrap();
                urdr_xdm::TreeId::allocated() - before
            })
            .min()
            .unwrap();
        assert!(fewest < N / 4, "{fewest} trees for {N} elements: {q}");
    }
}
