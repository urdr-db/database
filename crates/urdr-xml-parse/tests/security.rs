//! Hostile input: entity expansion bombs, external entities (XXE), deep
//! nesting and oversized tags are rejected or not followed.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_parse::{ErrorKind, Event, Limits, ParseOptions, parse_to_events};

fn kind(doc: &str) -> ErrorKind {
    match parse_to_events(doc.as_bytes(), ParseOptions::default()) {
        Ok(_) => panic!("parsed: {doc}"),
        Err(e) => e.kind(),
    }
}

#[test]
fn billion_laughs() {
    let mut doc = String::from("<!DOCTYPE lolz [<!ENTITY lol0 'lol'>");
    for i in 1..=9 {
        let p = i - 1;
        doc.push_str(&format!(
            "<!ENTITY lol{i} '&lol{p};&lol{p};&lol{p};&lol{p};&lol{p};&lol{p};&lol{p};&lol{p};&lol{p};&lol{p};'>"
        ));
    }
    doc.push_str("]>");
    // In content and in an attribute value.
    assert_eq!(kind(&format!("{doc}<lolz>&lol9;</lolz>")), ErrorKind::Limit);
    assert_eq!(kind(&format!("{doc}<lolz a='&lol9;'/>")), ErrorKind::Limit);
}

#[test]
fn quadratic_blowup() {
    let big = "x".repeat(100_000);
    let refs = "&a;".repeat(1_000);
    let doc = format!("<!DOCTYPE r [<!ENTITY a '{big}'>]><r>{refs}</r>");
    let options = ParseOptions {
        limits: Limits {
            max_expanded_bytes: 10 << 20,
            ..Limits::default()
        },
        ..ParseOptions::default()
    };
    let err = parse_to_events(doc.as_bytes(), options).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Limit);
}

#[test]
fn parameter_entity_bomb() {
    let mut doc = String::from("<!DOCTYPE r [<!ENTITY % p0 '<!-- x -->'>");
    for i in 1..=12 {
        let p = i - 1;
        doc.push_str(&format!("<!ENTITY % p{i} '%p{p};%p{p};%p{p};%p{p};'>"));
    }
    // PE references in an entity value are not allowed in the internal
    // subset, so this is rejected before it can expand.
    doc.push_str("%p12;]><r/>");
    assert_ne!(kind(&doc), ErrorKind::Io);
}

#[test]
fn recursive_entities() {
    let doc = "<!DOCTYPE r [<!ENTITY a '&b;'><!ENTITY b '&a;'>]><r>&a;</r>";
    assert_eq!(kind(doc), ErrorKind::WellFormedness);
    let doc = "<!DOCTYPE r [<!ENTITY a '&a;'>]><r a='&a;'/>";
    assert_eq!(kind(doc), ErrorKind::WellFormedness);
}

#[test]
fn external_entities_are_not_loaded() {
    // Classic XXE: without a resolver nothing is read.
    let doc = "<!DOCTYPE r [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><r>&x;</r>";
    let events = parse_to_events(doc.as_bytes(), ParseOptions::default()).unwrap();
    assert!(events.contains(&Event::SkippedEntity("x".into())));
    assert!(!events.iter().any(|e| matches!(e, Event::Text(_))));
    // Parameter entity and external subset: not fetched either.
    let doc = "<!DOCTYPE r SYSTEM 'http://example.invalid/evil.dtd' [\
        <!ENTITY % p SYSTEM 'http://example.invalid/p.dtd'>%p;]><r/>";
    assert!(parse_to_events(doc.as_bytes(), ParseOptions::default()).is_ok());
    // An external entity in an attribute value is an error.
    let doc = "<!DOCTYPE r [<!ENTITY x SYSTEM 'x.txt'>]><r a='&x;'/>";
    assert_eq!(kind(doc), ErrorKind::WellFormedness);
}

#[test]
fn file_resolver_stays_inside_its_directory() {
    let resolver = urdr_xml_parse::FileResolver::new(env!("CARGO_MANIFEST_DIR"));
    let options = ParseOptions {
        resolver: Some(&resolver),
        ..ParseOptions::default()
    };
    for system in [
        "../../Cargo.toml",
        "/etc/passwd",
        "http://example.invalid/x",
    ] {
        let doc = format!("<!DOCTYPE r [<!ENTITY x SYSTEM '{system}'>]><r>&x;</r>");
        let err = parse_to_events(doc.as_bytes(), options).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::External, "{system}");
    }
}

#[test]
fn deep_nesting_and_large_tags() {
    let deep = format!("{}{}", "<a>".repeat(5_000), "</a>".repeat(5_000));
    assert_eq!(kind(&deep), ErrorKind::Limit);
    let options = ParseOptions {
        limits: Limits {
            max_attributes: 100,
            max_name_length: 1_000,
            ..Limits::default()
        },
        ..ParseOptions::default()
    };
    let attrs: String = (0..200).map(|i| format!(" a{i}='1'")).collect();
    let doc = format!("<r{attrs}/>");
    assert_eq!(
        parse_to_events(doc.as_bytes(), options).unwrap_err().kind(),
        ErrorKind::Limit
    );
    let doc = format!("<{}/>", "n".repeat(2_000));
    assert_eq!(
        parse_to_events(doc.as_bytes(), options).unwrap_err().kind(),
        ErrorKind::Limit
    );
}
