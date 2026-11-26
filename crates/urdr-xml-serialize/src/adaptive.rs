//! The `adaptive` output method (Serialization 3.1, section 10): every
//! item in a readable form, for debugging and interactive use.
//!
//! The method is meant to write any value without a serialization error,
//! and what happens when one would arise is implementation-defined. Urdr
//! recovers from a character the output encoding lacks: it is written as
//! a hexadecimal character reference wherever it stands, in a comment, a
//! name or an atomic value too (`<!--&#xAA;-->`, `"&#xAA;"`).

use urdr_xdm::{AtomicType, AtomicValue, Item, NodeKind, Payload, Sequence, XdmResult};

use crate::output::{Escape, Out};
use crate::params::{Method, Params};

/// A double as `format-number($d, '0.0##########################e0')`:
/// `1.0e0`, `1.5e3`, `-2.0e-7`.
fn double(d: f64) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.is_infinite() {
        return if d > 0.0 { "INF" } else { "-INF" }.into();
    }
    if d == 0.0 {
        return if d.is_sign_negative() {
            "-0.0e0"
        } else {
            "0.0e0"
        }
        .into();
    }
    let s = format!("{d:e}");
    let (mantissa, exponent) = s.split_once('e').unwrap_or((&s, "0"));
    if mantissa.contains('.') {
        format!("{mantissa}e{exponent}")
    } else {
        format!("{mantissa}.0e{exponent}")
    }
}

/// The prefixes XQuery predeclares for the built-in function namespaces.
fn standard_prefix(uri: &str) -> Option<&'static str> {
    Some(match uri {
        "http://www.w3.org/2005/xpath-functions" => "fn",
        "http://www.w3.org/2005/xpath-functions/math" => "math",
        "http://www.w3.org/2005/xpath-functions/map" => "map",
        "http://www.w3.org/2005/xpath-functions/array" => "array",
        "http://www.w3.org/2001/XMLSchema" => "xs",
        _ => return None,
    })
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn atomic(a: &AtomicValue) -> String {
    let ty = a.type_annotation();
    match a.payload() {
        Payload::String(s) => quoted(s),
        Payload::Boolean(b) => if *b { "true()" } else { "false()" }.into(),
        Payload::Integer(_) | Payload::Decimal(_) => urdr_xsd_types::to_string(a),
        Payload::Double(d) => double(*d),
        Payload::QName(q) if ty == AtomicType::QName => {
            format!("Q{{{}}}{}", q.namespace().unwrap_or(""), q.local_name())
        }
        _ => format!(
            "xs:{}({})",
            ty.primitive().local_name(),
            quoted(&urdr_xsd_types::to_string(a))
        ),
    }
}

struct Adaptive<'a> {
    params: &'a Params,
}

impl Adaptive<'_> {
    fn item(&self, item: &Item, out: &mut Out<'_>) -> XdmResult<()> {
        match item {
            Item::Atomic(a) => out.text(&atomic(a), Escape::None),
            Item::Node(n) => match n.kind() {
                NodeKind::Attribute => {
                    let name = n.name().map_or_else(String::new, |q| match q.prefix() {
                        Some(p) => format!("{p}:{}", q.local_name()),
                        None => q.local_name().to_owned(),
                    });
                    out.raw(&name)?;
                    out.push("=\"");
                    out.text(&n.string_value(), Escape::XmlAttribute)?;
                    out.push("\"");
                    Ok(())
                }
                NodeKind::Namespace => {
                    let prefix = n
                        .name()
                        .map(|q| q.local_name().to_owned())
                        .unwrap_or_default();
                    out.push("xmlns");
                    if !prefix.is_empty() {
                        out.push(":");
                        out.raw(&prefix)?;
                    }
                    out.push("=\"");
                    out.text(&n.string_value(), Escape::XmlAttribute)?;
                    out.push("\"");
                    Ok(())
                }
                _ => {
                    let mut params = self.params.clone();
                    // The XML method with the parameters as they are: an
                    // XML declaration unless `omit-xml-declaration` is
                    // set (Serialization 3.1, section 10).
                    params.method = Method::Xml;
                    params.item_separator = None;
                    // It recovers as this method does.
                    let xml = Out::new(&params)?.recovering();
                    out.push(&crate::write(&Sequence::one(n.clone()), &params, xml)?);
                    Ok(())
                }
            },
            Item::Array(a) => {
                out.push("[");
                for (i, member) in a.members().iter().enumerate() {
                    if i > 0 {
                        out.push(",");
                    }
                    self.member(member, out)?;
                }
                out.push("]");
                Ok(())
            }
            Item::Map(m) => {
                out.push("map{");
                for (i, (key, value)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(",");
                    }
                    out.text(&atomic(key), Escape::None)?;
                    out.push(":");
                    self.member(value, out)?;
                }
                out.push("}");
                Ok(())
            }
            Item::Function(f) => {
                let name = match f.name() {
                    Some(q) => match q.prefix() {
                        Some(p) if !p.is_empty() => format!("{p}:{}", q.local_name()),
                        _ => match q.namespace().and_then(standard_prefix) {
                            Some(p) => format!("{p}:{}", q.local_name()),
                            None => {
                                format!("Q{{{}}}{}", q.namespace().unwrap_or(""), q.local_name())
                            }
                        },
                    },
                    None => "(anonymous-function)".to_owned(),
                };
                out.raw(&format!("{name}#{}", f.arity()))
            }
        }
    }

    /// A member of an array or a value of a map: one item as is, any
    /// other sequence in parentheses.
    fn member(&self, seq: &Sequence, out: &mut Out<'_>) -> XdmResult<()> {
        if let [item] = seq.as_slice() {
            return self.item(item, out);
        }
        out.push("(");
        for (i, item) in seq.iter().enumerate() {
            if i > 0 {
                out.push(",");
            }
            self.item(item, out)?;
        }
        out.push(")");
        Ok(())
    }
}

pub(crate) fn serialize(sequence: &Sequence, params: &Params, out: &mut Out<'_>) -> XdmResult<()> {
    let separator = params.item_separator.as_deref().unwrap_or("\n");
    let a = Adaptive { params };
    for (i, item) in sequence.iter().enumerate() {
        if i > 0 {
            out.text(separator, Escape::None)?;
        }
        a.item(item, out)?;
    }
    Ok(())
}
