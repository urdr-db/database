//! The `xml` output method.

use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, NodeKind, Sequence, XdmError, XdmResult};

use crate::Params;

/// Escapes text content.
pub(crate) fn escape_text(s: &str, out: &mut String) {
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
pub(crate) fn escape_attribute(s: &str, out: &mut String) {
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

/// Namespace bindings already written by enclosing elements.
pub(crate) type Scope = Vec<(Arc<str>, Arc<str>)>;

/// The namespace declarations an element needs on top of `outer`, as
/// `(prefix, uri)` with an empty URI undeclaring the default namespace.
pub(crate) fn needed_namespaces(node: &NodeHandle, outer: &Scope) -> (Scope, Scope) {
    let mut inner: Scope = node
        .tree()
        .in_scope_namespaces(node.key())
        .into_iter()
        .filter(|(p, _)| &**p != "xml")
        .collect();
    let mut decls: Scope = inner
        .iter()
        .filter(|binding| !outer.contains(binding))
        .cloned()
        .collect();
    let has_default = |s: &Scope| s.iter().any(|(p, _)| p.is_empty());
    if has_default(outer) && !has_default(&inner) {
        decls.push((Arc::from(""), Arc::from("")));
    }
    inner.sort();
    (decls, inner)
}

fn write_name(node: &NodeHandle, out: &mut String) {
    if let Some(name) = node.name() {
        if let Some(p) = name.prefix() {
            out.push_str(p);
            out.push(':');
        }
        out.push_str(name.local_name());
    }
}

/// Writes a node with the XML method's rules.
pub(crate) fn write_node(node: &NodeHandle, scope: &Scope, out: &mut String) -> XdmResult<()> {
    match node.kind() {
        NodeKind::Document => {
            for child in node.children() {
                write_node(&child, scope, out)?;
            }
        }
        NodeKind::Element => {
            let (decls, inner) = needed_namespaces(node, scope);
            out.push('<');
            write_name(node, out);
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
            for attr in node.attributes() {
                out.push(' ');
                write_name(&attr, out);
                out.push_str("=\"");
                escape_attribute(&attr.string_value(), out);
                out.push('"');
            }
            let mut children = node.children().peekable();
            if children.peek().is_none() {
                out.push_str("/>");
            } else {
                out.push('>');
                for child in children {
                    write_node(&child, &inner, out)?;
                }
                out.push_str("</");
                write_name(node, out);
                out.push('>');
            }
        }
        NodeKind::Text => escape_text(&node.string_value(), out),
        NodeKind::Comment => {
            out.push_str("<!--");
            out.push_str(&node.string_value());
            out.push_str("-->");
        }
        NodeKind::ProcessingInstruction => {
            out.push_str("<?");
            write_name(node, out);
            let data = node.string_value();
            if !data.is_empty() {
                out.push(' ');
                out.push_str(&data);
            }
            out.push_str("?>");
        }
        kind @ (NodeKind::Attribute | NodeKind::Namespace) => {
            return Err(XdmError::new(
                "SENR0001",
                format!("an {kind:?} node cannot be serialized on its own with the XML method"),
            ));
        }
    }
    Ok(())
}

/// Sequence normalization (Serialization 3.1, section 2) followed by the
/// XML method. Adjacent atomic values are separated by a space.
pub(crate) fn serialize(sequence: &Sequence, params: &Params) -> XdmResult<String> {
    let mut out = String::new();
    if !params.omit_xml_declaration {
        out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    }
    let mut previous_atomic = false;
    let mut items: Vec<Item> = sequence.iter().cloned().collect();
    items.reverse();
    while let Some(item) = items.pop() {
        match item {
            Item::Atomic(a) => {
                if previous_atomic {
                    out.push(' ');
                }
                escape_text(&urdr_xsd_types::to_string(&a), &mut out);
                previous_atomic = true;
            }
            Item::Node(n) => {
                write_node(&n, &Vec::new(), &mut out)?;
                previous_atomic = false;
            }
            Item::Array(a) => {
                // Arrays are flattened into their members.
                for member in a.members().iter().rev() {
                    items.extend(member.iter().rev().cloned());
                }
            }
            Item::Map(_) | Item::Function(_) => {
                return Err(XdmError::new(
                    "SENR0001",
                    "a function item or map cannot be serialized with the XML method",
                ));
            }
        }
    }
    Ok(out)
}
