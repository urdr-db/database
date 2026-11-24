//! `$s[$i]`: a filter whose predicate is a variable takes the item at a
//! numeric position directly, and keeps the general meaning otherwise.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run(q: &str) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())
        .map_err(|e| e.code_name().1.to_owned())?;
    let mut params = Params::for_method(Method::Adaptive);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

#[test]
fn positions_from_variables() {
    let q = |pred: &str| {
        run(&format!(
            "let $s := (10, 20, 30) let $i := {pred} return $s[$i]"
        ))
    };
    assert_eq!(q("2").unwrap(), "20");
    assert_eq!(q("2.0").unwrap(), "20");
    assert_eq!(q("2.5").unwrap(), "");
    assert_eq!(q("0").unwrap(), "");
    assert_eq!(q("4").unwrap(), "");
    assert_eq!(q("()").unwrap(), "");
    // Not a number: the predicate's truth value.
    assert_eq!(q("true()").unwrap(), "10\n20\n30");
    assert_eq!(q("'x'").unwrap(), "10\n20\n30");
    assert_eq!(q("(1, 2)").unwrap_err(), "FORG0006");
}

#[test]
fn loops_over_positions_stay_linear() {
    // Quadratic, this would take minutes.
    assert_eq!(
        run("let $s := (1 to 200000) ! (. * 2) return sum(for $i in 1 to count($s) return $s[$i])")
            .unwrap(),
        "40000200000"
    );
}
