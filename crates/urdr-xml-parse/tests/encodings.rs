//! Encoding detection and decoding.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_parse::{ErrorKind, Event, ParseOptions, parse_to_events};

fn text(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn utf16_with_bom() {
    let doc = "<?xml version='1.0' encoding='UTF-16'?><r>žluť</r>";
    let mut le = vec![0xFF, 0xFE];
    let mut be = vec![0xFE, 0xFF];
    for u in doc.encode_utf16() {
        le.extend_from_slice(&u.to_le_bytes());
        be.extend_from_slice(&u.to_be_bytes());
    }
    for bytes in [le, be] {
        let events = parse_to_events(&bytes, ParseOptions::default()).unwrap();
        assert_eq!(text(&events), "žluť");
    }
}

#[test]
fn latin1_keeps_c1_range() {
    // 0x85 is NEL in ISO-8859-1, not '…' as in windows-1252.
    let mut doc = b"<?xml version='1.0' encoding='ISO-8859-1'?><r>\xE9\x85".to_vec();
    doc.extend_from_slice(b"</r>");
    let events = parse_to_events(&doc, ParseOptions::default()).unwrap();
    assert_eq!(text(&events), "\u{e9}\u{85}");
    let doc = b"<?xml version='1.0' encoding='windows-1250'?><r>\x9E</r>";
    let events = parse_to_events(doc, ParseOptions::default()).unwrap();
    assert_eq!(text(&events), "ž");
}

#[test]
fn encoding_errors() {
    let kind = |b: &[u8]| {
        parse_to_events(b, ParseOptions::default())
            .unwrap_err()
            .kind()
    };
    assert_eq!(kind(b"<r>\xFF</r>"), ErrorKind::Encoding);
    assert_eq!(
        kind(b"<?xml version='1.0' encoding='x-unknown'?><r/>"),
        ErrorKind::Encoding
    );
    assert_eq!(
        kind(b"<?xml version='1.0' encoding='UTF-16'?><r/>"),
        ErrorKind::Encoding
    );
}
