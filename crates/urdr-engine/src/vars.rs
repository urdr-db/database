//! External variable values: from the request's [`Value`]s to XDM items.

use std::collections::HashMap;

use urdr_xdm::{AtomicType, AtomicValue, Item, Sequence, XdmArray, XdmMap};
use urdr_xq_exec::{Interrupt, Reservation, VarName};
use urdr_xq_plan::Span;

use crate::error::{EngineError, ErrorCode};
use crate::query::Value;

/// The XML Schema namespace.
const XS: &str = "http://www.w3.org/2001/XMLSchema";

fn w3c(code: &'static str, message: String) -> EngineError {
    EngineError {
        code: ErrorCode {
            namespace_uri: crate::W3C_ERRORS,
            prefix: "err",
            local_name: code,
        },
        message,
        span: None,
    }
}

/// Converts the request's variables. A name given twice is an error.
///
/// The text of the values counts against the memory of `interrupt`'s
/// query until the reservation returned is dropped: the request holds
/// it while the query runs. XML values are parsed into trees, which
/// count as well, for as long as they live: while one is parsed, at an
/// estimate from the length of its text
/// ([`urdr_xq_exec::parse_estimate`]), and then at the tree's own size.
/// Values too large for the query's memory, or for what the server's
/// queries may hold together, fail with `urdr:LIMT0001` or
/// `urdr:LIMT0005` before they are parsed.
pub(crate) fn convert(
    variables: &[(String, String, Vec<Value>)],
    interrupt: &Interrupt,
) -> Result<(HashMap<VarName, Sequence>, Reservation), EngineError> {
    let text: usize = variables
        .iter()
        .flat_map(|(_, _, values)| values)
        .map(text_len)
        .sum();
    let held = interrupt.reserve(text, Span::default()).map_err(|e| {
        let code = if e.code == "LIMT0005" {
            ErrorCode::LIMT0005
        } else {
            ErrorCode::LIMT0001
        };
        EngineError::new(
            code,
            format!(
                "the external variables' values take {text} bytes: {}",
                e.message
            ),
        )
    })?;
    let mut out = HashMap::new();
    for (namespace, local, values) in variables {
        let name = VarName {
            namespace: namespace.as_str().into(),
            local: local.as_str().into(),
        };
        let mut items = Vec::new();
        for v in values {
            value(v, &name, interrupt, &mut items)?;
        }
        if out.insert(name.clone(), Sequence::from(items)).is_some() {
            return Err(w3c(
                "XQST0049",
                format!("the variable {name} is given twice"),
            ));
        }
    }
    Ok((out, held))
}

/// The bytes of a value's text as the request holds it.
fn text_len(v: &Value) -> usize {
    match v {
        Value::String(s) | Value::Xml(s) | Value::Json(s) => s.len(),
        Value::Atomic { type_name, lexical } => type_name.len() + lexical.len(),
        Value::Integer(_) | Value::Double(_) | Value::Boolean(_) => 0,
    }
}

fn value(
    v: &Value,
    name: &VarName,
    interrupt: &Interrupt,
    out: &mut Vec<Item>,
) -> Result<(), EngineError> {
    let atomic = match v {
        Value::String(s) => AtomicValue::string(s.as_str()),
        Value::Integer(i) => AtomicValue::integer(*i),
        Value::Double(d) => AtomicValue::double(*d),
        Value::Boolean(b) => AtomicValue::boolean(*b),
        Value::Atomic { type_name, lexical } => typed(type_name, lexical, name)?,
        Value::Xml(xml) => {
            let mut held = interrupt
                .reserve(urdr_xq_exec::parse_estimate(xml.len()), Span::default())
                .map_err(|e| too_large(&e, name))?;
            let tree =
                urdr_xml_parse::parse_tree(xml.as_bytes(), urdr_xml_parse::ParseOptions::default())
                    .map_err(|e| {
                        EngineError::new(
                            ErrorCode::DOC0001,
                            format!(
                                "the XML for {name} is not well-formed: {} (at byte {})",
                                e.message(),
                                e.offset()
                            ),
                        )
                    })?;
            held.resize(tree.heap_bytes(), Span::default())
                .map_err(|e| too_large(&e, name))?;
            // Counted until the tree is dropped, whichever run of the
            // query holds it last.
            let root = tree.root_handle();
            let _ = root.tree().keep_until_dropped(Box::new(held));
            out.push(Item::Node(root));
            return Ok(());
        }
        Value::Json(text) => {
            let json: serde_json::Value = serde_json::from_str(text)
                .map_err(|e| w3c("FOJS0001", format!("the JSON for {name} is not valid: {e}")))?;
            out.extend(json_items(&json));
            return Ok(());
        }
    };
    out.push(Item::Atomic(atomic));
    Ok(())
}

/// The memory limit error `e`, saying which variable's XML did not fit.
fn too_large(e: &urdr_xq_exec::DynamicError, name: &VarName) -> EngineError {
    let code = if e.code == "LIMT0005" {
        ErrorCode::LIMT0005
    } else {
        ErrorCode::LIMT0001
    };
    EngineError::new(code, format!("the XML for {name}: {}", e.message))
}

