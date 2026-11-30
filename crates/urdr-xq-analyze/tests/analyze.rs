//! Unit tests for static analysis.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{ExpandedName, ModuleResolver, NoModules, StaticContext, analyze_query, ns};
use urdr_xq_syntax::ast::{ExprKind, Module};
use urdr_xq_syntax::{Language, Version};

fn xq() -> StaticContext {
    StaticContext::new(Language::XQuery, Version::V3_1)
}

fn ok(q: &str) -> Module {
    match analyze_query(q, &xq(), &NoModules) {
        Ok(m) => m,
        Err(e) => panic!("{q}: {e}"),
    }
}

fn code(q: &str) -> &'static str {
    match analyze_query(q, &xq(), &NoModules) {
        Ok(_) => panic!("{q}: no error"),
        Err(e) => e.code(),
    }
}

#[test]
fn functions() {
    ok("concat('a', 'b', 'c'), substring('a', 1), math:pi(), map:size(map {})");
    ok("xs:integer('1'), xs:NMTOKENS('a b'), count#1, xs:date#1");
    ok("declare function local:f($a) { $a }; local:f(1), local:f#1");
    ok("'a' => upper-case() => concat('b')");
    assert_eq!(code("concat('a')"), "XPST0017");
    assert_eq!(code("no-such-function()"), "XPST0017");
    assert_eq!(code("count#2"), "XPST0017");
    assert_eq!(code("xs:integer('1', 2)"), "XPST0017");
    assert_eq!(code("xs:NOTATION('a')"), "XPST0017");
    assert_eq!(code("xs:anyAtomicType('a')"), "XPST0017");
    assert_eq!(code("'a' => count(1)"), "XPST0017");
    assert_eq!(
        code("declare function local:f($a) { $a }; local:f()"),
        "XPST0017"
    );
}

#[test]
fn variables() {
    ok("let $x := 1 return $x");
    ok("for $x at $i in 1 to 3 return $x + $i");
    ok("declare variable $a := 1; declare function local:f() { $a }; local:f()");
    ok("some $x in 1 satisfies $x");
    ok("try { 1 } catch * { $err:code, $err:description }");
    ok("for $x in 1 group by $x return $x");
    ok("for $x in 1 group by $k := $x return $k");
    assert_eq!(code("$x"), "XPST0008");
    assert_eq!(code("(let $x := 1 return $x), $x"), "XPST0008");
    assert_eq!(code("declare variable $a := $a; 1"), "XPST0008");
    // The message names the variable as the query writes it.
    let message = |q: &str| {
        analyze_query(q, &xq(), &NoModules)
            .unwrap_err()
            .message()
            .to_owned()
    };
    // It then says how to bind it.
    let advice = ". Bind it with let or for, or declare it with declare variable, \
                  before it is used";
    assert_eq!(
        message("$x"),
        format!("the variable $x is not declared{advice}")
    );
    assert_eq!(
        message("$err:code"),
        format!("the variable $err:code is not declared{advice}")
    );
    assert_eq!(
        message("$Q{urn:u}x"),
        format!("the variable $Q{{urn:u}}x is not declared{advice}")
    );
    assert_eq!(
        code("declare variable $a := 1; declare variable $a := 2; 1"),
        "XQST0049"
    );
    assert_eq!(code("for $x at $x in 1 return $x"), "XQST0089");
    ok("let $y := 1 for $x in 1 group by $y return $x");
    assert_eq!(
        code("let $y := 1 return for $x in 1 group by $y return $x"),
        "XQST0094"
    );
    assert_eq!(code("function($a, $a) { 1 }"), "XQST0039");
}

#[test]
fn host_variables() {
    let mut ctx = xq();
    ctx.variables.push(ExpandedName::new("", "input"));
    assert!(analyze_query("$input", &ctx, &NoModules).is_ok());
}

#[test]
fn names_are_resolved_in_place() {
    let m = ok(
        "declare namespace p = 'urn:p'; declare default element namespace 'urn:e'; \
                <a p:b='1'/>",
    );
    let Some(body) = &m.body else { panic!() };
    let ExprKind::DirElement {
        name, attributes, ..
    } = &body.kind
    else {
        panic!("{body:?}")
    };
    assert_eq!(name.uri.as_deref(), Some("urn:e"));
    assert_eq!(attributes[0].name.uri.as_deref(), Some("urn:p"));
    let m = ok("count(())");
    let Some(body) = &m.body else { panic!() };
    let ExprKind::FunctionCall { name, .. } = &body.kind else {
        panic!()
    };
    assert_eq!(name.uri.as_deref(), Some(ns::FN));
}

