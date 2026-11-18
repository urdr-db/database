//! Lossless round trip (invariant 21, decision D16): what the parser
//! reports is enough to write the document back, and parsing that again
//! gives the same events. Runs on the real fixtures and on hand-made
//! markup: entities, CDATA sections and the DOCTYPE.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_parse::{Event, ParseOptions, parse_to_events};

fn escape(s: &str, attr: bool) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\t' if attr => out.push_str("&#9;"),
            '\n' if attr => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
    out
}

/// Writes events back as XML. Entity expansions are written as the
/// reference; attribute values as written when they hold references.
fn serialize(events: &[Event]) -> String {
    let mut out = String::new();
    let mut in_entity = 0;
    let mut pending_empty = false;
    for e in events {
        if in_entity > 0 {
            match e {
                Event::StartEntity(_) => in_entity += 1,
                Event::EndEntity(_) => in_entity -= 1,
                _ => {}
            }
            continue;
        }
        if pending_empty {
            pending_empty = false;
            if matches!(e, Event::EndElement(_)) {
                continue;
            }
        }
        match e {
            Event::XmlDeclaration {
                version,
                encoding,
                standalone,
            } => {
                out.push_str(&format!("<?xml version=\"{version}\""));
                if let Some(enc) = encoding {
                    out.push_str(&format!(" encoding=\"{enc}\""));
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
                out.push_str(&format!("<!DOCTYPE {name}"));
                match (public_id, system_id) {
                    (Some(p), Some(s)) => out.push_str(&format!(" PUBLIC \"{p}\" \"{s}\"")),
                    (None, Some(s)) => out.push_str(&format!(" SYSTEM \"{s}\"")),
                    _ => {}
                }
                if let Some(subset) = internal_subset {
                    out.push_str(&format!(" [{subset}]"));
                }
                out.push_str(">\n");
            }
            Event::StartElement(s) => {
                out.push('<');
                out.push_str(&s.name.lexical());
                for n in &s.namespaces {
                    match &n.prefix {
                        Some(p) => {
                            out.push_str(&format!(" xmlns:{p}=\"{}\"", escape(&n.uri, true)))
                        }
                        None => out.push_str(&format!(" xmlns=\"{}\"", escape(&n.uri, true))),
                    }
                }
                for a in s.attributes.iter().filter(|a| a.specified) {
                    let value = match &a.raw {
                        Some(raw) => raw.replace('"', "&quot;"),
                        None => escape(&a.value, true),
                    };
                    out.push_str(&format!(" {}=\"{value}\"", a.name.lexical()));
                }
                if s.empty {
                    out.push_str("/>");
                    pending_empty = true;
                } else {
                    out.push('>');
                }
            }
            Event::EndElement(n) => out.push_str(&format!("</{}>", n.lexical())),
            Event::Text(t) => out.push_str(&escape(t, false)),
            Event::CData(t) => out.push_str(&format!("<![CDATA[{t}]]>")),
            Event::Comment(c) => out.push_str(&format!("<!--{c}-->")),
            Event::ProcessingInstruction { target, data } => {
                if data.is_empty() {
                    out.push_str(&format!("<?{target}?>"));
                } else {
                    out.push_str(&format!("<?{target} {data}?>"));
                }
            }
            Event::StartEntity(name) => {
                out.push_str(&format!("&{name};"));
                in_entity = 1;
            }
            Event::SkippedEntity(name) => out.push_str(&format!("&{name};")),
            Event::EndEntity(_) => {}
        }
    }
    out
}

fn round_trip(input: &[u8]) -> Vec<Event> {
    let first = parse_to_events(input, ParseOptions::default()).unwrap();
    let written = serialize(&first);
    let second = parse_to_events(written.as_bytes(), ParseOptions::default())
        .unwrap_or_else(|e| panic!("{e}\n{written}"));
    assert_eq!(first, second, "\n{written}");
    first
}

fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../testdata/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap()
}

