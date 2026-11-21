//! The direct XML-to-JSON mapping (decision `xml-to-json`, work package
//! P1-07): element and document nodes as plain JSON objects, with no XML
//! strings in them.
//!
//! - An element is a member named by its prefixed name:
//!   `<entry/>` is `{"entry": ""}`.
//! - Its attributes are `"@name"` members, in document order.
//! - An element with only text is a string; with attributes too, the text
//!   is the `"#text"` member. An empty element without attributes is `""`.
//! - Child elements are members named by their prefixed names. Siblings
//!   with the same name become one array, and so does every element named
//!   in the `arrays` list, even when it occurs once.
//! - Mixed content (child elements and text that is not only whitespace)
//!   keeps both forms: `"#text"` is the element's whole text and
//!   `"#content"` the parts in order, strings and one-member objects.
//! - Values stay strings. Whitespace-only text between elements, comments,
//!   processing instructions and namespace declarations are left out.
//! - A document is its children mapped as an element's content.

use urdr_xdm::{NodeHandle, NodeKind};

/// A JSON value built from nodes, written by the JSON method's writer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Value {
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

/// The direct mapping of an element, document, text, comment or
/// processing-instruction node. Attributes and namespace nodes are not
/// mapped here: the JSON method decides what to do with them on their own.
pub(crate) fn node(node: &NodeHandle, arrays: &[String]) -> Value {
    match node.kind() {
        NodeKind::Element => Value::Object(vec![(name(node), element(node, arrays))]),
        NodeKind::Document => content(node, Vec::new(), arrays),
        _ => Value::String(node.string_value()),
    }
}

/// The prefixed name of an element or attribute: `tei:hi`, `xml:lang`,
/// or the local name when there is no prefix.
fn name(node: &NodeHandle) -> String {
    let Some(qname) = node.name() else {
        return String::new();
    };
    match qname.prefix() {
        Some(prefix) if !prefix.is_empty() => format!("{prefix}:{}", qname.local_name()),
        _ => qname.local_name().to_owned(),
    }
}

/// An element's value: its attributes, then its content.
fn element(element: &NodeHandle, arrays: &[String]) -> Value {
    let attributes = element
        .attributes()
        .map(|a| (format!("@{}", name(&a)), Value::String(a.string_value())))
        .collect();
    content(element, attributes, arrays)
}

/// Whitespace as XML defines it: space, tab, carriage return, line feed.
fn is_whitespace(s: &str) -> bool {
    s.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

/// The content of an element or document, after `members` (its
/// attributes).
fn content(parent: &NodeHandle, mut members: Vec<(String, Value)>, arrays: &[String]) -> Value {
    let children: Vec<NodeHandle> = parent
        .children()
        .filter(|c| matches!(c.kind(), NodeKind::Element | NodeKind::Text))
        .collect();
    let has_elements = children.iter().any(|c| c.kind() == NodeKind::Element);
    if !has_elements {
        let text = parent.string_value();
        if members.is_empty() {
            return Value::String(text);
        }
        if !text.is_empty() {
            members.push(("#text".to_owned(), Value::String(text)));
        }
        return Value::Object(members);
    }
    let mixed = children
        .iter()
        .any(|c| c.kind() == NodeKind::Text && !is_whitespace(&c.string_value()));
    if mixed {
        let parts = children
            .iter()
            .map(|c| match c.kind() {
                NodeKind::Element => Value::Object(vec![(name(c), element(c, arrays))]),
                _ => Value::String(c.string_value()),
            })
            .collect();
        members.push(("#text".to_owned(), Value::String(parent.string_value())));
        members.push(("#content".to_owned(), Value::Array(parts)));
        return Value::Object(members);
    }
    // Element-only content: group siblings by name, in the order each name
    // first occurs.
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for child in children.iter().filter(|c| c.kind() == NodeKind::Element) {
        let key = name(child);
        let value = element(child, arrays);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, values)) => values.push(value),
            None => groups.push((key, vec![value])),
        }
    }
    for (key, mut values) in groups {
        let value = if values.len() == 1 && !arrays.contains(&key) {
            values.remove(0)
        } else {
            Value::Array(values)
        };
        members.push((key, value));
    }
    Value::Object(members)
}

/// Reads the `arrays` list: names separated by whitespace or commas.
pub(crate) fn array_names(value: &str) -> Vec<String> {
    value
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
