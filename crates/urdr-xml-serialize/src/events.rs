//! Writing parser events back as markup, the way the author wrote it.

use urdr_xml_parse::Event;

/// Escapes character data. `>` is written as is, as most authors write
/// it, except where it would close `]]>`.
fn escape_text(s: &str, out: &mut String) {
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

fn escape_attribute(s: &str, out: &mut String) {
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

/// Writes the events of one document (as `urdr_xml_parse::Parser`
/// reports them, or as the node store gives them back) as XML text.
///
/// What the author wrote by hand comes back as written (invariant 21,
/// decision D16): entity references stay references (the expansion between
/// [`Event::StartEntity`] and [`Event::EndEntity`] is not written), CDATA
/// sections stay CDATA sections, attribute values with references keep
/// their written form, attributes defaulted from the DTD are left out, and
/// the XML declaration, document type declaration, comments and processing
/// instructions are kept. `<a/>` stays an empty-element tag.
///
/// The text is UTF-8, so a declared encoding other than UTF-8 (such as
/// `ISO-8859-1`) is written as `encoding="UTF-8"`: the declaration then
/// describes the bytes it heads.
///
/// Whitespace outside the document element is not reported by the parser;
/// a line feed is written after each declaration and between the document
/// element and the comments and processing instructions around it. The result is canonical-equal to the
/// original document.
#[must_use]
pub fn write_events(events: &[Event]) -> String {
    let mut out = String::new();
    let mut entity_depth = 0usize;
    let mut skip_end = false;
    // Open elements, and whether the document element has started: the
    // parser drops whitespace outside it, so a line feed separates the
    // nodes there.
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
                // The text is UTF-8 whatever the stored document was
                // written in, so the declaration says so; a parser would
                // otherwise misread every non-ASCII character.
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
                    escape_attribute(&n.uri, &mut out);
                    out.push('"');
                }
                for a in s.attributes.iter().filter(|a| a.specified) {
                    out.push(' ');
                    out.push_str(&a.name.lexical());
                    out.push_str("=\"");
                    match &a.raw {
                        // As written; only a double quote needs escaping
                        // inside our double-quoted value.
                        Some(raw) => out.push_str(&raw.replace('"', "&quot;")),
                        None => escape_attribute(&a.value, &mut out),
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
            Event::Text(t) => escape_text(t, &mut out),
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
