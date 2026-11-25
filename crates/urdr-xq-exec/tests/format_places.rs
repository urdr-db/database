//! The `$place` argument of `fn:format-dateTime` and `fn:format-time`:
//! timezone names for a country, and the local time at an IANA timezone.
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

/// `[ZN]` of noon on `date` at each offset, for `place`.
fn names(date: &str, place: &str) -> String {
    xq(&format!(
        "string-join(('-10:00', '-05:00', 'Z', '+05:30', '+13:00') ! \
         format-dateTime(xs:dateTime('{date}T12:00:00' || .), '[ZN]', (), (), '{place}'), ',')"
    ))
}

#[test]
fn a_country_names_the_timezone() {
    assert_eq!(names("2018-01-01", "us"), "HST,EST,UTC,IST,+13:00");
    assert_eq!(names("2018-07-01", "us"), "HST,CDT,UTC,IST,+13:00");
    assert_eq!(
        xq("format-time(xs:time('12:00:00-05:00'), '[ZN]', (), (), 'us')"),
        "EST"
    );
    // Without a place, the offset.
    assert_eq!(
        xq("format-dateTime(xs:dateTime('2018-01-01T12:00:00-05:00'), '[ZN]')"),
        "-05:00"
    );
}

#[test]
fn a_timezone_name_moves_the_value_there() {
    let at = |v: &str| {
        xq(&format!(
            "format-dateTime(xs:dateTime('{v}'), '[H00]:[m00] [ZN]', (), (), 'America/New_York')"
        ))
    };
    assert_eq!(at("2018-01-01T12:00:00-10:00"), "17:00 EST");
    assert_eq!(at("2018-07-01T12:00:00-10:00"), "18:00 EDT");
    assert_eq!(at("2018-01-01T12:00:00+05:30"), "01:30 EST");
    // A place Urdr does not know changes nothing.
    assert_eq!(
        xq(
            "format-dateTime(xs:dateTime('2018-01-01T12:00:00-10:00'), '[H00]:[m00] [Z]', (), (), 'Mars/Olympus')"
        ),
        "12:00 -10:00"
    );
}
