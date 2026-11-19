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
fn unsupported_constructs_are_reported() {
    let e = plan("1 + 1").unwrap_err();
    assert_eq!(e.prefixed_code(), "urdr:NIMP0001");
    let e = plan("declare function local:f() { 1 }; local:f()").unwrap_err();
    assert_eq!(e.code, "NIMP0001");
    let e = plan("declare variable $x as xs:integer+ external := 1 + 1; $x").unwrap_err();
    assert_eq!(e.code, "NIMP0001");
    let e = plan_in(Language::XPath, "namespace::*").unwrap_err();
    assert_eq!(e.code, "NIMP0001");
}

#[test]
fn variables() {
    assert_eq!(
        plan("declare namespace t = 'urn:t'; declare variable $t:x external := 1; declare variable $y := $t:x; ($t:x, $y)")
            .unwrap(),
        "\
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
