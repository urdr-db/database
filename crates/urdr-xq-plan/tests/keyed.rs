//! Which filter predicates the evaluator may answer from a hash index of
//! the filter's input (`keyed_predicate`).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{Op, OpKind, UserFunction, any_operator, keyed_predicate, lower};
use urdr_xq_syntax::{Language, Version};

fn plan(q: &str) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap()
}

/// Whether a filter of the query has a keyed predicate.
fn keyed(q: &str) -> bool {
    let plan = plan(q);
    let functions: Arc<[UserFunction]> = match &plan.kind {
        OpKind::Program { functions, .. } => Arc::clone(functions),
        _ => Arc::from(Vec::new()),
    };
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
