//! What a query needs of the document of its context item (decision
//! `context-reads`).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{
    ContextUse, KeyKind, Op, OpKind, RangeField, RangeIndexSpec, context_scans, context_use, lower,
    use_path_index, use_range_indexes,
};
use urdr_xq_syntax::{Language, Version};

fn plan(q: &str) -> Op {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.update = true;
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    use_path_index(lower(&module).unwrap())
}

#[test]
fn a_query_that_only_scans_does_not_read_its_context_item() {
    for q in [
        "//entry[@id = 'e5']",
        "//entry[@id = 'e5']/lemma[. = 'x'][2]/string()",
        "for $e in //entry[@id = 'e5'] order by $e/@n return <x>{$e/lemma, position()}</x>",
        "//entry[@id = 'e5'] ! (., @n, ?a)",
        "delete node //entry[@id = 'e5']",
        "copy $c := //entry[@id = 'e5'] modify delete node $c/lemma return $c",
        "//entry[@id = 'e5'] transform with { delete node ./lemma }",
        "declare variable $e := //entry[@id = 'e5']; $e/lemma",
        "declare variable $e := //entry[@id = 'e5']; <a><b/></a>/b/$e",
        "declare function local:f($n) { $n/lemma }; local:f(//entry[@id = 'e5'])",
        "collection('d/c')//entry[@id = 'e5']/lemma",
        "1 + 1",
    ] {
        assert_eq!(context_use(&plan(q)), ContextUse::default(), "{q}");
    }
}

#[test]
fn a_query_that_looks_at_its_context_item_reads_it() {
    for q in [
        ".",
        "/",
        "entry[@id = 'e5']",
        "@n",
        "?a",
        "string()",
        "(//entry[@id = 'e5'], .)",
        "//entry[@id = 'e5'] ! 1, name(.)",
        "root()//entry",
        "/text()",
        ". ! 1",
        ".[1]",
        "for $x in 1 to 3 return .",
        "if (true()) then 1 else .",
        "try { 1 } catch * { . }",
        "<a>{.}</a>",
        "map { 'a': . }",
        "count#1(.)",
        "string#0",
        "declare variable $x := .; <a/>/$x",
        "declare variable $x external := string(.); 1 ! $x",
        "declare variable $x external := string(.); doc($x)//entry",
        "declare variable $x external := string(.); //entry[@id = $x]",
        "declare context item as document-node() external; //entry",
        ". transform with { delete node lemma }",
    ] {
        assert!(context_use(&plan(q)).read, "{q}");
    }
}

#[test]
fn a_scan_from_another_context_item_is_told_apart() {
    for (q, inner) in [
        ("//entry[@id = 'e5'][//lemma]", true),
        ("doc('a')//x/(//y)", true),
        ("doc('a')//x[count(//y) = 1]", true),
        ("(1, 2) ! //y", true),
        ("<a/> transform with { insert node //y into . }", true),
        ("declare function local:f() { //y }; local:f()", true),
        ("(//x, doc('a')//y)", false),
        ("doc('a')//y[@n = 1], //x", false),
        ("declare variable $y := //y; doc('a')//x/$y", false),
        ("for $x in doc('a')//x return //y[@n = 'z']", false),
    ] {
        assert_eq!(context_use(&plan(q)).inner_scans, inner, "{q}");
    }
}

/// Only the scans the evaluator asks for count, and each needs a result.
#[test]
fn scans_the_host_answered_are_all_the_query_needs() {
    let p = plan("//entry[@n = 5], //lemma, doc('a')//x");
    let ids = |p: &Op, answered: &[usize]| {
        context_scans(p, &|id| answered.contains(&id)).map(|s| s.into_iter().collect::<Vec<_>>())
    };
    assert_eq!(ids(&p, &[0, 1]), Some(vec![0, 1]));
    assert_eq!(ids(&p, &[0]), None);
    assert_eq!(ids(&p, &[]), None);
    let OpKind::IndexScan { path, .. } = plan("//entry").kind else {
        panic!("not a scan");
    };
    let index = RangeIndexSpec {
        name: Arc::from("n"),
        target: path,
        fields: vec![RangeField {
            key: Some(plan("@n")),
            kind: KeyKind::Double,
        }],
    };
    let p = use_range_indexes(p, &[index]);
    // The range scan stands for the path scan it was made of.
    assert_eq!(ids(&p, &[0, 1, 3]), Some(vec![1, 3]));
    assert_eq!(ids(&p, &[1, 3]), Some(vec![1, 3]));
    // Without its result the path scan is asked for.
    assert_eq!(ids(&p, &[0, 1]), Some(vec![0, 1]));
    assert_eq!(ids(&p, &[1]), None);
    assert_eq!(ids(&plan("doc('a')//x"), &[]), Some(vec![]));
}
