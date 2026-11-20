//! Canonical XML 1.1 (with comments), for comparing documents.

use urdr_xdm::{NodeHandle, NodeKind};

use crate::markup::{Scope, needed_namespaces};

/// Writes `node` as Canonical XML 1.1 with comments: no XML or document
/// type declaration, empty elements as start and end tag pairs, namespace
/// declarations only where they change and sorted by prefix, attributes
/// sorted by namespace URI and local name, and the canonical escapes.
///
/// Two documents are canonical-equal when this gives the same string.
#[must_use]
pub fn canonical(node: &NodeHandle) -> String {
    let mut out = String::new();
    write(node, &Vec::new(), &mut out);
    out
}

fn name(node: &NodeHandle) -> String {
    node.name().map_or_else(String::new, |n| match n.prefix() {
        Some(p) => format!("{p}:{}", n.local_name()),
        None => n.local_name().to_owned(),
    })
}

fn write(node: &NodeHandle, scope: &Scope, out: &mut String) {
    match node.kind() {
        NodeKind::Document => {
            let mut seen_element = false;
            // Outside the document element, a line feed separates nodes
            // from the element (C14N 1.1, section 2.3).
            for child in node.children() {
                if child.kind() == NodeKind::Element {
                    seen_element = true;
                    write(&child, scope, out);
                } else if seen_element {
                    out.push('\n');
                    write(&child, scope, out);
                } else {
                    write(&child, scope, out);
                    out.push('\n');
                }
            }
        }
        NodeKind::Element => {
            let (mut decls, inner) = needed_namespaces(node, scope);
            decls.sort();
            let n = name(node);
            out.push('<');
            out.push_str(&n);
            for (prefix, uri) in &decls {
                out.push_str(" xmlns");
                if !prefix.is_empty() {
                    out.push(':');
                    out.push_str(prefix);
                }
                out.push_str("=\"");
                escape_attribute(uri, out);
                out.push('"');
            }
            let mut attrs: Vec<_> = node
                .attributes()
                .map(|a| {
                    let qn = a.name();
                    let key = (
                        qn.as_ref().and_then(|q| q.namespace().map(str::to_owned)),
                        qn.as_ref().map(|q| q.local_name().to_owned()),
                    );
                    (key, name(&a), a.string_value())
                })
                .collect();
            attrs.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, n, v) in attrs {
                out.push(' ');
                out.push_str(&n);
                out.push_str("=\"");
                escape_attribute(&v, out);
                out.push('"');
            }
            out.push('>');
            for child in node.children() {
                write(&child, &inner, out);
            }
            out.push_str("</");
            out.push_str(&n);
            out.push('>');
        }
        NodeKind::Text => escape_text(&node.string_value(), out),
        NodeKind::Comment => {
            out.push_str("<!--");
            out.push_str(&node.string_value());
            out.push_str("-->");
        }
        NodeKind::ProcessingInstruction => {
            out.push_str("<?");
            out.push_str(&name(node));
            let data = node.string_value();
            if !data.is_empty() {
                out.push(' ');
                out.push_str(&data);
            }
            out.push_str("?>");
        }
        NodeKind::Attribute | NodeKind::Namespace => {
            escape_attribute(&node.string_value(), out);
        }
    }
}

/// Escapes text content.
fn escape_text(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#xD;"),
            c => out.push(c),
        }
    }
}

/// Escapes an attribute value written between double quotes.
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