/// A value of a named atomic type: `xs:date`, `Q{...XMLSchema}date` or
/// `date`.
fn typed(type_name: &str, lexical: &str, name: &VarName) -> Result<AtomicValue, EngineError> {
    let local = type_name
        .strip_prefix("xs:")
        .or_else(|| type_name.strip_prefix(&format!("Q{{{XS}}}")))
        .unwrap_or(type_name);
    let ty = AtomicType::from_local_name(local)
        .filter(|t| *t != AtomicType::AnyAtomicType)
        .ok_or_else(|| {
            w3c(
                "XPST0051",
                format!("{type_name} (for {name}) is not a known atomic type"),
            )
        })?;
    urdr_xsd_types::parse(ty, lexical, &urdr_xsd_types::NoPrefixes)
        .map_err(|e| w3c(e.code(), format!("{name}: {}", e.message())))
}

/// JSON as `fn:parse-json` reads it: objects become maps, arrays become
/// arrays, numbers `xs:double`, and `null` the empty sequence. For a key
/// given twice, the last value wins.
fn json_items(v: &serde_json::Value) -> Vec<Item> {
    match v {
        serde_json::Value::Null => Vec::new(),
        serde_json::Value::Bool(b) => vec![Item::Atomic(AtomicValue::boolean(*b))],
        serde_json::Value::Number(n) => {
            vec![Item::Atomic(AtomicValue::double(
                n.as_f64().unwrap_or(f64::NAN),
            ))]
        }
        serde_json::Value::String(s) => vec![Item::Atomic(AtomicValue::string(s.as_str()))],
        serde_json::Value::Array(a) => {
            let mut array = XdmArray::new();
            for m in a {
                array.push(Sequence::from(json_items(m)));
            }
            vec![Item::Array(array)]
        }
        serde_json::Value::Object(o) => {
            let mut map = XdmMap::new();
            for (k, m) in o {
                map.insert(
                    AtomicValue::string(k.as_str()),
                    Sequence::from(json_items(m)),
                );
            }
            vec![Item::Map(map)]
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn one(v: Value) -> Result<Vec<Item>, EngineError> {
        let (vars, _text) = convert(&[(String::new(), "x".into(), vec![v])], &Interrupt::new())?;
        Ok(vars.into_values().next().unwrap().iter().cloned().collect())
    }

    fn atomic_type(v: Value) -> AtomicType {
        match &one(v).unwrap()[..] {
            [Item::Atomic(a)] => a.type_annotation(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn atomic_values() {
        assert_eq!(atomic_type(Value::String("a".into())), AtomicType::String);
        assert_eq!(atomic_type(Value::Integer(3)), AtomicType::Integer);
        assert_eq!(atomic_type(Value::Double(0.5)), AtomicType::Double);
        assert_eq!(atomic_type(Value::Boolean(true)), AtomicType::Boolean);
        for name in ["xs:date", "Q{http://www.w3.org/2001/XMLSchema}date", "date"] {
            let v = Value::Atomic {
                type_name: name.into(),
                lexical: "2026-11-19".into(),
            };
            assert_eq!(atomic_type(v), AtomicType::Date, "{name}");
        }
    }

    #[test]
    fn bad_values() {
        let code = |v| one(v).unwrap_err().code.to_string();
        let atomic = |t: &str, l: &str| Value::Atomic {
            type_name: t.into(),
            lexical: l.into(),
        };
        assert_eq!(code(atomic("xs:date", "yesterday")), "err:FORG0001");
        assert_eq!(code(atomic("xs:nope", "1")), "err:XPST0051");
        assert_eq!(code(Value::Xml("<a>".into())), "urdr:DOC0001");
        assert_eq!(code(Value::Json("{".into())), "err:FOJS0001");
        let twice = convert(
            &[
                (String::new(), "x".into(), vec![]),
                (String::new(), "x".into(), vec![]),
            ],
            &Interrupt::new(),
        );
        assert_eq!(twice.unwrap_err().code.to_string(), "err:XQST0049");
    }

    #[test]
    fn xml_and_json() {
        match &one(Value::Xml("<a>1</a>".into())).unwrap()[..] {
            [Item::Node(n)] => assert_eq!(n.string_value(), "1"),
            other => panic!("{other:?}"),
        }
        match &one(Value::Json(r#"{"a": [1, null, "x"]}"#.into())).unwrap()[..] {
            [Item::Map(m)] => {
                let a = m.get(&AtomicValue::string("a")).unwrap();
                match a.iter().next().unwrap() {
                    Item::Array(arr) => {
                        assert_eq!(arr.len(), 3);
                        assert!(arr.get(1).unwrap().is_empty());
                    }
                    other => panic!("{other:?}"),
                }
            }
            other => panic!("{other:?}"),
        }
        assert!(one(Value::Json("null".into())).unwrap().is_empty());
    }
}
