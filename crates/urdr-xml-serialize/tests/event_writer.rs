//! `EventWriter` writes, call by call and from borrowed strings, exactly
//! the text `write_events` wrote before the writer existed: the loop over
//! a list of events kept here as the reference.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use proptest::prelude::*;
use urdr_xml_parse::{
    Attribute, AttributeType, Event, NamespaceDecl, ParseOptions, QName, StartElement,
    parse_to_events,
};
use urdr_xml_serialize::{EventWriter, write_events};

fn reference_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' if out.ends_with("]]") => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
}

fn reference_attribute(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
}

/// `write_events` as it was: one loop over the events, every string
/// written a character at a time.
fn reference(events: &[Event]) -> String {
    let mut out = String::new();
    let mut entity_depth = 0usize;
    let mut skip_end = false;
    let mut depth = 0usize;
    let mut seen_root = false;
    for e in events {
        if entity_depth > 0 {
            match e {
                Event::StartEntity(_) => entity_depth += 1,
                Event::EndEntity(_) => entity_depth -= 1,
                _ => {}
            }
            continue;
        }
        if std::mem::take(&mut skip_end) && matches!(e, Event::EndElement(_)) {
            depth -= 1;
            continue;
        }
        let outside =
            depth == 0 && matches!(e, Event::Comment(_) | Event::ProcessingInstruction { .. });
        if outside && seen_root {
            out.push('\n');
        }
        match e {
            Event::XmlDeclaration {
                version,
                encoding,
                standalone,
            } => {
                out.push_str("<?xml version=\"");
                out.push_str(version);
                out.push('"');
                if let Some(enc) = encoding {
                    out.push_str(" encoding=\"");
                    out.push_str(if enc.eq_ignore_ascii_case("UTF-8") {
                        enc
                    } else {
                        "UTF-8"
                    });
                    out.push('"');
                }
                if let Some(s) = standalone {
                    out.push_str(if *s {
                        " standalone=\"yes\""
                    } else {
                        " standalone=\"no\""
                    });
                }
                out.push_str("?>\n");
            }
            Event::Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            } => {
                out.push_str("<!DOCTYPE ");
                out.push_str(name);
                let quoted = |s: &str| {
                    if s.contains('"') {
                        format!("'{s}'")
                    } else {
                        format!("\"{s}\"")
                    }
                };
                match (public_id, system_id) {
                    (Some(p), Some(s)) => {
                        out.push_str(&format!(" PUBLIC {} {}", quoted(p), quoted(s)));
                    }
                    (None, Some(s)) => out.push_str(&format!(" SYSTEM {}", quoted(s))),
                    _ => {}
                }
                if let Some(subset) = internal_subset {
                    out.push_str(" [");
                    out.push_str(subset);
                    out.push(']');
                }
                out.push_str(">\n");
            }
            Event::StartElement(s) => {
                depth += 1;
                seen_root = true;
                out.push('<');
                out.push_str(&s.name.lexical());
                for n in &s.namespaces {
                    out.push_str(" xmlns");
                    if let Some(p) = &n.prefix {
                        out.push(':');
                        out.push_str(p);
                    }
                    out.push_str("=\"");
                    reference_attribute(&n.uri, &mut out);
                    out.push('"');
                }
                for a in s.attributes.iter().filter(|a| a.specified) {
                    out.push(' ');
                    out.push_str(&a.name.lexical());
                    out.push_str("=\"");
                    match &a.raw {
                        Some(raw) => out.push_str(&raw.replace('"', "&quot;")),
                        None => reference_attribute(&a.value, &mut out),
                    }
                    out.push('"');
                }
                if s.empty {
                    out.push_str("/>");
                    skip_end = true;
                } else {
                    out.push('>');
                }
            }
            Event::EndElement(n) => {
                depth = depth.saturating_sub(1);
                out.push_str("</");
                out.push_str(&n.lexical());
                out.push('>');
            }
            Event::Text(t) => reference_text(t, &mut out),
            Event::CData(t) => {
                out.push_str("<![CDATA[");
                out.push_str(t);
                out.push_str("]]>");
            }
            Event::Comment(c) => {
                out.push_str("<!--");
                out.push_str(c);
                out.push_str("-->");
            }
            Event::ProcessingInstruction { target, data } => {
                out.push_str("<?");
                out.push_str(target);
                if !data.is_empty() {
                    out.push(' ');
                    out.push_str(data);
                }
                out.push_str("?>");
            }
            Event::StartEntity(name) => {
                out.push('&');
                out.push_str(name);
                out.push(';');
                entity_depth = 1;
            }
            Event::SkippedEntity(name) => {
                out.push('&');
                out.push_str(name);
                out.push(';');
            }
            Event::EndEntity(_) => {}
        }
        if outside && !seen_root {
            out.push('\n');
        }
    }
    out
}

/// Text with the characters the writer treats specially, close together.
fn text() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            Just("&"),
            Just("<"),
            Just(">"),
            Just("]"),
            Just("]]"),
            Just("]]>"),
            Just("\""),
            Just("'"),
            Just("\r"),
            Just("\n"),
            Just("\t"),
            Just(" "),
            Just("a"),
            Just("é"),
            Just("語"),
            Just("𝔘"),
        ],
        0..8,
    )
    .prop_map(|parts| parts.concat())
}

