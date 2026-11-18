//! The `json` output method (Serialization 3.1, section 10).

use std::collections::HashSet;

use urdr_xdm::{AtomicValue, Item, NodeKind, Payload, Sequence, XdmError, XdmResult};

use crate::{Method, Params, not_implemented, xml};

/// Writes a JSON string literal. Serialization 3.1 escapes the solidus too.
fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' => out.push_str("\\/"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if u32::from(c) < 0x20 || (0x7F..=0x9F).contains(&u32::from(c)) => {
                out.push_str(&format!("\\u{:04X}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_atomic(a: &AtomicValue, out: &mut String) -> XdmResult<()> {
    match a.payload() {
        Payload::Boolean(b) => out.push_str(if *b { "true" } else { "false" }),
        Payload::Double(d) if !d.is_finite() => return Err(non_finite()),
        Payload::Float(f) if !f.is_finite() => return Err(non_finite()),
        Payload::Integer(_) | Payload::Decimal(_) | Payload::Double(_) | Payload::Float(_) => {
            out.push_str(&urdr_xsd_types::to_string(a));
        }
        _ => write_string(&urdr_xsd_types::to_string(a), out),
    }
    Ok(())
}

fn non_finite() -> XdmError {
    XdmError::new(
        "SERE0020",
        "NaN and infinity cannot be written as JSON numbers",
    )
}

fn write_sequence(seq: &Sequence, params: &Params, out: &mut String) -> XdmResult<()> {
    match seq.len() {
        0 => {
            out.push_str("null");
            Ok(())
        }
        1 => match seq.get(0) {
            Some(item) => write_item(item, params, out),
            None => Ok(()),
        },
        _ => Err(XdmError::new(
            "SERE0023",
            "a sequence of more than one item cannot be written as JSON",
        )),
    }
}

fn write_item(item: &Item, params: &Params, out: &mut String) -> XdmResult<()> {
    match item {
        Item::Atomic(a) => write_atomic(a, out),
        Item::Node(n) => match n.kind() {
            // Urdr extension: see the crate documentation.
            NodeKind::Attribute => {
                write_string(&n.string_value(), out);
                Ok(())
            }
            _ => {
                if params.json_node_output_method != Method::Xml {
                    return Err(not_implemented(params.json_node_output_method));
                }
                let mut s = String::new();
                xml::write_node(n, &Vec::new(), &mut s)?;
                write_string(&s, out);
                Ok(())
            }
        },
        Item::Array(a) => {
            out.push('[');
            for (i, member) in a.members().iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_sequence(member, params, out)?;
            }
            out.push(']');
            Ok(())
        }
        Item::Map(m) => {
            out.push('{');
            let mut seen = HashSet::new();
            for (i, (key, value)) in m.iter().enumerate() {
                let key = urdr_xsd_types::to_string(key);
                if !params.allow_duplicate_names && !seen.insert(key.clone()) {
                    return Err(XdmError::new(
                        "SERE0022",
                        format!("the key \"{key}\" occurs twice in a JSON object"),
                    ));
                }
                if i > 0 {
                    out.push(',');
                }
                write_string(&key, out);
                out.push(':');
                write_sequence(value, params, out)?;
            }
            out.push('}');
            Ok(())
        }
        Item::Function(_) => Err(XdmError::new(
            "SERE0021",
            "a function item cannot be written as JSON",
        )),
    }
}

pub(crate) fn serialize(sequence: &Sequence, params: &Params) -> XdmResult<String> {
    let mut out = String::new();
    write_sequence(sequence, params, &mut out)?;
    Ok(out)
}
