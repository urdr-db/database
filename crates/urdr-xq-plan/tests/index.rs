//! The path index hook (P1-02): which paths become index scans, and the
//! `EXPLAIN` output for them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{
    Op, OpKind, any_operator, document_calls, exact_scan, explain, index_scans, lower,
    use_path_index,
};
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
        .map(|s| s.path.text())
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
        Value-index . equal to
          Literal xs:string \"všemír\"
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
    // So does a true/false test that asks for `position()` or `last()`:
    // over the scan it would count among every `a`, not among one
    // parent's.
    assert!(scans("//a[position() = 1]").is_empty());
    assert!(scans("//a[position() le 2]").is_empty());
    assert!(scans("//a[last() = 1]").is_empty());
    assert!(scans("collection('d/c')//a[position() = last()]").is_empty());
    assert_eq!(scans("/r/a[position() lt 3]/b"), ["/r"]);
    assert_eq!(scans("/r/a[@n = 'x' and position() gt 1]"), ["/r"]);
    // `/` alone, and kind tests the index does not hold.
    assert!(scans("/").is_empty());
    assert!(scans("//comment()").is_empty());
}

#[test]
fn paths_from_collections_and_documents_become_scans() {
    assert_eq!(
        indexed("collection('d/c')//entry[starts-with(lemma, 'ce')]"),
        "\
Filter
  IndexScan #0 path-index //entry
    From
      Call fn:collection#1
        Literal xs:string \"d/c\"
    Value-index lemma starting with
      Literal xs:string \"ce\"
  Call fn:starts-with#2
    AxisStep child::lemma
    Literal xs:string \"ce\"
"
    );
    let p = indexed("declare variable $w external; doc('d/c/a.xml')/dict/entry[@search = $w]");
    assert!(p.contains("IndexScan #0 path-index /dict/entry"), "{p}");
    assert!(p.contains("Call fn:doc#1"), "{p}");
    assert!(
        p.contains("Value-index @search equal to\n      Variable $w external"),
        "{p}"
    );
    let p = indexed("collection()//lemma[. eq 'x']");
    assert!(p.contains("Value-index . equal to"), "{p}");
    // A name only known while the query runs: no scan.
    assert_eq!(
        scans("collection(string-join(('d', 'c'), '/'))//entry"),
        Vec::<String>::new()
    );
    // Not a value the index holds: a scan without a value.
    let p = indexed("collection('d/c')//entry[@n = 1]");
    assert!(p.contains("IndexScan") && !p.contains("Value-index"), "{p}");
    let p = indexed("collection('d/c')//entry[starts-with(@n, '')]");
    assert!(p.contains("IndexScan") && !p.contains("Value-index"), "{p}");
}

#[test]
fn document_calls_outside_scans_are_listed() {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let q = "(collection('d/c')//entry, uri-collection('d'), doc-available('d/x/y'), \
             collection('d/c'), doc(()))";
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    let plan = use_path_index(lower(&module).unwrap());
    let calls: Vec<&str> = document_calls(&plan).iter().map(|c| c.function).collect();
    // The scan's own collection call is not listed.
    assert_eq!(
        calls,
        ["uri-collection", "doc-available", "collection", "doc"]
    );
}

