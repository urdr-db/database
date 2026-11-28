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

/// The two ways a query is run: its body as it is, and the body of a
/// declared function, which runs from its prepared steps.
const WAYS: [&str; 2] = ["{}", "declare function local:f() { {} }; local:f()"];

#[test]
fn a_conditional_that_reads_no_focus_is_a_position_too() {
    // `current()` in XSLT is written as the first of these.
    for way in WAYS {
        let q = |c: &str, pred: &str| {
            run(&way.replace(
                "{}",
                &format!("let $s := (10, 20, 30) let $c := {c} return $s[{pred}]"),
            ))
        };
        let current = "if (exists($c)) then $c else error(QName('urn:e', 'e:absent'), 'none')";
        assert_eq!(q("2", current).unwrap(), "20", "{way}");
        assert_eq!(q("3.0", current).unwrap(), "30", "{way}");
        assert_eq!(q("4", current).unwrap(), "", "{way}");
        assert_eq!(q("'x'", current).unwrap(), "10\n20\n30", "{way}");
        assert_eq!(q("(1, 2)", current).unwrap_err(), "FORG0006", "{way}");
        assert_eq!(q("()", current).unwrap_err(), "absent", "{way}");
        assert_eq!(
            q("()", "if (empty($c)) then error() else $c").unwrap_err(),
            "FOER0000"
        );
        // Conditions of comparisons, `and`, `or` and `not`.
        assert_eq!(
            q("2", "if ($c = 2 and not($c gt 5)) then $c + 1 else 1").unwrap(),
            "30"
        );
        assert_eq!(
            q("7", "if ($c = 2 or count($c) eq 2) then $c else last()").unwrap(),
            "30"
        );
        assert_eq!(
            q("2", "if ($c = 2) then if ($c = 3) then 1 else $c else 3").unwrap(),
            "20"
        );
        // Not a number: the truth value, for every item alike.
        assert_eq!(
            q("2", "if ($c = 2) then 'x' else 1").unwrap(),
            "10\n20\n30",
            "{way}"
        );
        assert_eq!(q("2", "if ($c = 2) then () else 1").unwrap(), "", "{way}");
        // A condition that reads the focus is asked for each item.
        assert_eq!(
            q("2", "if (. gt 15) then $c else 3").unwrap(),
            "20",
            "{way}"
        );
        assert_eq!(
            q("2", "if (position() = 1) then 1 else 0").unwrap(),
            "10",
            "{way}"
        );
        assert_eq!(
            q("2", "if (. = 30) then last() else $c").unwrap(),
            "20\n30",
            "{way}"
        );
        assert_eq!(
            q("2", "if (string() = '10') then 1 else error()").unwrap_err(),
            "FOER0000"
        );
    }
}

#[test]
fn a_predicate_that_fails_is_not_asked_of_an_empty_sequence() {
    for way in WAYS {
        let q = |s: &str| {
            run(&way.replace(
                "{}",
                &format!(
                    "let $s := {s} let $c := () \
                     return count($s[if (exists($c)) then $c else error()])"
                ),
            ))
        };
        assert_eq!(q("()").unwrap(), "0", "{way}");
        assert_eq!(q("(1, 2)").unwrap_err(), "FOER0000", "{way}");
    }
}

#[test]
fn loops_over_positions_through_a_conditional_stay_linear() {
    // Quadratic, this would take minutes.
    for way in WAYS {
        assert_eq!(
            run(&way.replace(
                "{}",
                "let $s := (1 to 200000) ! (. * 2) return sum(for $i in 1 to count($s) \
                 return $s[if (exists($i)) then $i else error()])"
            ))
            .unwrap(),
            "40000200000",
            "{way}"
        );
    }
}