#[test]
fn haller_dictionary() {
    let events = round_trip(&fixture("haller1_0001-0017.xml"));
    assert!(events.iter().any(|e| matches!(e,
        Event::ProcessingInstruction { target, .. } if target == "xml-stylesheet")));
    let Some(Event::StartElement(root)) =
        events.iter().find(|e| matches!(e, Event::StartElement(_)))
    else {
        panic!("no root");
    };
    assert_eq!(root.name.local, "TEI");
    assert_eq!(root.name.uri, None);
    assert!(
        root.attributes
            .iter()
            .any(|a| a.name.local == "noNamespaceSchemaLocation"
                && a.name.uri.as_deref() == Some("http://www.w3.org/2001/XMLSchema-instance"))
    );
    // Whitespace in mixed content is kept: "<usg>kniž. </usg>kosmos".
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Text(t) if t == "kniž. "))
    );
}

#[test]
fn tei_sermon() {
    let events = round_trip(&fixture("Sermo_de_die_iudicii.xml"));
    let models = events
        .iter()
        .filter(
            |e| matches!(e, Event::ProcessingInstruction { target, .. } if target == "xml-model"),
        )
        .count();
    assert_eq!(models, 2);
    let Some(Event::StartElement(root)) =
        events.iter().find(|e| matches!(e, Event::StartElement(_)))
    else {
        panic!("no root");
    };
    assert_eq!(
        root.name.uri.as_deref(),
        Some("http://www.tei-c.org/ns/1.0")
    );
}

#[test]
fn hand_made_markup_is_reported() {
    let doc = "<?xml version='1.0' encoding='UTF-8'?>\n\
        <!DOCTYPE r [\n<!ENTITY eacute '&#233;'>\n<!ENTITY sig '<b>ok</b>'>\n\
        <!ATTLIST r lang CDATA 'la'>\n]>\n\
        <r a='x&eacute;y'>caf&eacute; <![CDATA[<raw> & ]]>&sig;&#x41;\r\n<!--c--><?p d?></r>";
    let events = round_trip(doc.as_bytes());
    let Some(Event::Doctype {
        internal_subset, ..
    }) = events.get(1)
    else {
        panic!("{events:?}");
    };
    assert!(
        internal_subset
            .as_deref()
            .unwrap()
            .contains("<!ENTITY eacute '&#233;'>")
    );
    let Some(Event::StartElement(r)) = events.get(2) else {
        panic!("{events:?}");
    };
    assert_eq!(r.attributes[0].value, "xéy");
    assert_eq!(r.attributes[0].raw.as_deref(), Some("x&eacute;y"));
    assert_eq!(r.attributes[1].value, "la");
    assert!(!r.attributes[1].specified);
    let rest: Vec<_> = events[3..].to_vec();
    assert_eq!(
        rest,
        vec![
            Event::Text("caf".into()),
            Event::StartEntity("eacute".into()),
            Event::Text("é".into()),
            Event::EndEntity("eacute".into()),
            Event::Text(" ".into()),
            Event::CData("<raw> & ".into()),
            Event::StartEntity("sig".into()),
            Event::StartElement(urdr_xml_parse::StartElement {
                name: urdr_xml_parse::QName {
                    prefix: None,
                    local: "b".into(),
                    uri: None
                },
                attributes: vec![],
                namespaces: vec![],
                empty: false,
            }),
            Event::Text("ok".into()),
            Event::EndElement(urdr_xml_parse::QName {
                prefix: None,
                local: "b".into(),
                uri: None
            }),
            Event::EndEntity("sig".into()),
            Event::Text("A\n".into()),
            Event::Comment("c".into()),
            Event::ProcessingInstruction {
                target: "p".into(),
                data: "d".into()
            },
            Event::EndElement(urdr_xml_parse::QName {
                prefix: None,
                local: "r".into(),
                uri: None
            }),
        ]
    );
}
