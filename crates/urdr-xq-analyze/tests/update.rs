//! Static rules of the XQuery Update Facility 3.0 (U-01).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{ModuleResolver, NoModules, StaticContext, analyze_query};
use urdr_xq_syntax::{Language, Version};

fn xu() -> StaticContext {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.update = true;
    ctx
}

fn ok(q: &str) {
    if let Err(e) = analyze_query(q, &xu(), &NoModules) {
        panic!("{q}: {e}");
    }
}

fn code(q: &str) -> &'static str {
    match analyze_query(q, &xu(), &NoModules) {
        Ok(_) => panic!("{q}: no error"),
        Err(e) => e.code(),
    }
}

#[test]
fn basic_updating_expressions() {
    ok("declare variable $x external; insert node <a/> into $x");
    ok("declare variable $x external; delete nodes $x//b");
    ok("declare variable $x external; replace value of node $x with 'v'");
    ok("declare variable $x external; rename node $x as 'y'");
    // Their operands must be simple.
    assert_eq!(
        code("declare variable $x external; insert node (delete node $x) into $x"),
        "XUST0001"
    );
    assert_eq!(
        code("declare variable $x external; delete node (delete node $x)"),
        "XUST0001"
    );
    assert_eq!(
        code("declare variable $x external; rename node $x as (delete node $x)"),
        "XUST0001"
    );
}

#[test]
fn where_updating_expressions_may_stand() {
    ok("declare variable $x external; (delete node $x, rename node $x as 'y', ())");
    ok("declare variable $x external; if ($x) then delete node $x else ()");
    ok("declare variable $x external; for $y in $x where $y return delete node $y");
    ok(
        "declare variable $x external; typeswitch ($x) case element() return delete node $x default return error()",
    );
    ok("declare variable $x external; switch (1) case 1 return delete node $x default return ()");
    ok("declare variable $x external; try { delete node $x } catch * { () }");
    // A simple and an updating expression cannot be mixed.
    assert_eq!(
        code("declare variable $x external; (delete node $x, 1)"),
        "XUST0001"
    );
    assert_eq!(
        code("declare variable $x external; if ($x) then delete node $x else 1"),
        "XUST0001"
    );
    assert_eq!(
        code("declare variable $x external; try { delete node $x } catch * { 1 }"),
        "XUST0001"
    );
    // Nor stand where a value is needed.
    for q in [
        "declare variable $x external; count(delete node $x)",
        "declare variable $x external; $x[delete node $x]",
        "declare variable $x external; for $y in delete node $x return $y",
        "declare variable $x external; if (delete node $x) then () else ()",
        "declare variable $x external; <a>{ delete node $x }</a>",
        "declare variable $x external; let $y := delete node $x return ()",
        "declare variable $x external; $x/(delete node .)",
        "declare variable $x external; (delete node $x) + 1",
    ] {
        assert_eq!(code(q), "XUST0001", "{q}");
    }
}

#[test]
fn copy_modify() {
    ok("copy $c := <a><b/></a> modify delete node $c/b return $c");
    ok("copy $c := <a/>, $d := $c modify () return $d");
    ok("<a/> transform with { insert node <b/> into . }");
    ok("<a/> transform with {}");
    // The copy expression itself is simple.
    ok("count(copy $c := <a/> modify () return $c)");
    // `modify` must be updating or vacuous; the rest simple.
    assert_eq!(code("copy $c := <a/> modify $c return $c"), "XUST0002");
    assert_eq!(code("<a/> transform with { 1 }"), "XUST0002");
    assert_eq!(
        code("copy $c := <a/> modify () return delete node $c"),
        "XUST0001"
    );
    assert_eq!(
        code("declare variable $x external; copy $c := (delete node $x) modify () return $c"),
        "XUST0001"
    );
    // Copies are in scope in later copies, `modify` and `return`.
    assert_eq!(code("copy $c := $c modify () return 1"), "XPST0008");
    assert_eq!(code("(copy $c := <a/> modify () return 1), $c"), "XPST0008");
}

