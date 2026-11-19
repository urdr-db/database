//! The path index hook (P1-02): which paths become index scans, and the
//! `EXPLAIN` output for them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{explain, index_scans, lower, use_path_index};
use urdr_xq_syntax::{Language, Version};

fn indexed(q: &str) -> String {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    explain(&use_path_index(lower(&module).unwrap()))
}

fn scans(q: &str) -> Vec<String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    let plan = use_path_index(lower(&module).unwrap());
    index_scans(&plan)
        .into_iter()
        .map(|(_, p)| p.text())
        .collect()
}

#[test]
fn slice_query_uses_the_index() {
    assert_eq!(
        indexed("//lemma[. = 'všemír']/ancestor::entry/@num"),
        "\
Path
  Path
    Filter
      IndexScan #0 path-index //lemma
      GeneralComparison =
        ContextItem
        Literal xs:string \"všemír\"
    AxisStep ancestor::entry
  AxisStep attribute::num
"
    );
}

#[test]
fn shapes_the_index_answers() {
    assert_eq!(scans("/TEI/text//entry/@num"), ["/TEI/text//entry/@num"]);
    assert_eq!(scans("//entry//lemma"), ["//entry//lemma"]);
    assert_eq!(scans("/*/element()/Q{u}x/@*"), ["/*/*/Q{u}x/@*"]);
    assert_eq!(scans("//*:lemma"), ["//*:lemma"]);
    // Stops at a predicate, a kind test or another axis, and goes on with
    // the rest as ordinary steps.
    assert_eq!(scans("/a/b[@c = 1]/d"), ["/a/b"]);
    // A predicate that might be a number could be positional: not taken.
    assert_eq!(scans("/a/b[@c]/d"), ["/a"]);
    assert_eq!(scans("/a/text()"), ["/a"]);
    assert_eq!(scans("/a/b/parent::*/c"), ["/a/b"]);
    // Two paths, two scans, numbered in order.
    assert_eq!(scans("(//a, //b)"), ["//a", "//b"]);
    // Inside predicates too.
    assert_eq!(scans("//a[/r/b = 1]"), ["//a", "/r/b"]);
}

#[test]
fn shapes_the_index_cannot_answer() {
    // Relative paths depend on the context node, not the document.
    assert!(scans("a/b").is_empty());
    assert!(scans(".//a").is_empty());
    // A positional predicate needs each parent's children.
    assert!(scans("//a[1]").is_empty());
    assert_eq!(scans("/r/a[2]"), ["/r"]);
    // `/` alone, and kind tests the index does not hold.
    assert!(scans("/").is_empty());
    assert!(scans("//comment()").is_empty());
}
