//! Unit tests for lexical parsing, canonical output, casting and comparison.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xsd_types::{
    AtomicType as T, AtomicValue, Comparison, NoPrefixes, PrefixResolver, cast, castable, compare,
    ordering, parse, to_string,
};

fn canon(ty: T, s: &str) -> String {
    match parse(ty, s, &NoPrefixes) {
        Ok(v) => to_string(&v),
        Err(e) => panic!("{ty} {s:?}: {e}"),
    }
}

fn err(ty: T, s: &str) -> &'static str {
    match parse(ty, s, &NoPrefixes) {
        Ok(v) => panic!("{ty} {s:?}: parsed as {}", to_string(&v)),
        Err(e) => e.code(),
    }
}

#[test]
fn numbers() {
    assert_eq!(canon(T::Integer, " +007 "), "7");
    assert_eq!(canon(T::Decimal, "-0012.3400"), "-12.34");
    assert_eq!(canon(T::Decimal, "1."), "1");
    assert_eq!(canon(T::Double, "1e3"), "1000");
    assert_eq!(canon(T::Double, "1e6"), "1.0E6");
    assert_eq!(canon(T::Double, "-0"), "-0");
    assert_eq!(canon(T::Double, "INF"), "INF");
    assert_eq!(canon(T::Float, "0.1"), "0.1");
    assert_eq!(canon(T::UnsignedByte, "255"), "255");
    assert_eq!(err(T::UnsignedByte, "256"), "FORG0001");
    assert_eq!(err(T::PositiveInteger, "0"), "FORG0001");
    assert_eq!(err(T::Double, "inf"), "FORG0001");
    assert_eq!(err(T::Integer, "1.0"), "FORG0001");
}

#[test]
fn dates_and_durations() {
    assert_eq!(
        canon(T::DateTime, "2024-02-29T24:00:00Z"),
        "2024-03-01T00:00:00Z"
    );
    assert_eq!(canon(T::Date, "0000-01-01"), "0000-01-01");
    assert_eq!(canon(T::Time, "12:00:00.500+01:00"), "12:00:00.5+01:00");
    assert_eq!(canon(T::GYearMonth, "-0044-03"), "-0044-03");
    assert_eq!(canon(T::Duration, "P1Y13M"), "P2Y1M");
    assert_eq!(canon(T::Duration, "PT0S"), "PT0S");
    assert_eq!(canon(T::DayTimeDuration, "PT36H"), "P1DT12H");
    assert_eq!(canon(T::YearMonthDuration, "-P0M"), "P0M");
    assert_eq!(err(T::Date, "2023-02-29"), "FORG0001");
    assert_eq!(err(T::Time, "24:00:01"), "FORG0001");
    assert_eq!(err(T::Date, "02024-01-01"), "FORG0001");
    assert_eq!(err(T::Duration, "P"), "FORG0001");
    assert_eq!(err(T::Duration, "PT"), "FORG0001");
    assert_eq!(err(T::DateTimeStamp, "2024-01-01T00:00:00"), "FORG0001");
    // A well-formed year too large to hold is out of range, not invalid.
    assert_eq!(err(T::Date, "99999999999999999999-01-01"), "FODT0001");
    assert_eq!(err(T::Date, "4294967296-01-01"), "FODT0001");
    assert_eq!(err(T::Date, "-4294967297-01-02"), "FODT0001");
    // Years go up to 2^32 - 1 either side of year zero.
    assert_eq!(canon(T::Date, "4294967295-12-31"), "4294967295-12-31");
    assert_eq!(canon(T::GYear, "-4026722968"), "-4026722968");
    assert_eq!(err(T::GYearMonth, "99999999999999999999-XX"), "FORG0001");
}

#[test]
fn strings_binary_and_names() {
    assert_eq!(canon(T::Token, "  a \n b  "), "a b");
    assert_eq!(canon(T::NormalizedString, "a\tb"), "a b");
    assert_eq!(canon(T::HexBinary, "0aff"), "0AFF");
    assert_eq!(canon(T::Base64Binary, "AQID"), "AQID");
    assert_eq!(canon(T::Language, "en-GB"), "en-GB");
    assert_eq!(err(T::Base64Binary, "AQI"), "FORG0001");
    assert_eq!(err(T::HexBinary, "abc"), "FORG0001");
    assert_eq!(err(T::NcName, "a:b"), "FORG0001");
    assert_eq!(err(T::Name, "1a"), "FORG0001");
    assert_eq!(err(T::Boolean, "yes"), "FORG0001");
    assert_eq!(err(T::QName, "p:a"), "FONS0004");
}

struct P;

impl PrefixResolver for P {
    fn resolve(&self, prefix: &str) -> Option<String> {
        (prefix == "p").then(|| "urn:p".to_owned())
    }
}

