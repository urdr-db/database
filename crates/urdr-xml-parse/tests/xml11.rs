//! XML 1.1 documents with `ParseOptions::xml11` (the W3C suite's XML 1.1
//! tests run in `xmlconf.rs`).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::io::Read;

use urdr_xml_parse::{Event, ParseOptions, Parser, parse_to_events};

fn xml11() -> ParseOptions<'static> {
    ParseOptions {
        xml11: true,
        ..ParseOptions::default()
    }
}

fn text(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

/// Hands out its input one byte per read, so that every multi-byte line
/// end is split across reads.
struct Trickle<'a>(&'a [u8]);

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match (self.0.split_first(), buf.first_mut()) {
            (Some((b, rest)), Some(out)) => {
                *out = *b;
                self.0 = rest;
                Ok(1)
            }
            _ => Ok(0),
        }
    }
}

#[test]
fn line_ends() {
    let doc = "<?xml version=\"1.1\"?><a\u{85}b='1\u{2028}2'>x\r\u{85}y\r\u{2028}z\u{85}</a>";
    {
        let input = doc.as_bytes();
        let mut parser = Parser::new(Trickle(input), xml11()).unwrap();
        let mut events = Vec::new();
        while let Some(e) = parser.next_event().unwrap() {
            events.push(e);
        }
        assert_eq!(text(&events), "x\ny\n\nz\n");
        let Some(Event::StartElement(a)) =
            events.iter().find(|e| matches!(e, Event::StartElement(_)))
        else {
            panic!("no element");
        };
        assert_eq!(a.attributes[0].value, "1 2");
    }
    // Without the option, or in an XML 1.0 document, NEL is a character.
    let ten = "<?xml version=\"1.0\"?><a>x\u{85}</a>";
    assert_eq!(
        text(&parse_to_events(ten.as_bytes(), xml11()).unwrap()),
        "x\u{85}"
    );
    let eleven = "<?xml version=\"1.1\"?><a>x\u{85}</a>";
    assert_eq!(
        text(&parse_to_events(eleven.as_bytes(), ParseOptions::default()).unwrap()),
        "x\u{85}"
    );
}

#[test]
fn characters() {
    let refs = "<?xml version=\"1.1\"?><a b='&#x1;'>&#x7;&#x1F;</a>";
    assert_eq!(
        text(&parse_to_events(refs.as_bytes(), xml11()).unwrap()),
        "\u{7}\u{1F}"
    );
    assert!(parse_to_events(refs.as_bytes(), ParseOptions::default()).is_err());
    // Restricted characters only as references.
    let literal = "<?xml version=\"1.1\"?><a>\u{86}</a>";
    assert!(parse_to_events(literal.as_bytes(), xml11()).is_err());
    let nul = "<?xml version=\"1.1\"?><a>&#0;</a>";
    assert!(parse_to_events(nul.as_bytes(), xml11()).is_err());
}

#[test]
fn namespace_undeclarations() {
    let doc = "<?xml version=\"1.1\"?><a xmlns:p='u'><b xmlns:p=''/></a>";
    let events = parse_to_events(doc.as_bytes(), xml11()).unwrap();
    let undeclared = events.iter().any(|e| {
        matches!(e, Event::StartElement(s) if s.namespaces.iter().any(|n| n.prefix.as_deref() == Some("p") && n.uri.is_empty()))
    });
    assert!(undeclared);
    assert!(parse_to_events(doc.as_bytes(), ParseOptions::default()).is_err());
    let used = "<?xml version=\"1.1\"?><a xmlns:p='u'><b xmlns:p='' p:c='1'/></a>";
    assert!(parse_to_events(used.as_bytes(), xml11()).is_err());
}