#[test]
fn updating_functions() {
    ok("declare updating function local:f($n) { delete node $n }; local:f(<a/>)");
    ok("declare %updating function local:f($n) { () }; local:f(<a/>)");
    ok("declare %updating function local:f($n) external; 1");
    ok("declare %simple function local:f() { 1 }; local:f()");
    ok("declare updating function local:f($n) { delete node $n }; (local:f(<a/>), local:f(<b/>))");
    ok("declare updating function local:f($n) { delete node $n }; <a/> => local:f()");
    // The body of an updating function must be updating or vacuous...
    assert_eq!(
        code("declare updating function local:f() { 1 }; ()"),
        "XUST0002"
    );
    // ...and that of any other function simple.
    assert_eq!(
        code("declare function local:f($n) { delete node $n }; ()"),
        "XUST0001"
    );
    // A call of an updating function is updating.
    assert_eq!(
        code("declare updating function local:f($n) { delete node $n }; count(local:f(<a/>))"),
        "XUST0001"
    );
    // Partial application makes a function item, a value.
    ok("declare updating function local:f($n) { delete node $n }; count(local:f(?))");
    assert_eq!(
        code(
            "declare updating function local:f() { () } ; declare updating function local:g() as empty-sequence() { () }; 1"
        ),
        "XUST0028"
    );
    assert_eq!(
        code("declare %updating %simple function local:f() { () }; 1"),
        "XUST0033"
    );
    assert_eq!(
        code("declare updating %updating function local:f() { () }; 1"),
        "XUST0033"
    );
    assert_eq!(code("declare %updating variable $v := 1; 1"), "XUST0032");
    assert_eq!(
        code("declare variable $x external; declare variable $v := delete node $x; 1"),
        "XUST0001"
    );
}

#[test]
fn inline_functions_and_invoke() {
    ok("let $f := %updating function($n) { delete node $n } return invoke updating $f(<a/>)");
    ok("let $f := %updating function($n) { () } return $f");
    ok("declare variable $f as %updating function(*) external; invoke updating $f()");
    assert_eq!(
        code("let $f := %updating function($n) { $n } return 1"),
        "XUST0002"
    );
    assert_eq!(
        code("let $f := function($n) { delete node $n } return 1"),
        "XUST0001"
    );
    assert_eq!(
        code("declare variable $f external; count(invoke updating $f())"),
        "XUST0001"
    );
}

#[test]
fn revalidation() {
    ok("declare revalidation skip; 1");
    assert_eq!(code("declare revalidation strict; 1"), "XUST0026");
    assert_eq!(code("declare revalidation lax; 1"), "XUST0026");
    assert_eq!(
        code("declare revalidation skip; declare revalidation skip; 1"),
        "XUST0003"
    );
}

#[test]
fn libraries() {
    struct Lib;
    impl ModuleResolver for Lib {
        fn resolve(&self, namespace: &str, _: &[String]) -> Vec<String> {
            match namespace {
                "urn:lib" => vec![
                    "module namespace l = 'urn:lib';
                     declare updating function l:drop($n) { delete node $n };"
                        .to_owned(),
                ],
                "urn:bad" => vec![
                    "module namespace b = 'urn:bad';
                     declare function b:drop($n) { delete node $n };"
                        .to_owned(),
                ],
                _ => Vec::new(),
            }
        }
    }
    let ctx = xu();
    analyze_query(
        "import module namespace l = 'urn:lib'; l:drop(<a/>)",
        &ctx,
        &Lib,
    )
    .unwrap();
    let e = analyze_query(
        "import module namespace l = 'urn:lib'; count(l:drop(<a/>))",
        &ctx,
        &Lib,
    )
    .unwrap_err();
    assert_eq!(e.code(), "XUST0001");
    let e = analyze_query("import module namespace b = 'urn:bad'; 1", &ctx, &Lib).unwrap_err();
    assert_eq!(e.code(), "XUST0001");
    assert_eq!(e.module(), Some("urn:bad"));
}

#[test]
fn annotations_need_the_feature() {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let e = analyze_query(
        "declare %updating function local:f() { () }; 1",
        &ctx,
        &NoModules,
    )
    .unwrap_err();
    assert_eq!(e.code(), "XQST0045");
}

#[test]
fn document_functions() {
    ok("urdr:delete-document('db/c/a.xml')");
    ok("urdr:rename-document('db/c/a.xml', 'db/c/b.xml'), put(<a/>, 'db/c/a.xml')");
    assert_eq!(code("urdr:delete-document('a', 'b')"), "XPST0017");
    assert_eq!(code("(urdr:delete-document('a'), 1)"), "XUST0001");
    // They are updating, and exist only with the Update feature; and the
    // namespace is Urdr's own.
    let plain = StaticContext::new(Language::XQuery, Version::V3_1);
    let e = analyze_query("urdr:delete-document('a')", &plain, &NoModules).unwrap_err();
    assert_eq!(e.code(), "XPST0017");
    assert_eq!(
        code("declare function urdr:f() { 1 }; urdr:f()"),
        "XQST0045"
    );
}
