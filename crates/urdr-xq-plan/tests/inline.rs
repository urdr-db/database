//! Variables bound to `fn:doc` and `fn:collection` calls, and to paths
//! from them, are seen through by the index hooks: written through a
//! variable, a path plans as it does written out.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{Op, explain, index_scans, lower, use_path_index};
use urdr_xq_syntax::{Language, Version};

fn plan(q: &str) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    use_path_index(lower(&module).unwrap())
}

/// The paths of the plan's index scans that start at a document source.
fn scans(q: &str) -> Vec<String> {
    let plan = plan(q);
    index_scans(&plan)
        .iter()
        .filter(|s| s.source.is_some())
        .map(|s| s.path.text())
        .collect()
}

#[test]
fn bound_sources_plan_as_written_out() {
    for q in [
        "let $c := collection('db/c') return $c//lemma",
        "let $c := collection('db/c') return $c/descendant::lemma",
        "let $c := collection('db/c') return ($c)//lemma",
        "let $a := collection('db/c') let $c := $a return $c//lemma",
        "let $c := collection('db/c') return let $d := $c return $d//lemma",
        "let $c as document-node()* := collection('db/c') return $c//lemma",
        "let $c as node()* := collection('db/c') return $c//lemma",
        "declare variable $c := collection('db/c'); $c//lemma",
        "declare variable $u external; let $c := collection($u) return $c//lemma",
        "declare function local:f($c) { $c//lemma }; local:f(collection('db/c'))",
        "declare function local:f($c as node()*) { $c//lemma }; local:f(collection('db/c'))",
        "for $d in collection('db/c') return $d//lemma",
        "let $l := collection('db/c')//lemma return $l",
        "let $c := collection('db/c') let $l := $c//lemma return count($l)",
    ] {
        assert_eq!(scans(q), ["//lemma"], "{q}");
    }
    for q in [
        "let $d := doc('db/c/a.xml') return $d/dict/entry",
        "let $d as document-node()? := doc('db/c/a.xml') return $d/dict/entry",
    ] {
        assert_eq!(scans(q), ["/dict/entry"], "{q}");
    }
    assert_eq!(
        scans("let $c := collection('db/c') return $c//lemma | $c//example"),
        ["//lemma", "//example"]
    );
    // The value predicate's operand, bound to a literal, keys the scan.
    let p = explain(&plan(
        "let $c := collection('db/c') let $w := 'voda' return $c//lemma[. = $w]",
    ));
    assert!(p.contains("Value-index . equal to"), "{p}");
}

#[test]
fn functions_get_a_copy_per_source() {
    // Calls with the same arguments share a copy; the recursive call
    // in a copy gets one more (its count is not a literal), which calls
    // itself, so the copying ends.
    let q = "declare function local:f($c, $n) { \
               if ($n = 0) then $c//lemma else local:f($c, $n - 1) }; \
             local:f(collection('db/c'), 2), local:f(collection('db/c'), 2)";
    let p = explain(&plan(q));
    assert!(p.starts_with("Program (3 functions)"), "{p}");
    assert!(p.contains("UserCall #1/0\n    UserCall #1/0"), "{p}");
    assert_eq!(scans(q), ["//lemma", "//lemma"]);
    // A different source gets its own copy.
    let q = "declare function local:f($c) { $c//lemma }; \
             local:f(collection('db/c')), local:f(collection('db/d'))";
    assert!(explain(&plan(q)).starts_with("Program (3 functions)"));
    assert_eq!(scans(q), ["//lemma", "//lemma"]);
}

/// A source used on its own where it would be evaluated again and again
/// stays in its variable, which holds the documents once; the paths
/// from it still use the index.
#[test]
fn sources_used_on_their_own_in_loops_stay() {
    for q in [
        "let $c := collection('db/c') for $i in 1 to 3 return (count($c), $c//lemma)",
        "declare variable $c := collection('db/c'); \
         for $i in 1 to 3 return (count($c), $c//lemma)",
        "declare function local:f($c) { for $i in 1 to 3 return (count($c), $c//lemma) }; \
         local:f(collection('db/c'))",
    ] {
        let p = explain(&plan(q));
        assert_eq!(scans(q), ["//lemma"], "{q}\n{p}");
        assert!(p.contains("Call fn:count#1\n"), "{q}\n{p}");
        assert!(
            !p.contains("Call fn:count#1\n          Call fn:collection"),
            "{q}\n{p}"
        );
    }
    // Used on its own once, outside a loop, the source goes in.
    let p = explain(&plan(
        "let $c := collection('db/c') return (count($c), $c//lemma)",
    ));
    assert!(!p.contains("Let $c"), "{p}");
}

#[test]
fn bindings_that_must_stay_stay() {
    for (q, kept) in [
        // A type that some value might not match must still be checked.
        (
            "let $c as element()* := collection('db/c') return $c//lemma",
            "Let $c",
        ),
        (
            "let $c as document-node() := collection('db/c') return $c//lemma",
            "Let $c",
        ),
        (
            "declare function local:f($c as element()*) { $c//lemma }; \
             local:f(collection('db/c'))",
            "UserCall #0/1",
        ),
        // `group by` regroups the variable.
        (
            "for $i in (1, 2) let $c := collection('db/c') group by $k := $i \
             return count($c)",
            "Let $c",
        ),
        // A path used twice, or in a loop, would run more than once.
        (
            "let $l := collection('db/c')//lemma return ($l, $l)",
            "Let $l",
        ),
        (
            "let $l := collection('db/c')//lemma for $i in (1, 2) return $l",
            "Let $l",
        ),
        (
            "let $l := collection('db/c')//lemma return (1, 2)[$l]",
            "Let $l",
        ),
        // Each document searched on its own scores on its own.
        (
            "for $d in collection('db/c') return ft:search($d//lemma, 'x')",
            "For $d",
        ),
        (
            "for $d at $i in collection('db/c') return $d//lemma",
            "For $d",
        ),
    ] {
        let p = explain(&plan(q));
        assert!(p.contains(kept), "{q}\n{p}");
    }
}
