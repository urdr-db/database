//! Function conversion rules for untyped and string arguments, errors from
//! global variables in `try`, and ranges too long to count through.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::time::{Duration, Instant};

use urdr_xdm::Item;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, Interrupt, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

/// Runs `q`, giving its result as text or its error code. A query that
/// counts through a long range would hit the five-second limit.
fn xq(q: &str) -> String {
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
    let plan = match lower_with(&program.main, &options) {
        Ok(p) => p,
        Err(e) => return e.code.to_owned(),
    };
    let dc = DynamicContext {
        interrupt: Interrupt::with(Some(Instant::now() + Duration::from_secs(5)), None),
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

#[test]
fn untyped_arguments_are_cast_to_the_parameter_type() {
    assert_eq!(
        xq("codepoints-to-string(xs:NMTOKENS('48 49') ! xs:untypedAtomic(.))"),
        "01"
    );
    assert_eq!(xq("codepoints-to-string(<a>65</a>)"), "A");
    assert_eq!(xq("abs(xs:untypedAtomic('-2'))"), "2");
    assert_eq!(
        xq("codepoints-to-string(xs:untypedAtomic('x'))"),
        "FORG0001"
    );
}

#[test]
fn string_parameters_take_strings() {
    assert_eq!(xq("string-length(xs:date('2007-11-29'))"), "XPTY0004");
    assert_eq!(xq("string-length(12)"), "XPTY0004");
    assert_eq!(xq("string-length(xs:anyURI('ab'))"), "2");
    assert_eq!(xq("string-length(<a>abc</a>)"), "3");
    // Without an argument, the string value of the context item.
    assert_eq!(xq("(1 to 100)[string-length() = 3]"), "100");
    assert_eq!(xq("(12)[normalize-space() = '12']"), "12");
}

#[test]
fn an_untyped_array_index_is_cast_to_an_integer() {
    assert_eq!(xq("[0]?(<_>1</_>)"), "0");
    assert_eq!(xq("['a', 'b']?(xs:untypedAtomic('2'))"), "b");
    assert_eq!(xq("['a', 'b']?(1.0)"), "XPTY0004");
}

#[test]
fn errors_of_global_variables_are_not_caught() {
    assert_eq!(
        xq(
            "declare variable $v := error(xs:QName('err:FOER0000')); try { $v } catch * { 'caught' }"
        ),
        "FOER0000"
    );
    assert_eq!(
        xq("try { error(xs:QName('err:FOER0000')) } catch * { 'caught' }"),
        "caught"
    );
}

#[test]
fn an_arity_too_large_is_an_overflow() {
    assert_eq!(
        xq("function-arity(concat#340282366920938463463374607431768211456)"),
        "FOAR0002"
    );
}

#[test]
fn long_ranges_are_counted_from_their_bounds() {
    assert_eq!(xq("count(1 to 3000000000)"), "3000000000");
    assert_eq!(xq("count(5 to 1)"), "0");
    assert_eq!(
        xq("count(subsequence(1 to 3000000000, 2147483647))"),
        "852516354"
    );
    assert_eq!(
        xq("count(subsequence(1 to 3000000000, -2147483649))"),
        "3000000000"
    );
    assert_eq!(xq("subsequence(1 to 3000000000, 4, 2)"), "4 5");
    assert_eq!(xq("subsequence(1 to 10, 9.6)"), "10");
    assert_eq!(xq("subsequence(1 to 10, 0, 2)"), "1");
    assert_eq!(xq("count(subsequence(1 to 10, xs:double('NaN')))"), "0");
}

#[test]
fn comparisons_with_long_ranges_use_their_bounds() {
    assert_eq!(
        xq("1000000000000000020001 = 1000000000000000000000 to 1000000000000010000003"),
        "true"
    );
    assert_eq!(xq("5 = (1 to 4)"), "false");
    assert_eq!(xq("(1 to 3000000000) = 3000000000"), "true");
    assert_eq!(xq("0 < (1 to 3000000000)"), "true");
    assert_eq!(xq("(1 to 3000000000) < 1"), "false");
    assert_eq!(xq("3 != (3 to 3)"), "false");
    assert_eq!(xq("3 != (3 to 4)"), "true");
    assert_eq!(xq("() = (1 to 3000000000)"), "false");
    // Other values are compared item by item.
    assert_eq!(xq("2.0 = (1 to 3)"), "true");
    assert_eq!(xq("<a>2</a> = (1 to 3)"), "true");
}

#[test]
fn codepoints_to_string_stops_at_the_first_invalid_code_point() {
    assert_eq!(
        xq("let $y := 65536 * 65536 return codepoints-to-string(65 to $y)"),
        "FOCH0001"
    );
    assert_eq!(xq("codepoints-to-string(65 to 70)"), "ABCDEF");
    assert_eq!(xq("codepoints-to-string(())"), "");
}
