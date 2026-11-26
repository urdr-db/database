//! Library modules (`import module`), the context item declaration and
//! global variables that depend on themselves.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Item;
use urdr_xq_analyze::{ModuleResolver, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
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

fn run(q: &str, libraries: &Libraries, context: Option<Item>) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let program = analyze_program(q, &ctx, libraries).unwrap();
    let plan = lower_with(
        &program.main,
        &LowerOptions {
            libraries: &program.libraries,
            places: &[],
            schemas: &program.schemas,
            ..LowerOptions::default()
        },
    )
    .map_err(DynamicError::from)?;
    let dc = DynamicContext {
        context_item: context,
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
        .join(" "))
}

fn code(r: Result<String, DynamicError>) -> String {
    r.unwrap_err().prefixed_code()
}

const LIB: &str = r#"
module namespace m = "urn:m";
declare namespace x = "urn:x";
declare boundary-space preserve;
declare %private variable $m:secret := 41;
declare variable $m:answer := $m:secret + 1;
declare variable $m:size external := 3;
declare function m:twice($n) { 2 * $n };
declare function m:named() { <x:a> </x:a> };
"#;

#[test]
fn functions_and_variables_of_a_library() {
    let libs = Libraries(vec![("urn:m", LIB)]);
    let q = r#"import module namespace m = "urn:m";
        m:twice($m:answer), $m:size, namespace-uri(m:named()), string-length(m:named())"#;
    assert_eq!(run(q, &libs, None).unwrap(), "84 3 urn:x 1");
}

#[test]
fn libraries_importing_each_other() {
    let a = r#"module namespace a = "urn:a";
        import module namespace b = "urn:b";
        declare function a:f($n) { if ($n le 0) then 0 else b:g($n - 1) + 1 };"#;
    let b = r#"module namespace b = "urn:b";
        import module namespace a = "urn:a";
        declare function b:g($n) { a:f($n) };"#;
    let libs = Libraries(vec![("urn:a", a), ("urn:b", b)]);
    let q = r#"import module namespace a = "urn:a"; a:f(5)"#;
    assert_eq!(run(q, &libs, None).unwrap(), "5");
}

#[test]
fn a_variable_that_depends_on_itself_through_a_function() {
    let lib = r#"module namespace m = "urn:m";
        declare variable $m:v := m:f();
        declare function m:f() { $m:v };"#;
    let libs = Libraries(vec![("urn:m", lib)]);
    let q = r#"import module namespace m = "urn:m"; $m:v"#;
    assert_eq!(code(run(q, &libs, None)), "err:XQDY0054");
}

#[test]
fn declared_context_item() {
    let none = Libraries(Vec::new());
    let int = |i: i64| Some(Item::Atomic(urdr_xdm::AtomicValue::integer(i)));
    // Later variables may use it, and it replaces the host's item.
    let q = "declare variable $x := . + 5; declare context item := 17; $x";
    assert_eq!(run(q, &none, int(1)).unwrap(), "22");
    let q = "declare context item as xs:integer external := 3; . * 2";
    assert_eq!(run(q, &none, None).unwrap(), "6");
    assert_eq!(run(q, &none, int(10)).unwrap(), "20");
    assert_eq!(
        code(run(
            "declare context item as xs:string external; .",
            &none,
            int(1)
        )),
        "err:XPTY0004"
    );
    assert_eq!(
        code(run("declare context item := (1, 2); .", &none, None)),
        "err:XPTY0004"
    );
    assert_eq!(
        code(run("declare context item external; . + 1", &none, None)),
        "err:XPDY0002"
    );
    // The value is computed without a context item.
    let q = "declare variable $y := /a; declare context item := $y[3]; .";
    assert_eq!(code(run(q, &none, None)), "err:XPDY0002");
}

