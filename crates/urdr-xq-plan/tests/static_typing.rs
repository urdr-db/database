//! The static typing feature: `check_static_types` raises type errors
//! pessimistically, from the inferred static types.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{check_static_types, lower};
use urdr_xq_syntax::{Language, Version};

/// The error code static typing raises for `q`, or `None`.
fn check(q: &str) -> Option<&'static str> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    let plan = lower(&module).unwrap();
    check_static_types(&plan).err().map(|e| e.code)
}

#[test]
fn well_typed_queries_pass() {
    for q in [
        "1 + 2",
        "for $x in (1, 2, 3) where $x gt 1 return $x * 2",
        "let $s := 'a' return upper-case($s)",
        "fn:filter(1 to 10, function($x as item()) as xs:boolean { exists($x) })",
        "<a><b/></a>/b",
        "count(/descendant::x)",
        "abs(<a>1</a>)",
        "if (current-date() lt xs:date('2000-01-01')) then 1 else 2.5",
        "sum((1, 2.5))",
        "avg(('a', 1))",
        "declare function local:f($x as xs:string) as xs:string { $x }; local:f('a')",
        // Unknown types raise nothing.
        "let $m := map { 'a': 1 } return $m?a + 1",
    ] {
        assert_eq!(check(q), None, "{q}");
    }
}

#[test]
fn argument_types() {
    // A string where a number is expected.
    assert_eq!(
        check("for $v in ('a', 'b') return abs($v)"),
        Some("XPTY0004")
    );
    // A choice of an empty sequence and a string where one string is
    // needed.
    assert_eq!(
        check("fn:QName('u', if (current-date() lt xs:date('2000-01-01')) then () else 'a')"),
        Some("XPTY0004")
    );
    assert_eq!(check("fn:QName((), 'a')"), None);
    assert_eq!(
        check(
            "fn:codepoints-to-string(if (current-date() lt xs:date('2000-01-01')) then 'x' else 1)"
        ),
        Some("XPTY0004")
    );
    // A value that is not a function where a function is expected.
    assert_eq!(check("fn:filter((), fn:true())"), Some("XPTY0004"));
    // A function whose result may be empty where a boolean is required.
    assert_eq!(
        check("fn:filter(1 to 10, function($a) { if ($a eq 100) then () else true() })"),
        Some("XPTY0004")
    );
    // Parameter types are contravariant.
    assert_eq!(
        check("fn:filter(('1', '2'), function($a as xs:integer) as xs:boolean { $a eq 1 })"),
        Some("XPTY0004")
    );
    assert_eq!(
        check("declare function local:f($x as xs:integer) { $x }; local:f('a')"),
        Some("XPTY0004")
    );
}

#[test]
fn operators() {
    assert_eq!(
        check("for $v in ('a', 'b') return $v + 1"),
        Some("XPTY0004")
    );
    assert_eq!(check("let $v := (1, 2) return $v * 2"), Some("XPTY0004"));
    assert_eq!(
        check("let $v := ('a', 'b') return $v eq 'a'"),
        Some("XPTY0004")
    );
    assert_eq!(check("'a' lt 1"), Some("XPTY0004"));
    assert_eq!(check("('a', 'b') = 1"), Some("XPTY0004"));
    assert_eq!(check("<a/> = 1"), None);
    // Effective boolean values.
    assert_eq!(
        check("let $v := ('a', 'b') return boolean($v)"),
        Some("XPTY0004")
    );
    assert_eq!(
        check("let $v := ('a', 'b') return not($v)"),
        Some("XPTY0004")
    );
    assert_eq!(check("if ((<a/>, 1)) then 1 else 2"), Some("XPTY0004"));
    assert_eq!(check("if ((<a/>, <b/>)) then 1 else 2"), None);
}

#[test]
fn declared_variable_types() {
    assert_eq!(
        check("let $p as processing-instruction(a) := (//processing-instruction(a))[1] return $p"),
        Some("XPTY0004")
    );
    assert_eq!(
        check(
            "for $p in //processing-instruction(b) let $q as processing-instruction(a) := $p return $q"
        ),
        Some("XPTY0004")
    );
    assert_eq!(
        check("let $p as processing-instruction(a)? := (//processing-instruction(a))[1] return $p"),
        None
    );
}