/// A call of `fn:collection` that is the whole argument of `fn:count`,
/// `fn:exists` or `fn:empty` is marked: a host need only know how many
/// documents the collection holds.
#[test]
fn collections_that_are_only_counted_are_marked() {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let counted = |q: &str| -> Vec<(&'static str, bool)> {
        let module = analyze_query(q, &ctx, &NoModules).unwrap();
        let plan = use_path_index(lower(&module).unwrap());
        document_calls(&plan)
            .iter()
            .map(|c| (c.function, c.counted))
            .collect()
    };
    for q in [
        "count(collection('d/c'))",
        "exists(collection('d/c'))",
        "empty(collection('d/c'))",
        "count(collection())",
        "if (empty(collection('d/c'))) then 1 else 2",
        "let $c := collection('d/c') return count($c)",
        "declare function local:n() { count(collection('d/c')) }; local:n()",
    ] {
        assert_eq!(counted(q), [("collection", true)], "{q}");
    }
    for q in [
        "collection('d/c')",
        "count(collection('d/c')/self::node())",
        "count((collection('d/c'), collection('d/c')))",
        "count(collection('d/c')[1])",
        "count#1(collection('d/c'))",
        "head(collection('d/c'))",
        "collection('d/c') ! count(.)",
        // Two arguments: not `fn:count`'s.
        "sum(collection('d/c') ! 1, 0)",
    ] {
        assert!(counted(q).iter().all(|(_, c)| !c), "{q}");
    }
    // Only `fn:collection` is counted this way, and each call by itself.
    assert_eq!(
        counted(
            "(count(collection('d/c')), collection('d/c'), count(uri-collection('d')), \
             exists(doc('d/c/x')))"
        ),
        [
            ("collection", true),
            ("collection", false),
            ("uri-collection", false),
            ("doc", false)
        ]
    );
}

/// `exact_scan` names the scan an expression's items are exactly the
/// nodes of: asked here of the argument of `count`.
#[test]
fn expressions_an_index_answers_exactly() {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let exact = |q: &str| -> Option<usize> {
        let module = analyze_query(q, &ctx, &NoModules).unwrap();
        let plan = use_path_index(lower(&module).unwrap());
        let found = std::cell::Cell::new(None);
        any_operator(&plan, &|op: &Op| {
            if let OpKind::Call { function, args } = &op.kind
                && function.local == "count"
            {
                found.set(exact_scan(&args[0]));
            }
            false
        });
        found.get()
    };
    for q in [
        "count(collection('d/c')//lemma)",
        "count(doc('d/c/a.xml')/dict/entry)",
        // Under the one comparison the value index answers.
        "count(collection('d/c')//lemma[. = 'a'])",
        "count(collection('d/c')//lemma['a' = .])",
        "count(collection('d/c')//lemma[. eq 'a'])",
        "count(collection('d/c')//lemma[starts-with(., 'a')])",
        "count(collection('d/c')//lemma[starts-with(., 'a', 'urn:urdr:collation:fold')])",
        "count(collection('d/c')//entry[@type = 'a'])",
        "count(collection('d/c')//entry[@type eq 'a'])",
        "count(collection('d/c')//entry[starts-with(@type, 'a')])",
        "count(collection('d/c')//entry[Q{urn:x}lemma = 'a'])",
        // Any of several nodes may match `=`.
        "count(collection('d/c')//entry[lemma = 'a'])",
        "count(collection('d/c')//entry[@* = 'a'])",
        "declare variable $w external; count(collection('d/c')//lemma[. = $w])",
    ] {
        assert_eq!(exact(q), Some(0), "{q}");
    }
    for q in [
        // The context document's scans are the evaluator's.
        "count(//lemma)",
        "count(//lemma[. = 'a'])",
        // More than the comparison.
        "count(collection('d/c')//lemma[. = 'a' and @n])",
        "count(collection('d/c')//lemma[. = 'a'][@n])",
        "count(collection('d/c')//lemma[@n][. = 'a'])",
        "count(collection('d/c')//lemma[. = 'a']/..)",
        "count((collection('d/c')//lemma)[. = 'a'])",
        // `eq` and `starts-with` fail for two nodes.
        "count(collection('d/c')//entry[lemma eq 'a'])",
        "count(collection('d/c')//entry[starts-with(lemma, 'a')])",
        "count(collection('d/c')//entry[@* eq 'a'])",
        "count(collection('d/c')//entry[@*:type eq 'a'])",
        "count(collection('d/c')//entry[starts-with(@*, 'a')])",
        // No value key.
        "count(collection('d/c')//lemma[. != 'a'])",
        "count(collection('d/c')//lemma[. = 1])",
        "count(collection('d/c')//lemma[contains(., 'a')])",
        "count(collection('d/c')//lemma[@n])",
    ] {
        assert_eq!(exact(q), None, "{q}");
    }
}
