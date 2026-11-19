//! A canonical text form for serialized nodes.
//!
//! Two processors can serialize the same node differently: attribute
//! order, `<a/>` against `<a></a>`, which namespace declarations they
//! repeat, which characters they escape. [`canonical`] removes those
//! differences, so equal nodes give equal strings:
//!
//! - element and attribute names are written as `Q{uri}local` when they
//!   are in a namespace, and as `local` when they are not;
//! - namespace declarations are dropped (the names carry the URIs);
//! - attributes are sorted by name;
//! - empty elements are written with a start and an end tag;
//! - text and attribute values are unescaped and escaped again in one
//!   fixed way; CDATA sections become text.
//!
//! Comments and processing instructions are kept as they are.

use quick_xml::NsReader;
use quick_xml::events::Event;
use quick_xml::name::{QName, ResolveResult};

use crate::escape;

/// The namespace URI of a resolved name, if it has one.
fn uri(ns: &ResolveResult<'_>) -> Option<String> {
    match ns {
        ResolveResult::Bound(n) => Some(String::from_utf8_lossy(n.as_ref()).into_owned()),
        _ => None,
    }
}

fn expanded(uri: Option<&str>, local: &[u8]) -> String {
    let local = String::from_utf8_lossy(local);
    match uri {
        Some(uri) => format!("Q{{{uri}}}{local}"),
        None => local.into_owned(),
    }
}

/// The canonical form of a serialized node. Input that does not parse is
/// returned unchanged, so it still compares, just less leniently.
#[must_use]
pub fn canonical(xml: &str) -> String {
    try_canonical(xml).unwrap_or_else(|| xml.to_owned())
}

fn try_canonical(xml: &str) -> Option<String> {
    let mut reader = NsReader::from_str(xml);
    let mut out = String::new();
    let mut stack: Vec<String> = Vec::new();
    loop {
        let (ns, ev) = reader.read_resolved_event().ok()?;
        let element_uri = uri(&ns);
        match ev {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let name = expanded(element_uri.as_deref(), e.local_name().as_ref());
                let mut attrs = Vec::new();
                for a in e.attributes() {
                    let a = a.ok()?;
                    let key = a.key.as_ref();
                    if key == b"xmlns" || key.starts_with(b"xmlns:") {
                        continue;
                    }
                    let (ans, local) = reader.resolver().resolve_attribute(QName(key));
                    let value = a
                        .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .ok()?
                        .into_owned();
                    attrs.push((expanded(uri(&ans).as_deref(), local.as_ref()), value));
                }
                attrs.sort();
                out.push('<');
                out.push_str(&name);
                for (k, v) in attrs {
                    out.push(' ');
                    out.push_str(&k);
                    out.push_str("=\"");
                    escape(&v, true, &mut out);
                    out.push('"');
                }
                out.push('>');
                if matches!(ev, Event::Empty(_)) {
                    out.push_str("</");
                    out.push_str(&name);
                    out.push('>');
                } else {
                    stack.push(name);
                }
            }
            Event::End(_) => {
                out.push_str("</");
                out.push_str(&stack.pop()?);
                out.push('>');
            }
            Event::Text(t) => escape(&t.decode().ok()?, false, &mut out),
            Event::CData(t) => escape(&t.decode().ok()?, false, &mut out),
            Event::GeneralRef(r) => {
                let c = match r.resolve_char_ref().ok()? {
                    Some(c) => c,
                    None => match r.decode().ok()?.as_ref() {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "quot" => '"',
                        "apos" => '\'',
                        _ => return None,
                    },
                };
                escape(&c.to_string(), false, &mut out);
            }
            Event::Comment(c) => {
                out.push_str("<!--");
                out.push_str(&c.decode().ok()?);
                out.push_str("-->");
            }
            Event::PI(p) => {
                out.push_str("<?");
                out.push_str(&String::from_utf8_lossy(&p));
                out.push_str("?>");
            }
            Event::Decl(_) | Event::DocType(_) => {}
            Event::Eof => break,
        }
    }
    stack.is_empty().then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equal_nodes_compare_equal() {
        let a = canonical(r#"<p xmlns="urn:t" b="2" a='1'><q/>x &amp; y</p>"#);
        let b = canonical(r#"<t:p xmlns:t="urn:t" a="1" b="2"><t:q></t:q>x &#38; y</t:p>"#);
        assert_eq!(a, b);
        assert_eq!(
            a,
            "<Q{urn:t}p a=\"1\" b=\"2\"><Q{urn:t}q></Q{urn:t}q>x &amp; y</Q{urn:t}p>"
        );
    }

    #[test]
    fn different_nodes_differ() {
        assert_ne!(canonical("<a>x</a>"), canonical("<a> x</a>"));
        assert_ne!(canonical("<a x=\"1\"/>"), canonical("<a x=\"2\"/>"));
    }

    #[test]
    fn text_and_broken_input() {
        assert_eq!(canonical("plain"), "plain");
        assert_eq!(canonical("<a>"), "<a>");
    }
}