#[test]
fn empty_axis_steps() {
    for q in [
        "count(//a/self::b)",
        "count(//a/@x/self::*)",
        "count(//a/@x/self::y)",
        "count(//a/text()/self::*)",
        "count(//a/@x/descendant-or-self::*)",
        "count(/attribute::*)",
        "count(/..)",
        "count(/self::*)",
        "count(//a/@x/child::node())",
        "count(//text()/@x)",
    ] {
        assert_eq!(check(q), Some("XPST0005"), "{q}");
    }
    for q in [
        "count(//a/self::a)",
        "count(//a/@x/self::attribute())",
        "count(//a/@x/self::node())",
        "count(//a/..)",
        "count(/self::document-node())",
    ] {
        assert_eq!(check(q), None, "{q}");
    }
}

/// The error code static typing raises for the updating query `q`, or
/// `None`.
fn check_update(q: &str) -> Option<&'static str> {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.update = true;
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    let plan = lower(&module).unwrap();
    check_static_types(&plan).err().map(|e| e.code)
}

#[test]
fn well_typed_updates_pass() {
    for q in [
        "insert nodes (attribute a {1}, <b/>, 'text') into <a/>",
        "insert node <b/> after <a><c/></a>/c[1]",
        "insert node attribute a {1} into document { <a/> }/a[1]",
        "delete nodes <a><b/><b/></a>/b",
        "replace node <a><b/></a>/b[1] with (<c/>, 'text')",
        "replace node <a b='1'/>/@b[1] with attribute c {2}",
        "replace value of node <a/> with 'x'",
        "rename node <a/> as 'b'",
        "rename node <a b='1'/>/@b[1] as xs:QName('c')",
        "copy $c := <a/> modify delete node $c/b return $c",
    ] {
        assert_eq!(check_update(q), None, "{q}");
    }
}

#[test]
fn update_operand_types() {
    let more = "(<a/>, <b/>)";
    // An attribute after another node.
    assert_eq!(
        check_update("insert nodes (<b/>, attribute a {1}) into <a/>"),
        Some("XUTY0004")
    );
    assert_eq!(
        check_update("declare variable $n as node()* external; insert nodes $n into <a/>"),
        Some("XUTY0004")
    );
    // Targets that may be more than one node, or of the wrong kind.
    assert_eq!(
        check_update(&format!("insert node <b/> into {more}")),
        Some("XUTY0005")
    );
    assert_eq!(
        check_update("insert node <b/> into <a b='1'/>/@b[1]"),
        Some("XUTY0005")
    );
    assert_eq!(
        check_update("insert node attribute a {1} into document { <a/> }"),
        Some("XUTY0022")
    );
    assert_eq!(
        check_update("declare variable $n as node() external; insert node <b/> after $n"),
        Some("XUTY0006")
    );
    assert_eq!(check_update("delete node 'a'"), Some("XUTY0007"));
    assert_eq!(
        check_update(&format!("replace node {more} with <c/>")),
        Some("XUTY0008")
    );
    assert_eq!(
        check_update(&format!("replace value of node {more} with 'x'")),
        Some("XUTY0008")
    );
    // Replacements of the wrong kind.
    assert_eq!(
        check_update("replace node <a><b/></a>/b[1] with attribute c {1}"),
        Some("XUTY0010")
    );
    assert_eq!(
        check_update("replace node <a b='1'/>/@b[1] with <c/>"),
        Some("XUTY0011")
    );
    assert_eq!(
        check_update("rename node <a><!--c--></a>/comment()[1] as 'b'"),
        Some("XUTY0012")
    );
    assert_eq!(
        check_update("rename node <a/> as xs:duration('P1M')"),
        Some("XPTY0004")
    );
    // A copy source that is not exactly one node.
    assert_eq!(
        check_update(&format!("copy $c := {more} modify () return $c")),
        Some("XUTY0013")
    );
    assert_eq!(
        check_update("copy $c := 'a' modify () return $c"),
        Some("XUTY0013")
    );
}