#[test]
fn casting() {
    let s = |v: &str| AtomicValue::string(v);
    let c = |v: &AtomicValue, t| cast(v, t, &NoPrefixes).map(|v| to_string(&v));
    assert_eq!(c(&s(" 12 "), T::Integer).unwrap(), "12");
    assert_eq!(c(&AtomicValue::double(2.5), T::Integer).unwrap(), "2");
    assert_eq!(c(&AtomicValue::integer(1), T::Boolean).unwrap(), "true");
    // A double or float becomes its exact decimal value.
    assert_eq!(c(&AtomicValue::double(2.5), T::Decimal).unwrap(), "2.5");
    assert_eq!(
        c(&AtomicValue::double(0.1), T::Decimal).unwrap(),
        "0.1000000000000000055511151231257827021181583404541015625"
    );
    assert_eq!(
        c(&AtomicValue::float(0.1), T::Decimal).unwrap(),
        "0.100000001490116119384765625"
    );
    assert_eq!(
        c(&AtomicValue::double(f64::NAN), T::Integer)
            .unwrap_err()
            .code(),
        "FOCA0002"
    );
    assert_eq!(
        c(&AtomicValue::integer(300), T::Byte).unwrap_err().code(),
        "FORG0001"
    );
    assert_eq!(
        c(&AtomicValue::integer(1), T::Date).unwrap_err().code(),
        "XPTY0004"
    );
    let dt = cast(&s("2024-05-06T07:08:09Z"), T::DateTime, &NoPrefixes).unwrap();
    assert_eq!(c(&dt, T::Date).unwrap(), "2024-05-06Z");
    assert_eq!(c(&dt, T::GMonthDay).unwrap(), "--05-06Z");
    let q = cast(&s("p:a"), T::QName, &P).unwrap();
    assert_eq!(to_string(&q), "p:a");
    assert!(castable(&s("1"), T::Integer, &NoPrefixes));
    assert!(!castable(&s("x"), T::Integer, &NoPrefixes));
}

#[test]
fn comparing() {
    let v = |t, s| parse(t, s, &NoPrefixes).unwrap();
    let eq = |a: &AtomicValue, b: &AtomicValue| compare(a, b, Comparison::Eq, 0).unwrap();
    assert!(eq(&v(T::Integer, "1"), &v(T::Double, "1.0")));
    assert!(eq(&v(T::Decimal, "0.1"), &v(T::Decimal, "0.10")));
    assert!(!eq(&v(T::Double, "NaN"), &v(T::Double, "NaN")));
    assert!(eq(
        &v(T::DateTime, "2024-01-01T01:00:00+01:00"),
        &v(T::DateTime, "2024-01-01T00:00:00Z")
    ));
    assert!(eq(&v(T::Duration, "P1Y"), &v(T::Duration, "P12M")));
    assert!(compare(&v(T::Integer, "1"), &v(T::Integer, "2"), Comparison::Lt, 0).unwrap());
    // Durations of different kinds compare equal only; ordering needs one kind.
    assert_eq!(
        compare(
            &v(T::Duration, "P1Y"),
            &v(T::Duration, "P1D"),
            Comparison::Lt,
            0
        )
        .unwrap_err()
        .code(),
        "XPTY0004"
    );
    assert_eq!(
        compare(&v(T::Integer, "1"), &v(T::String, "1"), Comparison::Eq, 0)
            .unwrap_err()
            .code(),
        "XPTY0004"
    );
}

/// One answer of `ordering` says what `lt` and `gt` say between them, for
/// every pair of these values, the ones that cannot be compared included.
#[test]
fn an_ordering_is_what_lt_and_gt_say() {
    use std::cmp::Ordering;
    let v = |t, s| parse(t, s, &NoPrefixes).unwrap();
    let values = [
        v(T::Integer, "1"),
        v(T::Integer, "2"),
        v(T::Decimal, "1.5"),
        v(T::Double, "1.0"),
        v(T::Double, "NaN"),
        v(T::Float, "2.5"),
        v(T::String, ""),
        v(T::String, "a"),
        v(T::UntypedAtomic, "b"),
        v(T::AnyUri, "a"),
        v(T::Boolean, "true"),
        v(T::Boolean, "false"),
        v(T::Date, "2024-01-01"),
        v(T::Date, "2024-01-02+05:00"),
        v(T::DateTime, "2024-01-01T01:00:00+01:00"),
        v(T::DateTime, "2024-01-01T00:00:00Z"),
        v(T::Time, "10:00:00"),
        v(T::GYear, "2024"),
        v(T::Duration, "P1Y"),
        v(T::YearMonthDuration, "P1Y"),
        v(T::YearMonthDuration, "P13M"),
        v(T::DayTimeDuration, "PT1H"),
        v(T::DayTimeDuration, "PT61M"),
        v(T::HexBinary, "0A"),
        v(T::HexBinary, "0B"),
        v(T::Base64Binary, "AAAA"),
    ];
    for tz in [0, 600] {
        for a in &values {
            for b in &values {
                let lt = compare(a, b, Comparison::Lt, tz);
                let gt = compare(a, b, Comparison::Gt, tz);
                let pair = format!("{} and {}", to_string(a), to_string(b));
                match ordering(a, b, tz) {
                    Ok(order) => {
                        assert_eq!(lt.unwrap(), order == Some(Ordering::Less), "{pair}");
                        assert_eq!(gt.unwrap(), order == Some(Ordering::Greater), "{pair}");
                    }
                    Err(e) => {
                        let lt = lt.unwrap_err();
                        assert_eq!((e.code(), e.to_string()), (lt.code(), lt.to_string()));
                        assert_eq!(gt.unwrap_err().code(), e.code(), "{pair}");
                    }
                }
            }
        }
    }
    let nan = v(T::Double, "NaN");
    assert_eq!(ordering(&nan, &nan, 0).unwrap(), None);
    assert_eq!(
        ordering(&v(T::Integer, "1"), &v(T::Double, "1.0"), 0).unwrap(),
        Some(Ordering::Equal)
    );
}