#[test]
fn namespaces_and_types() {
    ok("1 instance of xs:integer, 1 cast as xs:NMTOKENS, 'a' castable as xs:numeric");
    ok("<a xmlns:p='urn:p'><p:b/></a>");
    assert_eq!(code("p:a"), "XPST0081");
    assert_eq!(code("<p:a/>"), "XPST0081");
    assert_eq!(code("1 instance of xs:anyType"), "XPST0051");
    assert_eq!(code("1 instance of xs:NMTOKENS"), "XPST0051");
    // The type is checked before its operand.
    assert_eq!(code("local:f() instance of xs:NMTOKENS"), "XPST0051");
    assert_eq!(code("local:f() cast as xs:anyAtomicType"), "XPST0080");
    assert_eq!(code("1 cast as xs:anyAtomicType"), "XPST0080");
    assert_eq!(code("1 cast as xs:untyped"), "XQST0052");
    assert_eq!(code("1 instance of element(*, xs:unknown)"), "XPST0008");
    assert_eq!(code("declare namespace xml = 'urn:x'; 1"), "XQST0070");
    assert_eq!(
        code("declare namespace p = 'urn:a'; declare namespace p = 'urn:b'; 1"),
        "XQST0033"
    );
    assert_eq!(code("<a b='1' b='2'/>"), "XQST0040");
    assert_eq!(code("<a xmlns:p='1' xmlns:p='2'/>"), "XQST0071");
    assert_eq!(code("<a xmlns='{1}'/>"), "XQST0022");
}

#[test]
fn prolog() {
    ok("declare decimal-format d zero-digit='\u{660}'; 1");
    assert_eq!(
        code("declare boundary-space strip; declare boundary-space strip; 1"),
        "XQST0068"
    );
    assert_eq!(code("declare default collation 'urn:none'; 1"), "XQST0038");
    assert_eq!(code("declare function fn:f() { 1 }; 1"), "XQST0045");
    assert_eq!(
        code("declare function local:f() { 1 }; declare function local:f() { 2 }; 1"),
        "XQST0034"
    );
    assert_eq!(
        code("declare %private %public function local:f() { 1 }; 1"),
        "XQST0106"
    );
    assert_eq!(
        code("declare decimal-format d zero-digit='1'; 1"),
        "XQST0097"
    );
    assert_eq!(code("declare decimal-format d percent='.'; 1"), "XQST0098");
    assert_eq!(
        code("declare decimal-format d digit='x' digit='y'; 1"),
        "XQST0114"
    );
    assert_eq!(code("(# local:p #) {}"), "XQST0079");
    assert_eq!(
        code("let $f := %public function() { 1 } return 1"),
        "XQST0125"
    );
}

struct Modules;

impl ModuleResolver for Modules {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        match namespace {
            "urn:a" => vec![
                "module namespace a = 'urn:a'; import module namespace b = 'urn:b'; \
                 declare variable $a:v := b:f(); \
                 declare %private function a:hidden() { 1 }; \
                 declare function a:f() { $a:v };"
                    .into(),
            ],
            "urn:b" => vec![
                "module namespace b = 'urn:b'; import module namespace a = 'urn:a'; \
                 declare function b:f() { 1 }; declare function b:g() { a:f() };"
                    .into(),
            ],
            "urn:bad" => vec!["module namespace x = 'urn:x'; declare function x:f() { 1 };".into()],
            _ => Vec::new(),
        }
    }
}

#[test]
fn module_imports() {
    let run = |q: &str| analyze_query(q, &xq(), &Modules).map(|_| ());
    assert!(run("import module namespace a = 'urn:a'; a:f(), $a:v").is_ok());
    assert_eq!(
        run("import module namespace a = 'urn:a'; a:hidden()")
            .unwrap_err()
            .code(),
        "XPST0017"
    );
    assert_eq!(
        run("import module namespace a = 'urn:a'; b:f()")
            .unwrap_err()
            .code(),
        "XPST0081"
    );
    assert_eq!(
        run("import module namespace m = 'urn:missing'; 1")
            .unwrap_err()
            .code(),
        "XQST0059"
    );
    assert_eq!(
        run("import module namespace m = 'urn:bad'; 1")
            .unwrap_err()
            .code(),
        "XQST0059"
    );
}

/// An unknown full-text function names Urdr's own, and eXist-db's
/// `ft:query` shows how to write it with `ft:search`.
#[test]
fn unknown_fulltext_functions_point_to_ft_search() {
    let message = |q: &str| match analyze_query(q, &xq(), &NoModules) {
        Ok(_) => panic!("{q}: no error"),
        Err(e) => (e.code(), e.to_string()),
    };
    let (code, text) = message("//lemma[ft:query(., 'vesm*')]");
    assert_eq!(code, "XPST0017");
    assert!(text.contains("there is no function ft:query()"), "{text}");
    assert!(text.contains("write ft:search(//lemma, $q)"), "{text}");
    let (code, text) = message("ft:query-field('title', 'x')");
    assert_eq!(code, "XPST0017");
    assert!(
        text.contains("ft:search($nodes, $query), ft:score($node)"),
        "{text}"
    );
    assert!(!text.contains("Urdr has no ft:query"), "{text}");
    // Other namespaces keep the plain message.
    let (_, text) = message("no-such-function()");
    assert!(!text.contains("ft:search"), "{text}");
}
