//! Lowering and `EXPLAIN` golden tests (P1-02).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{PlanError, explain, lower};
use urdr_xq_syntax::{Language, Version};

fn plan(q: &str) -> Result<String, PlanError> {
    plan_in(Language::XQuery, q)
}

fn plan_in(language: Language, q: &str) -> Result<String, PlanError> {
    let ctx = StaticContext::new(language, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    lower(&module).map(|op| explain(&op))
}

#[test]
fn slice_query() {
    assert_eq!(
        plan("//lemma[. = 'všemír']/ancestor::entry/@num").unwrap(),
        "\
Path
  Path
    Path
      Root
      AxisStep descendant::lemma
        Predicate
          GeneralComparison =
            ContextItem
            Literal xs:string \"všemír\"
    AxisStep ancestor::entry
  AxisStep attribute::num
"
    );
}

#[test]
fn positional_predicates_block_step_merging() {
    let p = plan("//a[1]").unwrap();
    assert!(p.contains("descendant-or-self::node()"), "{p}");
    assert!(p.contains("child::a"), "{p}");
    let p = plan("/a//b[@c and 1 eq 1]").unwrap();
    assert!(p.contains("descendant::b"), "{p}");
}

#[test]
fn a_predicate_that_gives_only_nodes_merges_like_a_boolean_one() {
    // `[@c]` keeps a node whatever its position, as a boolean does.
    for q in [
        "//b[@c]",
        "//b[c]",
        "//b[@c][d/e]",
        "//b[@c][. = 'x']",
        "//b[c[1]]",
    ] {
        let p = plan(q).unwrap();
        assert!(p.contains("descendant::b"), "{q}\n{p}");
        assert!(!p.contains("descendant-or-self::node()"), "{q}\n{p}");
    }
    // A number, a position, the size, or a value that may be a number
    // counts among the children of each parent.
    for q in [
        "//b[@c][1]",
        "//b[1][@c]",
        "//b[@c][last()]",
        "//b[@c][position() = 1]",
        "//b[@c + 1]",
        "//b[xs:integer(@c)]",
        "//b[.]",
        "//b[(@c, 1)]",
    ] {
        let p = plan(q).unwrap();
        assert!(p.contains("descendant-or-self::node()"), "{q}\n{p}");
        assert!(p.contains("child::b"), "{q}\n{p}");
    }
}

#[test]
fn every_operator() {
    let p = plan("(1, 2.5, 1e0, ., (), a[1] or b, text(), *:x, Q{u}*, element(p), comment(), processing-instruction(t), 1 lt 2, preceding::node())").unwrap();
    for needle in [
        "Sequence",
        "Literal xs:integer \"1\"",
        "Literal xs:decimal \"2.5\"",
        "Literal xs:double \"1\"",
        "ContextItem",
        "Empty",
        "Or",
        "AxisStep child::text()",
        "AxisStep child::*:x",
        "AxisStep child::Q{u}*",
        "AxisStep child::p",
        "AxisStep child::comment()",
        "AxisStep child::processing-instruction(t)",
        "ValueComparison lt",
        "AxisStep preceding::node()",
        "Predicate",
    ] {
        assert!(p.contains(needle), "{needle} missing in\n{p}");
    }
    let f = plan("(1, 2)[2]").unwrap();
    assert!(f.starts_with("Filter"), "{f}");
}

#[test]
fn validate_is_planned() {
    // Validation is planned (SA-06); without in-scope schemas a strict
    // validation fails at run time with XQDY0084.
    assert_eq!(
        plan("validate { <a/> }").unwrap(),
        "Validate\n  Element a\n"
    );
    assert!(
        plan("validate lax { <a/> }")
            .unwrap()
            .starts_with("Validate lax")
    );
    assert!(
        plan("validate type xs:anyType { <a/> }")
            .unwrap()
            .starts_with("Validate type")
    );
}

#[test]
fn the_namespace_axis_is_a_step() {
    let p = plan_in(Language::XPath, "namespace::*").unwrap();
    assert!(p.contains("AxisStep namespace::*"), "{p}");
}

#[test]
fn declared_functions_make_a_program() {
    let p = plan("declare function local:f($x) { local:f($x) }; local:f(1)").unwrap();
    assert!(p.starts_with("Program (1 functions)"), "{p}");
    assert!(p.contains("UserCall #0/1"), "{p}");
}

#[test]
fn variables() {
    assert_eq!(
        plan("declare namespace t = 'urn:t'; declare variable $t:x external := 1; declare variable $y := $t:x; ($t:x, $y)")
            .unwrap(),
        // The declared namespace makes a program, for names the
        // evaluator resolves at run time.
        "\
Program (0 functions)
  Sequence
    Variable $Q{urn:t}x external
      Default
        Literal xs:integer \"1\"
    Variable $y
      Variable $Q{urn:t}x external
        Default
          Literal xs:integer \"1\"
"
    );
    let mut ctx = StaticContext::new(Language::XPath, Version::V3_1);
    ctx.variables
        .push(urdr_xq_analyze::ExpandedName::new("", "host"));
    let module = analyze_query("$host", &ctx, &NoModules).unwrap();
    assert_eq!(
        explain(&lower(&module).unwrap()),
        "Variable $host external\n"
    );
}

#[test]
fn flwor_and_operators() {
    assert_eq!(
        plan("for $x at $i in (1, 2) let $y := $x * 2 where $y > 2 order by $i descending return $x || $y")
            .unwrap(),
        "\
Flwor
  For $x at $i
    Sequence
      Literal xs:integer \"1\"
      Literal xs:integer \"2\"
  Let $y
    Arithmetic *
      LocalVariable $x
      Literal xs:integer \"2\"
  Where
    GeneralComparison >
      LocalVariable $y
      Literal xs:integer \"2\"
  OrderBy
    LocalVariable $i
  Return
    Concat
      LocalVariable $x
      LocalVariable $y
"
    );
}

#[test]
fn index_rewrites_reach_into_flwor() {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query("for $l in //lemma return $l/@n", &ctx, &NoModules).unwrap();
    let p = explain(&urdr_xq_plan::use_path_index(lower(&module).unwrap()));
    assert!(p.contains("IndexScan #0 path-index //lemma"), "{p}");
}

#[test]
fn constructors_lower_to_one_operator_per_node() {
    let p = plan("<a x='{1}'> <b/> {2}</a>").unwrap();
    for needle in ["Element a", "Attribute x", "Element b"] {
        assert!(p.contains(needle), "{needle} missing in\n{p}");
    }
    let p = plan("element { 'a' } { text { 1 }, comment { 2 } }").unwrap();
    for needle in ["Element (computed)", "Text", "Comment"] {
        assert!(p.contains(needle), "{needle} missing in\n{p}");
    }
}

#[test]
fn a_library_module_is_not_a_query() {
    let e = plan("module namespace p = 'urn:p'; declare function p:f() { 1 };").unwrap_err();
    assert_eq!(e.code, "XPST0003");
}
