//! XPath 1.0 compatibility mode: function arguments, arithmetic and
//! general comparisons follow the XPath 1.0 conversions.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Item;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

/// Runs the expression `q`, in compatibility mode or not, giving its
/// result as text or its error code.
fn run(compatible: bool, q: &str) -> String {
    // XQuery, for its node constructors: the mode is a run-time setting.
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let program = match analyze_program(q, &ctx, &NoModules) {
        Ok(p) => p,
        Err(e) => return e.code().to_owned(),
    };
    let options = LowerOptions {
        libraries: &program.libraries,
        places: &[],
        schemas: &program.schemas,
        ..LowerOptions::default()
    };
    let plan = lower_with(&program.main, &options).unwrap();
    let dc = DynamicContext {
        xpath1_compatibility: compatible,
        ..DynamicContext::default()
    };
    match evaluate_to_sequence(&plan, &dc) {
        Ok(seq) => seq
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                Item::Node(n) => n.string_value(),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => e.prefixed_code().trim_start_matches("err:").to_owned(),
    }
}

fn compat(q: &str) -> String {
    run(true, q)
}

fn normal(q: &str) -> String {
    run(false, q)
}

#[test]
fn single_item_parameters_take_the_first_item() {
    assert_eq!(compat("string-length(('ab', 'cde'))"), "2");
    assert_eq!(normal("string-length(('ab', 'cde'))"), "XPTY0004");
    assert_eq!(compat("name((<a/>, <b/>))"), "a");
    // A parameter that takes a sequence keeps it.
    assert_eq!(compat("count((1, 2, 3))"), "3");
}

#[test]
fn string_parameters_take_the_string_value() {
    assert_eq!(compat("concat(upper-case(12), 'x')"), "12x");
    assert_eq!(normal("upper-case(12)"), "XPTY0004");
    assert_eq!(compat("contains(<a>abc</a>, 1 + 1 = 2)"), "false");
    assert_eq!(compat("starts-with(true(), 'tr')"), "true");
    // The empty sequence stays empty where a parameter allows it.
    assert_eq!(compat("upper-case(())"), "");
}

#[test]
fn number_parameters_take_the_number() {
    assert_eq!(compat("substring('abcdef', '2', '3')"), "bcd");
    assert_eq!(normal("substring('abcdef', '2', '3')"), "XPTY0004");
    assert_eq!(compat("format-number('foo', '#')"), "NaN");
    assert_eq!(compat("floor('2.5')"), "2");
    // Numbers keep their type.
    assert_eq!(compat("floor(5) instance of xs:integer"), "true");
    // `fn:number(())` is `NaN`, also for an optional parameter.
    assert_eq!(compat("round(())"), "NaN");
    assert_eq!(compat("floor(())"), "NaN");
    assert_eq!(normal("round(())"), "");
}

#[test]
fn arithmetic_converts_its_operands_to_numbers() {
    assert_eq!(compat("'2' + 3"), "5");
    assert_eq!(normal("'2' + 3"), "XPTY0004");
    assert_eq!(compat("true() + 1"), "2");
    assert_eq!(compat("(1, 2) * 10"), "10");
    assert_eq!(compat("() + 1"), "NaN");
    assert_eq!(normal("() + 1"), "");
    assert_eq!(compat("-'4'"), "-4");
    assert_eq!(compat("-()"), "NaN");
    assert_eq!(compat("'a' + 1"), "NaN");
    // Integers are decimals, so arithmetic on them gives doubles, as in
    // XPath 1.0.
    assert_eq!(compat("(1 + 2) instance of xs:double"), "true");
}

#[test]
fn general_comparisons_follow_the_xpath1_rules() {
    // A boolean operand makes the comparison one of booleans.
    assert_eq!(compat("true() = 'x'"), "true");
    assert_eq!(compat("false() = ()"), "true");
    assert_eq!(normal("true() = 'x'"), "XPTY0004");
    // Ordering comparisons compare numbers.
    assert_eq!(compat("'10' > '9'"), "true");
    assert_eq!(normal("'10' > '9'"), "false");
    // A number compared with a string compares as a number.
    assert_eq!(compat("'1.0' = 1"), "true");
    assert_eq!(normal("'1.0' = 1"), "XPTY0004");
    // Strings and untyped values compare as strings.
    assert_eq!(compat("<a>x</a> = 'x'"), "true");
    assert_eq!(compat("(1, 2) = 2"), "true");
}

#[test]
fn the_pragma_sets_the_mode_for_its_expression() {
    // On inside the pragma only.
    assert_eq!(
        normal("(# urdr:xpath1-compatibility yes #) { () + 1 }, string-length(('ab'))"),
        "NaN 2"
    );
    assert_eq!(
        normal("(# urdr:xpath1-compatibility yes #) { string-length(('ab', 'cde')) }"),
        "2"
    );
    // Off inside it, whatever the host set.
    assert_eq!(
        compat("(# urdr:xpath1-compatibility no #) { string-length(('ab', 'cde')) }"),
        "XPTY0004"
    );
    // A function called inside keeps the mode around its body.
    assert_eq!(
        normal(
            "declare function local:f($s) { string-length($s) };
             (# urdr:xpath1-compatibility yes #) { local:f(('ab', 'cde')) }"
        ),
        "XPTY0004"
    );
    // Another pragma leaves the body as written.
    assert_eq!(normal("(# urdr:other #) { () + 1 }"), "");
}

#[test]
fn ranges_and_subsequences_convert_their_arguments() {
    // A range operand is its first item.
    assert_eq!(compat("(1 to 5) to (3, 4)"), "1 2 3");
    assert_eq!(normal("(1 to 5) to (3, 4)"), "XPTY0004");
    // Positions given as strings become numbers.
    assert_eq!(compat("subsequence(('a', 'b', 'c'), '2')"), "b c");
    assert_eq!(compat("subsequence(1 to 9, '2.00001', '4')"), "2 3 4 5");
    assert_eq!(normal("subsequence(('a', 'b', 'c'), '2')"), "XPTY0004");
}
