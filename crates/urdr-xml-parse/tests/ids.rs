//! Attribute types from the DTD, for `fn:id` and `fn:idref`.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_parse::{AttributeType, Event, ParseOptions, parse_to_events, parse_tree};

const DOC: &str = r#"<!DOCTYPE r [
<!ATTLIST e id ID #IMPLIED ref IDREF #IMPLIED refs IDREFS #IMPLIED n NMTOKEN #IMPLIED>
<!ATTLIST e d ID "dflt">
]><r><e id="a" ref="a" refs="a b" n="x" other="y"/><f xml:id="c"/></r>"#;

#[test]
fn events_carry_declared_types() {
    let events = parse_to_events(DOC.as_bytes(), ParseOptions::default()).unwrap();
    let types: Vec<(String, AttributeType)> = events
        .iter()
        .filter_map(|e| match e {
            Event::StartElement(s) => Some(s.attributes.clone()),
            _ => None,
        })
        .flatten()
        .map(|a| (a.name.local, a.declared))
        .collect();
    assert_eq!(
        types,
        [
            ("id".to_owned(), AttributeType::Id),
            ("ref".to_owned(), AttributeType::Idref),
            ("refs".to_owned(), AttributeType::Idrefs),
            ("n".to_owned(), AttributeType::Other),
            ("other".to_owned(), AttributeType::Cdata),
            // A defaulted attribute keeps its declared type.
            ("d".to_owned(), AttributeType::Id),
            ("id".to_owned(), AttributeType::Id),
        ]
    );
}

#[test]
fn tree_nodes_answer_is_id_and_is_idrefs() {
    let root = parse_tree(DOC.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    let r = root.children().next().unwrap();
    let mut elements = r.children();
    let e = elements.next().unwrap();
    let flags: Vec<(bool, bool)> = e.attributes().map(|a| (a.is_id(), a.is_idrefs())).collect();
    assert_eq!(
        flags,
        [
            (true, false),
            (false, true),
            (false, true),
            (false, false),
            (false, false),
            (true, false)
        ]
    );
    let f = elements.next().unwrap();
    assert!(f.attributes().next().unwrap().is_id());
    // Elements are never IDs without a schema.
    assert!(!e.is_id());
}

#[test]
fn xml_id_values_are_collapsed() {
    let tree = parse_tree(
        "<r xml:id=\"  a\n\t b  \"/>".as_bytes(),
        ParseOptions::default(),
    )
    .unwrap();
    let root = tree.root_handle().children().next().unwrap();
    let id = root.attributes().next().unwrap();
    assert_eq!(id.string_value(), "a b");
}
