//! The `json` output method (Serialization 3.1, section 10).

use std::collections::HashSet;

use urdr_xdm::{AtomicValue, Item, NodeKind, Payload, Sequence, XdmError, XdmResult};

use crate::direct;
use crate::output::Out;
use crate::params::{JsonNodes, Method, Params};

/// Escapes a JSON string body (no character maps, no normalization).
/// Serialization 3.1 escapes the solidus too. Characters the encoding
/// lacks become `\uXXXX` escapes.
fn escape(s: &str, out: &mut Out<'_>) {
    for c in s.chars() {
        match c {
            '"' => out.push("\\\""),
            '\\' => out.push("\\\\"),
            '/' => out.push("\\/"),
            '\n' => out.push("\\n"),
            '\r' => out.push("\\r"),
            '\t' => out.push("\\t"),
            '\u{8}' => out.push("\\b"),
            '\u{c}' => out.push("\\f"),
            c if u32::from(c) < 0x20
                || (0x7F..=0x9F).contains(&u32::from(c))
                || !out.encodable(c) =>
            {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    out.push(&format!("\\u{u:04X}"));
                }
            }
            c => out.buf.push(c),
        }
    }
}

/// Writes a string: character maps (written as is), then normalization
/// and escaping of the rest.
fn string(s: &str, out: &mut Out<'_>) {
    out.push("\"");
    let mut start = 0;
    for (i, c) in s.char_indices() {
        if let Some(m) = out.mapped(c) {
            let run = out.normalize(&s[start..i]).into_owned();
            escape(&run, out);
            out.push(m);
            start = i + c.len_utf8();
        }
    }
    let run = out.normalize(&s[start..]).into_owned();
    escape(&run, out);
    out.push("\"");
}

fn atomic(a: &AtomicValue, out: &mut Out<'_>) -> XdmResult<()> {
    match a.payload() {
        Payload::Boolean(b) => out.push(if *b { "true" } else { "false" }),
        Payload::Double(d) if !d.is_finite() => return Err(non_finite()),
        Payload::Float(f) if !f.is_finite() => return Err(non_finite()),
        Payload::Integer(_) | Payload::Decimal(_) | Payload::Double(_) | Payload::Float(_) => {
            out.push(&urdr_xsd_types::to_string(a));
        }
        _ => string(&urdr_xsd_types::to_string(a), out),
    }
    Ok(())
}

fn non_finite() -> XdmError {
    XdmError::new(
        "SERE0020",
        "NaN and infinity cannot be written as JSON numbers",
    )
}

struct Json<'a> {
    params: &'a Params,
    level: usize,
}

impl Json<'_> {
    fn newline(&self, out: &mut Out<'_>) {
        if self.params.indent {
            out.push("\n");
            for _ in 0..self.level {
                out.push("  ");
            }
        }
    }

    fn sequence(&mut self, seq: &Sequence, out: &mut Out<'_>) -> XdmResult<()> {
        match seq.as_slice() {
            [] => {
                out.push("null");
                Ok(())
            }
            [item] => self.item(item, out),
            _ => Err(XdmError::new(
                "SERE0023",
                "a sequence of more than one item cannot be written as JSON",
            )),
        }
    }

    /// Writes a value of the direct mapping.
    fn value(&mut self, value: &direct::Value, out: &mut Out<'_>) {
        match value {
            direct::Value::String(s) => string(s, out),
            direct::Value::Array(members) => {
                out.push("[");
                self.level += 1;
                for (i, member) in members.iter().enumerate() {
                    if i > 0 {
                        out.push(",");
                    }
                    self.newline(out);
                    self.value(member, out);
                }
                self.level -= 1;
                if !members.is_empty() {
                    self.newline(out);
                }
                out.push("]");
            }
            direct::Value::Object(members) => {
                out.push("{");
                self.level += 1;
                for (i, (key, member)) in members.iter().enumerate() {
                    if i > 0 {
                        out.push(",");
                    }
                    self.newline(out);
                    string(key, out);
                    out.push(if self.params.indent { ": " } else { ":" });
                    self.value(member, out);
                }
                self.level -= 1;
                if !members.is_empty() {
                    self.newline(out);
                }
                out.push("}");
            }
        }
    }

    fn item(&mut self, item: &Item, out: &mut Out<'_>) -> XdmResult<()> {
        match item {
            Item::Atomic(a) => atomic(a, out),
            Item::Node(n) => match n.kind() {
                NodeKind::Attribute if self.params.json_attribute_values => {
                    string(&n.string_value(), out);
                    Ok(())
                }
                NodeKind::Attribute | NodeKind::Namespace => Err(XdmError::new(
                    "SENR0001",
                    "an attribute or namespace node cannot be written as JSON",
                )),
                _ if self.params.json_nodes == JsonNodes::Direct => {
                    let value = direct::node(n, &self.params.json_arrays);
                    self.value(&value, out);
                    Ok(())
                }
                _ => {
                    let mut params = self.params.clone();
                    params.method = match self.params.json_node_output_method {
                        Method::Json | Method::Adaptive => Method::Xml,
                        m => m,
                    };
                    params.omit_xml_declaration = true;
                    params.indent = false;
                    let text = crate::serialize(&Sequence::one(n.clone()), &params)?;
                    out.push("\"");
                    escape(&text, out);
                    out.push("\"");
                    Ok(())
                }
            },
            Item::Array(a) => {
                out.push("[");
                self.level += 1;
                for (i, member) in a.members().iter().enumerate() {
                    if i > 0 {
                        out.push(",");
                    }
                    self.newline(out);
                    self.sequence(member, out)?;
                }
                self.level -= 1;
                if !a.is_empty() {
                    self.newline(out);
                }
                out.push("]");
                Ok(())
            }
            Item::Map(m) => {
                out.push("{");
                self.level += 1;
                let mut seen = HashSet::new();
                for (i, (key, value)) in m.iter().enumerate() {
                    let key = urdr_xsd_types::to_string(key);
                    if !self.params.allow_duplicate_names && !seen.insert(key.clone()) {
                        return Err(XdmError::new(
                            "SERE0022",
                            format!("the key \"{key}\" occurs twice in a JSON object"),
                        ));
                    }
                    if i > 0 {
                        out.push(",");
                    }
                    self.newline(out);
                    string(&key, out);
                    out.push(if self.params.indent { ": " } else { ":" });
                    self.sequence(value, out)?;
                }
                self.level -= 1;
                if !m.is_empty() {
                    self.newline(out);
                }
                out.push("}");
                Ok(())
            }
            Item::Function(_) => Err(XdmError::new(
                "SERE0021",
                "a function item cannot be written as JSON",
            )),
        }
    }
}

pub(crate) fn serialize(sequence: &Sequence, params: &Params, out: &mut Out<'_>) -> XdmResult<()> {
    Json { params, level: 0 }.sequence(sequence, out)
}
