//! `Parser::position` points just past each start tag.

#![allow(clippy::unwrap_used)] // Tests may unwrap.

use urdr_xml_parse::{Event, ParseOptions, Parser};

fn tag_ends(input: &[u8]) -> Vec<(String, u64)> {
    let mut p = Parser::new(input, ParseOptions::default()).unwrap();
    let mut out = Vec::new();
    while let Some(e) = p.next_event().unwrap() {
        if let Event::StartElement(s) = e {
            out.push((s.name.local, p.position()));
        }
    }
    out
}

#[test]
fn after_each_start_tag() {
    let doc = "<?xml version=\"1.0\"?>\n<a x='1'>text<b/>more<c\n  y=\"&lt;\">x</c></a>";
    let ends = tag_ends(doc.as_bytes());
    for (name, end) in &ends {
        let end = usize::try_from(*end).unwrap();
        assert!(doc[..end].ends_with('>'), "{name} at {end}");
        let start = doc[..end].rfind('<').unwrap();
        assert!(doc[start + 1..].starts_with(name.as_str()), "{name}");
    }
    assert_eq!(ends.len(), 3);
}

#[test]
fn with_a_byte_order_mark() {
    let mut doc = "\u{feff}".as_bytes().to_vec();
    doc.extend_from_slice(b"<a><b/></a>");
    let ends = tag_ends(&doc);
    assert_eq!(ends.len(), 2);
    // The byte order mark is not counted.
    assert_eq!(ends[1].1, 7);
}
