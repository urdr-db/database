//! Decimal division rounds its last digit, and `fn:format-integer` spells
//! numbers in French and Italian and writes them in kanji numerals.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Item;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

/// Runs `q`, giving its result as text or its error code.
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
    let plan = lower_with(&program.main, &options).unwrap();
    match evaluate_to_sequence(&plan, &DynamicContext::default()) {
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
fn decimal_division_rounds_the_last_digit() {
    assert_eq!(xq("1 div 3"), "0.333333333333333333");
    assert_eq!(xq("2 div 3"), "0.666666666666666667");
    assert_eq!(xq("-2 div 3"), "-0.666666666666666667");
    assert_eq!(xq("round-half-to-even(2 div 3, 17)"), "0.66666666666666667");
    assert_eq!(xq("1 div 4"), "0.25");
    // idiv and mod still truncate.
    assert_eq!(xq("2 idiv 3"), "0");
    assert_eq!(xq("-7 mod 3"), "-1");
    assert_eq!(xq("1 div 0"), "FOAR0001");
}

#[test]
fn french_and_italian_words() {
    assert_eq!(xq("format-integer(2, 'Ww;o', 'fr')"), "Deuxième");
    assert_eq!(xq("format-integer(1, 'w;o(-e)', 'fr-CA')"), "première");
    assert_eq!(xq("format-integer(97, 'w', 'fr')"), "quatre-vingt-dix-sept");
    assert_eq!(xq("format-integer(5, 'Ww;o(-a)', 'it')"), "Quinta");
    assert_eq!(xq("format-integer(2025, 'w', 'it')"), "duemilaventicinque");
    // A language without words falls back to English.
    assert_eq!(xq("format-integer(3, 'w', 'xx')"), "three");
}

#[test]
fn kanji_numerals() {
    assert_eq!(xq("format-integer(2025, '\u{4e00}')"), "二千二十五");
    assert_eq!(xq("format-integer(10000, '\u{4e00}')"), "一万");
    // Past the largest unit, digits stand in.
    assert_eq!(
        xq("format-integer(10000000000000000, '\u{4e00}')"),
        "10000000000000000"
    );
}
