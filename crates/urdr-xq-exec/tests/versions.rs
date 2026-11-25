//! Queries compiled and run for the older language versions (XQuery 1.0
//! and 3.0, XPath 2.0 and 3.0), where a few rules differ from 3.1.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Item;
use urdr_xq_analyze::{ModuleResolver, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

/// Library modules by namespace.
struct Libraries(Vec<(&'static str, &'static str)>);

impl ModuleResolver for Libraries {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.0
            .iter()
            .filter(|(ns, _)| *ns == namespace)
            .map(|(_, src)| (*src).to_owned())
            .collect()
    }
}

/// Runs `q` in `version`, giving its result as text or its error code.
fn run_with(language: Language, version: Version, q: &str, libraries: &Libraries) -> String {
    let ctx = StaticContext::new(language, version);
    let program = match analyze_program(q, &ctx, libraries) {
        Ok(p) => p,
        Err(e) => return e.code().to_owned(),
    };
    let plan = match lower_with(
        &program.main,
        &LowerOptions {
            libraries: &program.libraries,
            places: &[],
            schemas: &program.schemas,
            ..LowerOptions::default()
        },
    ) {
        Ok(p) => p,
        Err(e) => return e.to_string(),
    };
    let dc = DynamicContext {
        version,
        ..DynamicContext::default()
    };
    match evaluate_to_sequence(&plan, &dc) {
        Ok(seq) => seq
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => e.prefixed_code().trim_start_matches("err:").to_owned(),
    }
}

fn xq(version: Version, q: &str) -> String {
    run_with(Language::XQuery, version, q, &Libraries(Vec::new()))
}

const V1: Version = Version::V1_0;
const V3: Version = Version::V3_0;
const V31: Version = Version::V3_1;

#[test]
fn functions_follow_the_version() {
    assert_eq!(xq(V1, "round(1.25, 1)"), "XPST0017");
    assert_eq!(xq(V3, "round(1.25, 1)"), "1.3");
    assert_eq!(xq(V1, "string-join(('a', 'b'))"), "XPST0017");
    assert_eq!(xq(V3, "string-join(('a', 'b'))"), "ab");
    assert_eq!(xq(V3, "tokenize(' a b ')"), "XPST0017");
    assert_eq!(xq(V31, "tokenize(' a b ')"), "a b");
    assert_eq!(xq(V1, "head((1, 2))"), "XPST0017");
    assert_eq!(xq(V3, "head((1, 2))"), "1");
    assert_eq!(xq(V3, "map:size(map:merge(()))"), "XPST0017");
    assert_eq!(xq(V1, "math:pi() > 3"), "XPST0017");
}

#[test]
fn older_argument_types() {
    // fn:error#1 took an xs:QName, and fn:string-join strings.
    assert_eq!(xq(V3, "error(())"), "XPTY0004");
    assert_eq!(xq(V31, "error(())"), "FOER0000");
    assert_eq!(xq(V3, "string-join(1 to 3, '-')"), "XPTY0004");
    assert_eq!(
        xq(V3, "string-join(('a', xs:untypedAtomic('b')), '-')"),
        "a-b"
    );
    assert_eq!(xq(V31, "string-join(1 to 3, '-')"), "1-2-3");
    // Version 1.0 could not convert an untyped value to an xs:QName.
    assert_eq!(
        xq(V1, "local-name-from-QName(xs:untypedAtomic('a'))"),
        "XPTY0004"
    );
    assert_eq!(
        xq(V3, "local-name-from-QName(xs:untypedAtomic('a'))"),
        "XPTY0117"
    );
    // So could a user function's argument, with XPTY0004 as the error.
    let f = "declare function local:f($q as xs:QName) { $q }; \
             local:f(xs:untypedAtomic('a'))";
    assert_eq!(xq(V1, f), "XPTY0004");
    assert_eq!(xq(V3, f), "XPTY0117");
    // Exponents in pictures came with 3.1.
    assert_eq!(xq(V3, "format-number(12345.678, '9.9999e999')"), "FODF1310");
    assert_eq!(
        xq(V31, "format-number(12345.678, '9.9999e999')"),
        "1.2346e004"
    );
}

#[test]
fn xquery_1_option_names_need_a_prefix() {
    assert_eq!(xq(V1, "declare option opt 'value'; 1"), "XPST0081");
    assert_eq!(xq(V3, "declare option opt 'value'; 1"), "1");
    assert_eq!(xq(V1, "declare option local:opt 'value'; 1"), "1");
}

#[test]
fn xquery_1_casts() {
    assert_eq!(xq(V1, "'b' cast as xs:QName instance of xs:QName"), "true");
    assert_eq!(
        xq(V1, "let $v := 'b' return $v cast as xs:QName"),
        "XPTY0004"
    );
    assert_eq!(
        xq(V1, "let $v := 'b' return $v castable as xs:QName"),
        "false"
    );
    assert_eq!(xq(V1, "xs:untypedAtomic('b') cast as xs:QName"), "XPTY0004");
    assert_eq!(
        xq(V3, "let $v := 'b' return $v castable as xs:QName"),
        "true"
    );
    assert_eq!(xq(V1, "'a' cast as xs:anySimpleType"), "XPST0051");
    assert_eq!(xq(V1, "'a' cast as xs:untyped"), "XPST0051");
    assert_eq!(xq(V1, "'a b' cast as xs:NMTOKENS"), "XPST0051");
    assert_eq!(xq(V3, "'a' cast as xs:untyped"), "XQST0052");
    assert_eq!(xq(V3, "'a' cast as xs:anySimpleType"), "XPST0080");
}

#[test]
fn xquery_1_prolog_variables() {
    // A prolog variable is in scope only after its declaration.
    assert_eq!(
        xq(
            V1,
            "declare variable $a := $b; declare variable $b := 1; $a"
        ),
        "XPST0008"
    );
    assert_eq!(
        xq(
            V1,
            "declare function local:f() { $b }; declare variable $b := 1; local:f()"
        ),
        "XPST0008"
    );
    assert_eq!(
        xq(
            V3,
            "declare function local:f() { $b }; declare variable $b := 1; local:f()"
        ),
        "1"
    );
    // A variable that depends on itself is a static error, even unused.
    let cycle = "declare variable $a := local:f(); declare function local:f() { $a }; 1";
    assert_eq!(xq(V1, cycle), "XQST0054");
    assert_eq!(xq(V3, cycle), "1");
}

#[test]
fn xquery_1_module_cycles() {
    let libraries = Libraries(vec![
        (
            "urn:a",
            "module namespace a = 'urn:a'; import module namespace b = 'urn:b'; \
             declare function a:f() { $b:v }; declare function a:g() { 1 };",
        ),
        (
            "urn:b",
            "module namespace b = 'urn:b'; import module namespace a = 'urn:a'; \
             declare variable $b:v := a:g();",
        ),
    ]);
    let q = "import module namespace a = 'urn:a'; a:f()";
    assert_eq!(run_with(Language::XQuery, V1, q, &libraries), "XQST0093");
    assert_eq!(run_with(Language::XQuery, V3, q, &libraries), "1");
}

#[test]
fn xpath_2() {
    let xp = |v, q| run_with(Language::XPath, v, q, &Libraries(Vec::new()));
    assert_eq!(xp(V1, "for $x in (1, 2) return $x * 2"), "2 4");
    assert_eq!(xp(V1, "data()"), "XPST0017");
    assert_eq!(xp(V1, "let $x := 1 return $x"), "XPST0003");
}
