//! Which filter predicates the evaluator may answer from a hash index of
//! the filter's input (`keyed_predicate`), which inputs give the same
//! items again (`repeatable`), and which `where` clauses become such
//! predicates.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{
    Clause, FunctionFacts, Op, OpKind, Reads, any_operator, keyed_predicate, lower, position_free,
    repeatable,
};
use urdr_xq_syntax::{Language, Version};

fn plan(q: &str) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap()
}

fn facts(plan: &Op) -> FunctionFacts {
    match &plan.kind {
        OpKind::Program { functions, .. } => FunctionFacts::of(functions),
        _ => FunctionFacts::default(),
    }
}

/// Whether a filter of the query has a keyed predicate.
fn keyed(q: &str) -> bool {
    let plan = plan(q);
    let functions = facts(&plan);
    any_operator(&plan, &|o| {
        matches!(&o.kind, OpKind::Filter { predicate, .. }
            if keyed_predicate(predicate, &functions).is_some())
    })
}

const TRACKS: &str = "declare variable $t := //track;";

#[test]
fn keys_that_depend_only_on_the_item() {
    for q in [
        "for $a in ('x', 'y') return $t[artist = $a]",
        "for $a in ('x', 'y') return $t[$a = artist]",
        "for $a in ('x', 'y') return $t[@id = $a]",
        "for $a in ('x', 'y') return $t[string(.) = $a]",
        "for $a in ('x', 'y') return $t[lower-case(artist) = $a]",
        "for $a in ('x', 'y') return $t[artist[1] = $a]",
        "for $a in ('x', 'y') return $t[position() = $a]",
        "for $a in //a return $t[artist = $a/name]",
        "declare function local:k($n) { $n/key[. = 'Artist']/following-sibling::*[1] };
         for $a in ('x', 'y') return $t[local:k(.) = $a]",
        "declare function local:f($n) { if ($n) then local:f($n/..) else 'x' };
         for $a in ('x', 'y') return $t[local:f(.) = $a]",
    ] {
        assert!(keyed(&format!("{TRACKS} {q}")), "{q}");
    }
}

#[test]
fn other_predicates_are_tested_item_by_item() {
    for q in [
        // Not `=`.
        "for $a in ('x', 'y') return $t[artist != $a]",
        "for $a in ('x', 'y') return $t[artist eq $a]",
        "for $a in ('x', 'y') return $t[artist < $a]",
        // The key uses a local variable, which may change.
        "for $a in ('x', 'y') return $t[artist[. = $a] = 'x']",
        "for $a in ('x', 'y') return $t[concat(artist, $a) = 'x']",
        // The probe reads the focus.
        "for $a in ('x', 'y') return $t[artist = title]",
        "for $a in ('x', 'y') return $t[artist = $a || .]",
        // Side effects or code the walk cannot see.
        "for $a in ('x', 'y') return $t[trace(artist) = $a]",
        "for $a in ('x', 'y') return $t[artist = trace($a)]",
        "declare variable $f := function($n) { $n/artist };
         for $a in ('x', 'y') return $t[$f(.) = $a]",
        "declare variable $f := function($n) { $n/artist };
         for $a in ('x', 'y') return $t[for-each(., $f) = $a]",
        "declare function local:k($n) { trace($n/artist) };
         for $a in ('x', 'y') return $t[local:k(.) = $a]",
        "declare function local:k($n) external;
         for $a in ('x', 'y') return $t[local:k(.) = $a]",
    ] {
        assert!(!keyed(&format!("{TRACKS} {q}")), "{q}");
    }
}

/// What the query's body reads, if it gives the same items again.
fn reads(q: &str) -> Option<Reads> {
    let plan = plan(q);
    let functions = facts(&plan);
    let body = match &plan.kind {
        OpKind::Program { body, .. } => body,
        _ => &plan,
    };
    repeatable(body, &[], &functions)
}

#[test]
fn inputs_that_give_the_same_items_again() {
    let focus = |q: &str| reads(q).unwrap_or_else(|| panic!("{q}")).focus;
    // Paths from the context item read it.
    for q in [
        "//track",
        "/a/b[@n = 'x']/c",
        "(//a)[position() < 3]",
        "a/b[last()]",
        "root(.)//a",
        "string(.)",
        "declare function local:f($n) { $n//b }; local:f(.)",
        "declare function local:f($n) { if ($n) then local:g($n/..) else $n };
         declare function local:g($n) { local:f($n) };
         local:g(.)",
    ] {
        assert!(focus(q), "{q}");
    }
    // Documents, global variables and the date are the same all run.
    for q in [
        "doc('a.xml')//p",
        "collection('c')/a[@n = current-date()]",
        "declare variable $g := <a><b/></a>; $g/b",
        "(1 to 100)[. mod 2 = 0]",
        "for $x in doc('a.xml')//a where $x/@n return $x/b",
    ] {
        assert!(!focus(q), "{q}");
    }
    // Local variables are listed, also those the expression binds.
    assert_eq!(
        reads("for $x in //a let $y := $x/b return $y/c")
            .unwrap()
            .locals
            .len(),
        2
    );
}

