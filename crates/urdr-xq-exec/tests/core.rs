//! Evaluator core (P1-03): variables, FLWOR, conditionals, quantifiers,
//! arithmetic, sequence and node operators, types and casts, `switch`,
//! `typeswitch` and `try`/`catch`.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::{Item, NodeHandle};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn eval_in(q: &str, context: Option<Item>) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let dc = DynamicContext {
        context_item: context,
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc)?;
    Ok(seq
        .iter()
        .map(|i| match i {
            Item::Atomic(a) => urdr_xsd_types::to_string(a),
            Item::Node(n) => format!(
                "<{}>",
                n.name()
                    .map(|n| n.local_name().to_owned())
                    .unwrap_or_default()
            ),
            _ => "?".into(),
        })
        .collect::<Vec<_>>()
        .join(" "))
}

/// The result's items as strings, joined by spaces.
fn eval(q: &str) -> String {
    eval_in(q, None).unwrap_or_else(|e| panic!("{q}: {e}"))
}

/// The error code a query raises.
fn error(q: &str) -> String {
    match eval_in(q, None) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

fn doc(xml: &str) -> Item {
    let root: NodeHandle = parse_tree(xml.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    Item::Node(root)
}

#[test]
fn flwor_for_let_where_return() {
    assert_eq!(
        eval("for $x in (1, 2, 3) let $y := $x * 10 where $x ne 2 return $y"),
        "10 30"
    );
    assert_eq!(
        eval("for $x at $i in ('a', 'b') return ($i, $x)"),
        "1 a 2 b"
    );
    assert_eq!(
        eval("for $x in (1, 2), $y in ($x, 10) return $x + $y"),
        "2 11 4 12"
    );
    assert_eq!(
        eval("for $x allowing empty at $i in () return ($i, 'e')"),
        "0 e"
    );
    assert_eq!(eval("for $x in (5, 6) count $c return $c"), "1 2");
}

#[test]
fn flwor_variables_shadow() {
    assert_eq!(
        eval("let $x := 1 return (let $x := 2 return $x, $x)"),
        "2 1"
    );
}

#[test]
fn flwor_order_by() {
    assert_eq!(eval("for $x in (3, 1, 2) order by $x return $x"), "1 2 3");
    assert_eq!(
        eval("for $x in (3, 1, 2) order by $x descending return $x"),
        "3 2 1"
    );
    let empty_key = "for $x in (2, 1) let $k := if ($x = 1) then () else $x order by $k";
    assert_eq!(
        eval(&format!("{empty_key} empty greatest return $x")),
        "2 1"
    );
    assert_eq!(eval(&format!("{empty_key} empty least return $x")), "1 2");
    // Stable: equal keys keep their input order.
    assert_eq!(
        eval("for $p at $i in ('b', 'a', 'c') order by $i mod 2 return $p"),
        "a b c"
    );
    assert_eq!(
        error("for $x in (1, 'a') order by $x return $x"),
        "err:XPTY0004"
    );
}

#[test]
fn flwor_group_by() {
    assert_eq!(
        eval("for $x in (1, 2, 3, 4, 5) group by $odd := $x mod 2 order by $odd return ($odd, $x)"),
        "0 2 4 1 1 3 5"
    );
    assert_eq!(
        eval("for $w in ('a', 'b', 'a') let $n := 1 group by $w return ($w, $n)"),
        "a 1 1 b 1"
    );
    assert_eq!(
        error("for $x in (1, 2) group by $k := ($x, $x) return $k"),
        "err:XPTY0004"
    );
}

#[test]
fn conditionals_and_quantifiers() {
    assert_eq!(eval("if (1 = 1) then 'y' else 'n'"), "y");
    assert_eq!(eval("if (()) then 'y' else 'n'"), "n");
    assert_eq!(eval("some $x in (1, 2, 3) satisfies $x gt 2"), "true");
    assert_eq!(eval("every $x in (1, 2, 3) satisfies $x gt 2"), "false");
    assert_eq!(eval("every $x in () satisfies $x"), "true");
    assert_eq!(
        eval("some $x in (1, 2), $y in (2, 3) satisfies $x + $y = 5"),
        "true"
    );
}

#[test]
fn arithmetic() {
    assert_eq!(eval("1 + 2 * 3"), "7");
    assert_eq!(eval("7 idiv 2, 7 mod 2, -7 idiv 2, -7 mod 2"), "3 1 -3 -1");
    assert_eq!(eval("1 div 4"), "0.25");
    assert_eq!(eval("1 div 3"), "0.333333333333333333");
    assert_eq!(eval("1.5 + 1"), "2.5");
    assert_eq!(eval("1e0 div 0"), "INF");
    assert_eq!(eval("-(3)"), "-3");
    assert_eq!(eval("() + 1"), "");
    assert_eq!(error("1 div 0"), "err:FOAR0001");
    assert_eq!(error("1 idiv 0"), "err:FOAR0001");
    assert_eq!(error("'a' + 1"), "err:XPTY0004");
    assert_eq!(error("(1, 2) + 1"), "err:XPTY0004");
    assert_eq!(eval("9223372036854775807 + 1"), "9223372036854775808");
}

#[test]
fn untyped_operands_are_doubles() {
    let d = doc("<a><n>2</n></a>");
    assert_eq!(eval_in("/a/n + 1", Some(d)).unwrap(), "3");
}

#[test]
fn ranges_concat_and_maps() {
    assert_eq!(eval("1 to 4"), "1 2 3 4");
    assert_eq!(eval("3 to 1"), "");
    assert_eq!(
        eval("9223372036854775807 to 9223372036854775808"),
        "9223372036854775807 9223372036854775808"
    );
    assert_eq!(error("1.5 to 2"), "err:XPTY0004");
    assert_eq!(eval("'a' || 1 || () || 'b'"), "a1b");
    assert_eq!(eval("(1, 2) ! (. * 2)"), "2 4");
}

#[test]
fn node_sets_and_comparisons() {
    let d = doc("<r><a/><b/><c/></r>");
    let q = |s: &str| eval_in(s, Some(d.clone())).unwrap();
    assert_eq!(q("/r/c | /r/a"), "<a> <c>");
    assert_eq!(q("/r/* intersect (/r/b, /r/c)"), "<b> <c>");
    assert_eq!(q("/r/* except /r/b"), "<a> <c>");
    assert_eq!(
        q("/r/a << /r/b, /r/a >> /r/b, /r/a is /r/*[1]"),
        "true false true"
    );
    assert_eq!(q("() is /r/a"), "");
    assert_eq!(
        eval_in("(1, /r/a) | /r/b", Some(d))
            .unwrap_err()
            .prefixed_code(),
        "err:XPTY0004"
    );
}

#[test]
fn types_and_casts() {
    assert_eq!(
        eval("1 instance of xs:integer, 1 instance of xs:string"),
        "true false"
    );
    assert_eq!(
        eval("(1, 2) instance of xs:integer+, () instance of xs:integer?"),
        "true true"
    );
    assert_eq!(eval("(1, 2) treat as xs:integer*"), "1 2");
    assert_eq!(error("'a' treat as xs:integer"), "err:XPDY0050");
    assert_eq!(eval("'12' cast as xs:integer + 1"), "13");
    assert_eq!(eval("() cast as xs:integer?"), "");
    assert_eq!(error("() cast as xs:integer"), "err:XPTY0004");
    assert_eq!(error("'x' cast as xs:integer"), "err:FORG0001");
    assert_eq!(
        eval("'x' castable as xs:integer, '1' castable as xs:integer"),
        "false true"
    );
}

#[test]
fn switch_and_typeswitch() {
    assert_eq!(
        eval("switch (2) case 1 return 'a' case 2 case 3 return 'b' default return 'c'"),
        "b"
    );
    assert_eq!(
        eval("switch (()) case () return 'empty' default return 'c'"),
        "empty"
    );
    assert_eq!(
        eval("switch ('x') case 1 return 'a' default return 'c'"),
        "c"
    );
    assert_eq!(
        eval(
            "typeswitch (1.5) case $i as xs:integer return $i case $d as xs:decimal return $d + 1 default return 0"
        ),
        "2.5"
    );
    assert_eq!(
        eval("typeswitch ('s') case xs:integer | xs:string return 'is' default $v return $v"),
        "is"
    );
}

#[test]
fn try_catch() {
    assert_eq!(eval("try { 1 div 0 } catch * { 'caught' }"), "caught");
    assert_eq!(
        eval("try { 1 div 0 } catch err:FOAR0001 { $err:code }"),
        "err:FOAR0001"
    );
    assert_eq!(
        eval("try { 1 div 0 } catch err:XPTY0004 { 1 } catch * { 2 }"),
        "2"
    );
    assert_eq!(
        error("try { 1 div 0 } catch err:XPTY0004 { 1 }"),
        "err:FOAR0001"
    );
    assert_eq!(eval("try { 1 } catch * { 2 }"), "1");
}

#[test]
fn missing_features_are_never_caught() {
    // A feature that is not implemented must not look like a caught error.
    assert_eq!(
        error("try { xs:date('2020-01-01') - xs:date('2019-01-01') } catch * { 'caught' }"),
        "urdr:NIMP0001"
    );
}

#[test]
fn global_variables_may_refer_forwards() {
    assert_eq!(
        eval("declare variable $x := $y + 3; declare variable $y := 17; $x + 5"),
        "25"
    );
}