#[test]
fn a_library_requires_a_type_of_the_context_item() {
    let lib = r#"module namespace m = "urn:m";
        declare context item as xs:integer external;
        declare variable $m:v := . + 1;"#;
    let libs = Libraries(vec![("urn:m", lib)]);
    let q = r#"import module namespace m = "urn:m"; $m:v"#;
    let int = Some(Item::Atomic(urdr_xdm::AtomicValue::integer(1)));
    assert_eq!(run(q, &libs, int).unwrap(), "2");
    let s = Some(Item::Atomic(urdr_xdm::AtomicValue::string("a")));
    assert_eq!(code(run(q, &libs, s)), "err:XPTY0004");
}

/// Modules for `fn:load-xquery-module`.
#[derive(Debug)]
struct Source(Vec<(&'static str, &'static str)>);

impl urdr_xq_exec::ModuleSource for Source {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.0
            .iter()
            .filter(|(ns, _)| *ns == namespace)
            .map(|(_, src)| (*src).to_owned())
            .collect()
    }
}

fn run_loading(q: &str, modules: Option<Source>) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let program = analyze_program(q, &ctx, &Libraries(Vec::new())).unwrap();
    let plan = lower_with(&program.main, &LowerOptions::default()).map_err(DynamicError::from)?;
    let dc = DynamicContext {
        modules: modules.map(|m| std::sync::Arc::new(m) as _),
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
        .join(" "))
}

const LOADED: &str = r##"
module namespace m = "urn:m";
declare decimal-format m:de decimal-separator = "," grouping-separator = ".";
declare variable $m:size as xs:integer external := 3;
declare %private variable $m:hidden := 1;
declare variable $m:twice := function($n) { m:double($n) };
declare function m:double($n) { 2 * $n };
declare function m:double($n, $times) { $n * $times };
declare function m:german($n) { format-number($n, "#.###,00", "m:de") };
declare %private function m:secret() { 0 };
"##;

#[test]
fn load_xquery_module_returns_variables_and_functions() {
    let source = || Some(Source(vec![("urn:m", LOADED)]));
    let q = r#"let $m := load-xquery-module("urn:m")
        let $f := $m("functions")
        return (
          $m("variables")(QName("urn:m", "size")),
          map:size($m("variables")),
          $f(QName("urn:m", "double"))(1)(21),
          $f(QName("urn:m", "double"))(2)(5, 3),
          $m("variables")(QName("urn:m", "twice"))(4),
          $f(QName("urn:m", "german"))(1)(1234.5),
          map:contains($f, QName("urn:m", "secret"))
        )"#;
    assert_eq!(
        run_loading(q, source()).unwrap(),
        "3 2 42 15 8 1.234,50 false"
    );
    let q = r#"load-xquery-module("urn:m", map {
          "variables": map { QName("urn:m", "size"): 7 } })("variables")(QName("urn:m", "size"))"#;
    assert_eq!(run_loading(q, source()).unwrap(), "7");
    let q = r#"load-xquery-module("urn:m", map {
          "variables": map { QName("urn:m", "size"): "seven" } })"#;
    assert_eq!(code(run_loading(q, source())), "err:FOQM0005");
}

#[test]
fn load_xquery_module_errors() {
    let source = || {
        Some(Source(vec![
            ("urn:m", LOADED),
            (
                "urn:bad",
                "module namespace b = 'urn:bad'; declare function b:f() { $undeclared };",
            ),
        ]))
    };
    assert_eq!(
        code(run_loading(r#"load-xquery-module("")"#, source())),
        "err:FOQM0001"
    );
    assert_eq!(
        code(run_loading(r#"load-xquery-module("urn:none")"#, source())),
        "err:FOQM0002"
    );
    // Without a host source the function is switched off.
    assert_eq!(
        code(run_loading(r#"load-xquery-module("urn:m")"#, None)),
        "err:FOQM0006"
    );
    assert_eq!(
        code(run_loading(r#"load-xquery-module("urn:bad")"#, source())),
        "err:FOQM0003"
    );
    assert_eq!(
        code(run_loading(
            r#"load-xquery-module("urn:m", map { "xquery-version": 4.5 })"#,
            source()
        )),
        "err:FOQM0006"
    );
}