#[test]
fn inputs_that_may_differ_each_time() {
    for q in [
        // New nodes.
        "<a><b/></a>/b",
        "document { <a/> }//a",
        "//a/(attribute n { 1 })",
        "//a ! text { . }",
        "parse-xml('<a/>')//a",
        "analyze-string('a', 'a')//*",
        "json-to-xml('[1]')//*",
        "declare function local:f() { <a/> }; local:f()/b",
        // Made in a function that another calls, or that calls itself
        // through another.
        "declare function local:f() { local:g() }; declare function local:g() { <a/> }; local:f()/b",
        "declare function local:f($n) { if ($n) then local:g($n/..) else () };
         declare function local:g($n) { (local:f($n), <a/>) };
         local:f(.)",
        "declare function local:g($n) { (local:f($n), <a/>) };
         declare function local:f($n) { if ($n) then local:g($n/..) else () };
         local:f(.)",
        // Effects, and code the plan cannot see.
        "trace(//a)",
        "declare function local:f($n) { local:g($n) }; declare function local:g($n) { trace($n) }; local:f(.)",
        "declare function local:f($n) external; local:f(.)",
        "declare variable $f := function($n) { $n }; $f(.)",
        "random-number-generator()?number",
        // The context position and size.
        "position()",
        "(1 to last())",
    ] {
        assert!(reads(q).is_none(), "{q}");
    }
}

#[test]
fn predicates_that_ignore_positions() {
    let free = |predicate: &str| {
        let plan = plan(&format!("//a[{predicate}]"));
        any_operator(&plan, &|o| {
            matches!(&o.kind, OpKind::AxisStep { predicates, .. }
                if predicates.first().is_some_and(position_free))
        })
    };
    for p in [
        "@n = 'x'",
        "b",
        "b/c",
        "not(b)",
        "b[1]",
        "b[last()] = 'x'",
        "exists(b) and @n",
    ] {
        assert!(free(p), "{p}");
    }
    for p in [
        "1",
        "last()",
        "position() = 2",
        "position() = last() and b",
        "count(b)",
        "string(@n)",
        "if (b) then 1 else 2",
    ] {
        assert!(!free(p), "{p}");
    }
}

/// Whether the query's plan keeps a `where` clause, and whether it has
/// a filter.
fn where_and_filter(q: &str) -> (bool, bool) {
    let plan = plan(q);
    let has_where = any_operator(&plan, &|o| {
        matches!(&o.kind, OpKind::Flwor { clauses, .. }
            if clauses.iter().any(|c| matches!(c, Clause::Where(_))))
    });
    let has_filter = any_operator(&plan, &|o| matches!(o.kind, OpKind::Filter { .. }));
    (has_where, has_filter)
}

#[test]
fn joins_in_where_clauses_become_predicates() {
    for q in [
        "for $a in //a, $b in //b where $b/@n = $a/@n return $b",
        "for $a in //a, $b in //b where $a/@n = $b/@n return $b",
        "for $a in //a return for $b in //b where string($b/@n) = $a return $b",
        "declare function local:k($n) { $n/@n }; for $a in //a, $b in //b where local:k($b) = $a return $b",
        "for $b in //b where $b = 'x' return $b",
    ] {
        assert_eq!(where_and_filter(q), (false, true), "{q}");
    }
    // The rest of an `and` stays.
    assert_eq!(
        where_and_filter(
            "for $a in //a, $b in //b where $b/c and $b/@n = $a/@n and $a/d return $b"
        ),
        (true, true)
    );
}

#[test]
fn other_where_clauses_stay() {
    for q in [
        // Not `=`, or both sides or neither mention the variable.
        "for $a in //a, $b in //b where $b/@n eq $a/@n return $b",
        "for $a in //a, $b in //b where $b/@n != $a/@n return $b",
        "for $a in //a, $b in //b where $b/@n = $b/@m return $b",
        "for $a in //a, $b in //b where $a/@n = 'x' return $b",
        "for $a in //a, $b in //b where $b/@n = $a/@n or $b/c return $b",
        // The `for` binds more than the variable.
        "for $a in //a, $b at $i in //b where $b/@n = $a/@n return $b",
        "for $a in //a, $b allowing empty in //b where $b/@n = $a/@n return $b",
        "for $a in //a, $b as element() in //b where $b/@n = $a/@n return $b",
        // Another clause stands between.
        "for $a in //a, $b in //b let $c := $b/c where $b/@n = $a/@n return $c",
        "for $a in //a let $b := //b where $b/@n = $a/@n return $b",
        // The variable where the context item is another one.
        "for $a in //a, $b in //b where //c[@n = $b/@n]/@m = $a/@n return $b",
        "for $a in //a, $b in //b where (1 ! $b/@n) = $a/@n return $b",
        "for $a in //a, $b in //b where $a/c/d[. is $b]/@n = 'x' return $b",
        "for $a in //a, $b in //b where function() { $b/@n }() = $a/@n return $b",
        // A side reads the context item of the whole expression.
        "for $a in //a, $b in //b where $b/@n = @n return $b",
        "for $a in //a, $b in //b where ($b, .)/@n = $a/@n return $b",
        "for $a in //a, $b in //b where $b/@n = string() return $b",
    ] {
        assert!(where_and_filter(q).0, "{q}");
    }
}