fn name() -> impl Strategy<Value = QName> {
    (
        proptest::option::of(prop_oneof![Just("p"), Just("xml")]),
        prop_oneof![Just("a"), Just("id"), Just("é")],
    )
        .prop_map(|(prefix, local)| QName {
            prefix: prefix.map(str::to_owned),
            local: local.to_owned(),
            uri: None,
        })
}

fn start() -> impl Strategy<Value = Event> {
    let namespace = (proptest::option::of(Just("p".to_owned())), text())
        .prop_map(|(prefix, uri)| NamespaceDecl { prefix, uri });
    let attribute = (name(), text(), proptest::option::of(text()), any::<bool>()).prop_map(
        |(name, value, raw, specified)| Attribute {
            name,
            value,
            raw,
            specified,
            declared: AttributeType::default(),
        },
    );
    (
        name(),
        proptest::collection::vec(namespace, 0..3),
        proptest::collection::vec(attribute, 0..3),
        any::<bool>(),
    )
        .prop_map(|(name, namespaces, attributes, empty)| {
            Event::StartElement(StartElement {
                name,
                attributes,
                namespaces,
                empty,
            })
        })
}

/// Any event: the lists made of these are mostly not documents, and the
/// writer must still write what the loop wrote (an end tag with no start
/// tag, an entity that never ends, markup outside the document element).
fn event() -> impl Strategy<Value = Event> {
    prop_oneof![
        3 => start(),
        3 => name().prop_map(Event::EndElement),
        4 => text().prop_map(Event::Text),
        1 => text().prop_map(Event::CData),
        1 => text().prop_map(Event::Comment),
        1 => (Just("t".to_owned()), text())
            .prop_map(|(target, data)| Event::ProcessingInstruction { target, data }),
        1 => Just(Event::StartEntity("e".into())),
        1 => Just(Event::EndEntity("e".into())),
        1 => Just(Event::SkippedEntity("s".into())),
        1 => (
            proptest::option::of(prop_oneof![Just("UTF-8"), Just("utf-8"), Just("ISO-8859-1")]),
            proptest::option::of(any::<bool>()),
        )
            .prop_map(|(encoding, standalone)| Event::XmlDeclaration {
                version: "1.0".into(),
                encoding: encoding.map(str::to_owned),
                standalone,
            }),
        1 => (
            proptest::option::of(text()),
            proptest::option::of(text()),
            proptest::option::of(text()),
        )
            .prop_map(|(public_id, system_id, internal_subset)| Event::Doctype {
                name: "r".into(),
                public_id,
                system_id,
                internal_subset,
            }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    #[test]
    fn any_events_are_written_as_before(events in proptest::collection::vec(event(), 0..24)) {
        prop_assert_eq!(write_events(&events), reference(&events));
    }

    #[test]
    fn text_is_escaped_as_before(parts in proptest::collection::vec(text(), 0..6)) {
        // Texts one after the other: `]]` may end one and `>` start the next.
        let events: Vec<Event> = parts.into_iter().map(Event::Text).collect();
        prop_assert_eq!(write_events(&events), reference(&events));
    }
}

#[test]
fn documents_are_written_as_before() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures");
    let mut docs: Vec<Vec<u8>> = ["haller1_0001-0017.xml", "Sermo_de_die_iudicii.xml"]
        .iter()
        .map(|name| std::fs::read(dir.join(name)).unwrap())
        .collect();
    docs.push(
        b"<?xml version='1.0' encoding='ISO-8859-1' standalone='no'?>\n\
        <!DOCTYPE r PUBLIC '-//a//b' 'r.dtd' [\n<!ENTITY eacute '&#233;'>\n\
        <!ENTITY sig '<b q=\"1\">ok<i/></b>'>\n<!ATTLIST r lang CDATA 'la'>\n]>\n\
        <!--before--><?p before?>\n\
        <r xmlns='urn:a' xmlns:b='urn:b&amp;c' a='x&eacute;y' q='&quot;&#9;'>caf&eacute; a>b ]]&gt; \
        <![CDATA[<raw> & ]]>&sig;<b:e/><e></e>\r\n<!--c--><?p d?></r>\n<!--after--><?p?>"
            .to_vec(),
    );
    for doc in docs {
        let events = parse_to_events(&doc, ParseOptions::default()).unwrap();
        assert_eq!(write_events(&events), reference(&events));
    }
}

#[test]
fn a_start_tag_is_written_in_parts() {
    let mut w = EventWriter::with_capacity(64);
    w.start_element(Some("p"), "a");
    w.namespace(Some("p"), "urn:p");
    w.attribute(None, "x", "1 < 2", None, true);
    w.attribute(None, "y", "é", Some("&eacute; \"q\""), true);
    w.attribute(None, "defaulted", "d", None, false);
    w.start_end(false);
    w.text("t");
    w.start_element(None, "e");
    w.start_end(true);
    w.end_element(None, "e");
    w.end_element(Some("p"), "a");
    assert_eq!(
        w.finish(),
        "<p:a xmlns:p=\"urn:p\" x=\"1 &lt; 2\" y=\"&eacute; &quot;q&quot;\">t<e/></p:a>"
    );
}
