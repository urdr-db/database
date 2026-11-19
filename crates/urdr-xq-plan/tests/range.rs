//! The range index rule (P1-02 with P1-14c, decision 52): which predicates
//! a declared range index answers, and the `EXPLAIN` output for them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{
    KeyKind, Op, OpKind, RangeBound, RangeField, RangeIndexSpec, explain, index_scans, lower,
    range_scans, use_path_index, use_range_indexes,
};
use urdr_xq_syntax::{Language, Version};

fn plan(q: &str) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    use_path_index(lower(&module).unwrap())
}

fn spec(name: &str, target: &str, fields: &[(&str, KeyKind)]) -> RangeIndexSpec {
    let OpKind::IndexScan { path, .. } = plan(target).kind else {
        panic!("{target} is not an index path");
    };
    RangeIndexSpec {
        name: Arc::from(name),
        target: path,
        fields: fields
            .iter()
            .map(|(key, kind)| RangeField {
                key: Some(
                    lower(
                        &analyze_query(
                            key,
                            &StaticContext::new(Language::XQuery, Version::V3_1),
                            &NoModules,
                        )
                        .unwrap(),
                    )
                    .unwrap(),
                ),
                kind: *kind,
            })
            .collect(),
    }
}

fn indexes() -> Vec<RangeIndexSpec> {
    vec![
        spec("orth", "//entry", &[("form/orth", KeyKind::String)]),
        spec("num", "//entry", &[("@n", KeyKind::Double)]),
        spec("int", "//sense", &[("@n", KeyKind::Other)]),
        spec(
            "pair",
            "//lemma",
            &[("@lang", KeyKind::String), ("@year", KeyKind::Double)],
        ),
    ]
}

/// Each range scan as (index name, lower, upper), bounds written as
/// `[` / `(` for included / excluded and `-` for unbounded.
fn ranges(q: &str) -> Vec<String> {
    let indexes = indexes();
    let p = use_range_indexes(plan(q), &indexes);
    let show = |b: &RangeBound, open: &str, close: &str| match b {
        RangeBound::Unbounded => "-".to_owned(),
        RangeBound::Included(v) | RangeBound::Excluded(v) => {
            let inner: Vec<String> = v
                .iter()
                .map(|o| match &o.kind {
                    OpKind::Literal(a) => urdr_xsd_types::to_string(a),
                    OpKind::Variable { name, .. } => name.to_string(),
                    other => format!("{other:?}"),
                })
                .collect();
            let (l, r) = if matches!(b, RangeBound::Included(_)) {
                (open, close)
            } else {
                ("(", ")")
            };
            format!("{l}{}{r}", inner.join(","))
        }
    };
    range_scans(&p)
        .iter()
        .map(|r| {
            format!(
                "{} {} {}",
                indexes[r.index].name,
                show(r.lower, "[", "]"),
                show(r.upper, "[", "]")
            )
        })
        .collect()
}

#[test]
fn explain_shows_the_range_scan_under_its_filters() {
    let indexes = indexes();
    let p = use_range_indexes(plan("//entry[form/orth = 'všemír']/@n"), &indexes);
    assert_eq!(
        explain(&p),
        "\
Path
  Filter
    RangeScan #1 range-index orth
      Lower included
        Literal xs:string \"všemír\"
      Upper included
        Literal xs:string \"všemír\"
      IndexScan #0 path-index //entry
    GeneralComparison =
      Path
        AxisStep child::form
        AxisStep child::orth
      Literal xs:string \"všemír\"
  AxisStep attribute::n
"
    );
    // The path scan inside the range scan is still listed, for the host
    // to read in case the range scan has no result.
    assert_eq!(index_scans(&p).len(), 1);
}

#[test]
fn comparisons_that_compare_like_the_keys() {
    assert_eq!(ranges("//entry[form/orth = 'a']"), ["orth [a] [a]"]);
    // The key on either side.
    assert_eq!(ranges("//entry['a' < form/orth]"), ["orth (a) -"]);
    assert_eq!(ranges("//entry[@n > 5]"), ["num (5) -"]);
    assert_eq!(ranges("//entry[@n <= 2.5]"), ["num - [2.5]"]);
    assert_eq!(ranges("//entry[@n >= 1e3]"), ["num [1000] -"]);
    // Inside a conjunction, and under several filters.
    assert_eq!(
        ranges("//entry[@x = 'y' and @n < 3][@m = 'z']"),
        ["num - (3)"]
    );
    // An external variable: typed, or untyped and checked by the host.
    assert_eq!(
        ranges("declare variable $w as xs:string external; //entry[form/orth = $w]"),
        ["orth [$w] [$w]"]
    );
    assert_eq!(
        ranges("declare variable $w external; //entry[form/orth = $w]"),
        ["orth [$w] [$w]"]
    );
    // Composite keys: equality on the first field, anything on the last.
    assert_eq!(
        ranges("//lemma[@lang = 'de' and @year >= 1750]"),
        ["pair [de,1750] [de]"]
    );
    assert_eq!(
        ranges("//lemma[@year = 1750][@lang = 'de']"),
        ["pair [de,1750] [de,1750]"]
    );
    // Inside predicates too: two scans.
    assert_eq!(
        ranges("//entry[//lemma[@lang = 'la' and @year < 0]]"),
        ["pair [la] (la,0)"]
    );
}

#[test]
fn comparisons_that_would_change_the_answer() {
    // `@n` against a string compares as strings, not numbers.
    assert!(ranges("//entry[@n > '5']").is_empty());
    // `form/orth` against a number compares as numbers.
    assert!(ranges("//entry[form/orth = 1]").is_empty());
    // A typed variable of the wrong type.
    assert!(
        ranges("declare variable $n as xs:integer external; //entry[form/orth = $n]").is_empty()
    );
    // Integer keys: `@n > 5` compares as xs:double.
    assert!(ranges("//sense[@n > 5]").is_empty());
    // `!=` and value comparisons.
    assert!(ranges("//entry[@n != 5]").is_empty());
    assert!(ranges("//entry[form/orth eq 'a']").is_empty());
    // `or`: either side may hold.
    assert!(ranges("//entry[@n = 1 or @x = 2]").is_empty());
    // A composite key with a field left free: nodes without a value for
    // it are not in the index.
    assert!(ranges("//lemma[@lang = 'de']").is_empty());
    assert!(ranges("//lemma[@year = 1750]").is_empty());
    assert!(ranges("//lemma[@lang > 'de' and @year = 1]").is_empty());
    // Another target, another key expression, or a positional predicate.
    assert!(ranges("/dict/entry[@n = 1]").is_empty());
    assert!(ranges("//entry[@m = 1]").is_empty());
    assert!(ranges("//entry[@n = 1][1]").is_empty());
    // A non-literal operand.
    assert!(ranges("//entry[@n = @m]").is_empty());
}

#[test]
fn no_indexes_leave_the_plan_alone() {
    let p = plan("//entry[@n = 1]");
    assert_eq!(use_range_indexes(p.clone(), &[]), p);
}
