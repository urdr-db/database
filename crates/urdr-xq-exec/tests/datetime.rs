//! Dates, times and durations through the evaluator (P1-05 c): arithmetic,
//! the implicit timezone and a current date and time that stays fixed.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::{DateTime, Item};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run_in(q: &str, ctx: &DynamicContext) -> String {
    let sc = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &sc, &NoModules).unwrap()).unwrap();
    match evaluate_to_sequence(&plan, ctx) {
        Ok(seq) => seq
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => e.prefixed_code(),
    }
}

fn run(q: &str) -> String {
    run_in(q, &DynamicContext::default())
}

#[test]
fn arithmetic_on_dates_and_durations() {
    assert_eq!(
        run("xs:date('2026-01-31') + xs:yearMonthDuration('P1M')"),
        "2026-02-28"
    );
    assert_eq!(
        run("xs:dateTime('2026-11-20T18:00:00Z') - xs:dateTime('2026-11-19T12:30:00Z')"),
        "P1DT5H30M"
    );
    assert_eq!(
        run("sum((xs:dayTimeDuration('PT1H'), xs:dayTimeDuration('PT30M')))"),
        "PT1H30M"
    );
    assert_eq!(run("xs:dayTimeDuration('PT1H') * 1.5"), "PT1H30M");
    assert_eq!(run("-xs:dayTimeDuration('PT1H')"), "err:XPTY0004");
}

#[test]
fn implicit_timezone_is_used_for_dates_without_one() {
    let prague = DynamicContext {
        implicit_timezone: 60,
        ..DynamicContext::default()
    };
    let q = "xs:dateTime('2026-11-20T12:00:00') - xs:dateTime('2026-11-20T12:00:00Z')";
    assert_eq!(run(q), "PT0S");
    assert_eq!(run_in(q, &prague), "-PT1H");
    assert_eq!(run_in("implicit-timezone()", &prague), "PT1H");
    assert_eq!(
        run_in("adjust-time-to-timezone(xs:time('10:00:00Z'))", &prague),
        "11:00:00+01:00"
    );
}

#[test]
fn current_datetime_comes_from_the_host_and_stays_fixed() {
    let now = DateTime {
        year: 2026,
        month: 11,
        day: 20,
        hour: 18,
        minute: 19,
        second: 55,
        nanosecond: 0,
        timezone: Some(0),
    };
    let ctx = DynamicContext {
        current_datetime: Some(now),
        ..DynamicContext::default()
    };
    assert_eq!(
        run_in("current-dateTime(), current-date(), current-time()", &ctx),
        "2026-11-20T18:19:55Z 2026-11-20Z 18:19:55Z"
    );
    assert_eq!(
        run("every $i in 1 to 1000 satisfies current-dateTime() eq current-dateTime()"),
        "true"
    );
    assert_eq!(run("timezone-from-dateTime(current-dateTime())"), "PT0S");
}

#[test]
fn current_datetime_is_read_once_and_shared_by_function_calls() {
    let now = DateTime {
        year: 2026,
        month: 11,
        day: 23,
        hour: 12,
        minute: 0,
        second: 0,
        nanosecond: 0,
        timezone: Some(0),
    };
    let ctx = DynamicContext {
        current_datetime: Some(now),
        ..DynamicContext::default()
    };
    // A user function and the main expression see one value.
    assert_eq!(
        run_in(
            "declare function local:t() { current-dateTime() }; \
             local:t() eq current-dateTime(), string(local:t())",
            &ctx
        ),
        "true 2026-11-23T12:00:00Z"
    );
    // The system clock gives one value for the whole query as well.
    assert_eq!(
        run("declare function local:t() { current-dateTime() }; \
             every $i in 1 to 100 satisfies local:t() eq current-dateTime()"),
        "true"
    );
}
