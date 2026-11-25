//! `fn:json-to-xml` and `fn:xml-to-json` (Functions and Operators 3.1,
//! sections 17.5.3 and 17.5.4): JSON as XML in the
//! `http://www.w3.org/2005/xpath-functions` namespace.

use std::sync::Arc;

use urdr_xdm::{AtomicValue, Item, NodeHandle, NodeKind, QName, Sequence, XdmError, XdmResult};
use urdr_xml_parse::TreeBuilder;

use super::json::{self, Duplicates, Fallback, JChar, Json, StringRules};

/// The namespace of the XML representation of JSON.
pub const FN_NAMESPACE: &str = "http://www.w3.org/2005/xpath-functions";

/// Deeper XML is rejected rather than risking the stack.
const MAX_DEPTH: usize = 1000;

fn build_error(e: &urdr_xml_parse::XmlError) -> XdmError {
    XdmError::new("FOER0000", format!("cannot build the XML result: {e}"))
}

/// `fn:json-to-xml($json, $options)`, with the `fallback` function given
/// as a closure. The result is a document node, or the empty sequence for
/// an empty input.
///
/// With `validate: true()` in the options, the caller validates the
/// result: `can_validate` says that it will (it has the schema for the
/// namespace). The result is the untyped document, built with duplicate
/// keys rejected unless the options say otherwise.
///
/// # Errors
/// `FOJS0001` for a syntax error, `FOJS0003` for a rejected duplicate key,
/// `FOJS0004` for `validate: true()` when `can_validate` is false,
/// `FOJS0005` and `XPTY0004` for invalid options.
pub fn json_to_xml<'f>(
    text: &str,
    options: Option<&urdr_xdm::XdmMap>,
    fallback: Option<&'f mut Fallback<'f>>,
    base_uri: Option<&str>,
    can_validate: bool,
) -> XdmResult<Sequence> {
    let o = json::options(options, true)?;
    if o.validate && !can_validate {
        return Err(XdmError::new(
            "FOJS0004",
            "validate: true() needs the schema for the XML representation of JSON: \
             import schema 'http://www.w3.org/2005/xpath-functions'",
        ));
    }
    let v = json::parse(text)?;
    let mut rules = StringRules {
        escape: o.escape,
        fallback,
    };
    // The document's base URI is the static base URI of the call.
    let mut tree = TreeBuilder::fragment().with_base_uri(base_uri);
    tree.start_document().map_err(|e| build_error(&e))?;
    let mut w = Writer {
        tree,
        rules: &mut rules,
        duplicates: o.duplicates,
        first: true,
    };
    w.value(&v, None)?;
    let mut tree = w.tree;
    tree.end().map_err(|e| build_error(&e))?;
    let tree = tree.finish().map_err(|e| build_error(&e))?;
    Ok(Sequence::one(Item::Node(tree.root_handle())))
}

struct Writer<'r, 'f> {
    tree: TreeBuilder,
    rules: &'r mut StringRules<'f>,
    duplicates: Duplicates,
    /// The next element is the outermost one, which declares the namespace.
    first: bool,
}

impl Writer<'_, '_> {
    fn start(&mut self, local: &str, key: Option<&[JChar]>) -> XdmResult<()> {
        let namespaces = if std::mem::take(&mut self.first) {
            vec![(Arc::from(""), Arc::from(FN_NAMESPACE))]
        } else {
            Vec::new()
        };
        self.tree
            .start_element(QName::new(Some(FN_NAMESPACE), None, local), namespaces)
            .map_err(|e| build_error(&e))?;
        if let Some(k) = key {
            let k = self.rules.render(k)?;
            if self.rules.escape && k.contains('\\') {
                self.attribute("escaped-key", "true")?;
            }
            self.attribute("key", &k)?;
        }
        Ok(())
    }

    fn attribute(&mut self, name: &str, value: &str) -> XdmResult<()> {
        self.tree
            .attribute(QName::local(name), value)
            .map_err(|e| build_error(&e))
    }

    fn end(&mut self) -> XdmResult<()> {
        self.tree.end().map_err(|e| build_error(&e))
    }

    fn value(&mut self, v: &Json, key: Option<&[JChar]>) -> XdmResult<()> {
        match v {
            Json::Null => {
                self.start("null", key)?;
            }
            Json::Bool(b) => {
                self.start("boolean", key)?;
                self.tree.text(if *b { "true" } else { "false" });
            }
            Json::Number(n) => {
                self.start("number", key)?;
                self.tree.text(n);
            }
            Json::String(s) => {
                self.start("string", key)?;
                let s = self.rules.render(s)?;
                if self.rules.escape && s.contains('\\') {
                    self.attribute("escaped", "true")?;
                }
                self.tree.text(&s);
            }
            Json::Array(members) => {
                self.start("array", key)?;
                for m in members {
                    self.value(m, None)?;
                }
            }
            Json::Object(entries) => {
                self.start("map", key)?;
                let mut seen: Vec<&[JChar]> = Vec::new();
                for (k, v) in entries {
                    if self.duplicates != Duplicates::Retain {
                        if seen.contains(&k.as_slice()) {
                            if self.duplicates == Duplicates::Reject {
                                return Err(XdmError::new(
                                    "FOJS0003",
                                    "a key appears twice in a JSON object",
                                ));
                            }
                            continue;
                        }
                        seen.push(k);
                    }
                    self.value(v, Some(k))?;
                }
            }
        }
        self.end()
    }
}

fn invalid(message: impl Into<String>) -> XdmError {
    XdmError::new("FOJS0006", message)
}

/// `fn:xml-to-json($node, $options)`.
///
/// # Errors
/// `FOJS0006` if the node is not a valid XML representation of JSON,
/// `FOJS0007` for an invalid escape in an `escaped` string, and
/// `XPTY0004` for invalid options.
pub fn xml_to_json(
    node: Option<&NodeHandle>,
    options: Option<&urdr_xdm::XdmMap>,
) -> XdmResult<Sequence> {
    let indent = match options {
        Some(m) => json::option_bool(m, "indent")?.unwrap_or(false),
        None => false,
    };
    let Some(node) = node else {
        return Ok(Sequence::empty());
    };
    let element = match node.kind() {
        NodeKind::Element => node.clone(),
        NodeKind::Document => {
            let mut elements = node.children().filter(|c| c.kind() == NodeKind::Element);
            let (Some(e), None) = (elements.next(), elements.next()) else {
                return Err(invalid("the document must have one element"));
            };
            if node
                .children()
                .any(|c| c.kind() == NodeKind::Text && !is_whitespace(&c.string_value()))
            {
                return Err(invalid("the document holds text outside its element"));
            }
            e
        }
        _ => return Err(invalid("xml-to-json takes an element or document node")),
    };
    let mut out = String::new();
    write(&element, &mut out, false, 0, indent)?;
    Ok(Sequence::one(AtomicValue::string(out)))
}

fn is_whitespace(s: &str) -> bool {
    s.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim_matches([' ', '\t', '\n', '\r']) {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

/// The attributes of a representation element: `key`, `escaped-key` and
/// `escaped` as allowed; attributes in other namespaces are ignored.
struct Attributes {
    key: Option<String>,
    escaped_key: bool,
    escaped: bool,
}

fn attributes(e: &NodeHandle, in_map: bool, local: &str) -> XdmResult<Attributes> {
    let mut a = Attributes {
        key: None,
        escaped_key: false,
        escaped: false,
    };
    let mut key = None;
    for attr in e.attributes() {
        let Some(name) = attr.name() else { continue };
        match name.namespace() {
            Some(FN_NAMESPACE) => {
                return Err(invalid(format!(
                    "the attribute '{}' cannot be in the namespace {FN_NAMESPACE}",
                    name.local_name()
                )));
            }
            Some(n) if !n.is_empty() => continue,
            _ => {}
        }
        let value = attr.string_value();
        let flag = |what: &str| {
            parse_bool(&value).ok_or_else(|| invalid(format!("{what} must be a boolean")))
        };
        match name.local_name() {
            "key" => key = Some(value.clone()),
            "escaped-key" => a.escaped_key = flag("escaped-key")?,
            "escaped" => a.escaped = flag("escaped")?,
            n => return Err(invalid(format!("the attribute '{n}' is not allowed"))),
        }
    }
    // The attributes apply only where they mean something: the key of the
    // outermost element is ignored.
    if in_map {
        a.key = Some(key.ok_or_else(|| invalid("an entry of a map needs a key"))?);
    } else {
        a.escaped_key = false;
    }
    if local != "string" {
        a.escaped = false;
    }
    Ok(a)
}

/// Checks that an element has no element children and no other content
/// than text, and returns its text.
fn text_content(e: &NodeHandle) -> XdmResult<String> {
    let mut s = String::new();
    for c in e.children() {
        match c.kind() {
            NodeKind::Element => {
                return Err(invalid("this element cannot hold elements"));
            }
            NodeKind::Text => s.push_str(&c.string_value()),
            _ => {}
        }
    }
    Ok(s)
}

fn write(
    e: &NodeHandle,
    out: &mut String,
    in_map: bool,
    depth: usize,
    indent: bool,
) -> XdmResult<Option<String>> {
    if depth > MAX_DEPTH {
        return Err(invalid("the XML is nested too deeply"));
    }
    let Some(name) = e.name() else {
        return Err(invalid("expected an element"));
    };
    if name.namespace() != Some(FN_NAMESPACE) {
        return Err(invalid(format!(
            "the element '{}' is not in the namespace {FN_NAMESPACE}",
            name.local_name()
        )));
    }
    let local = name.local_name();
    let attrs = attributes(e, in_map, local)?;
    let key = match &attrs.key {
        Some(k) if attrs.escaped_key => Some(check_escaped(k)?),
        Some(k) => Some(escape(k)),
        None => None,
    };
    if let Some(k) = &key {
        out.push('"');
        out.push_str(k);
        // Indented output puts a space after the colon too.
        out.push_str(if indent { "\": " } else { "\":" });
    }
    match local {
        "null" => {
            if !text_content(e)?.is_empty() {
                return Err(invalid("null must be empty"));
            }
            out.push_str("null");
        }
        "boolean" => {
            let b = parse_bool(&text_content(e)?).ok_or_else(|| invalid("not a boolean"))?;
            out.push_str(if b { "true" } else { "false" });
        }
        "number" => {
            let t = text_content(e)?;
            let d = urdr_xsd_types::parse_double(t.trim_matches([' ', '\t', '\n', '\r']))
                .filter(|d| d.is_finite())
                .ok_or_else(|| invalid(format!("'{t}' is not a JSON number")))?;
            out.push_str(&urdr_xsd_types::to_string(&AtomicValue::double(d)));
        }
        "string" => {
            let t = text_content(e)?;
            out.push('"');
            if attrs.escaped {
                out.push_str(&check_escaped(&t)?);
            } else {
                out.push_str(&escape(&t));
            }
            out.push('"');
        }
        "array" | "map" => {
            let is_map = local == "map";
            out.push(if is_map { '{' } else { '[' });
            let mut keys: Vec<String> = Vec::new();
            let mut first = true;
            for c in e.children() {
                match c.kind() {
                    NodeKind::Element => {
                        if !first {
                            out.push(',');
                        }
                        first = false;
                        if indent {
                            new_line(out, depth + 1);
                        }
                        let k = write(&c, out, is_map, depth + 1, indent)?;
                        if let Some(k) = k {
                            let k = unescape_key(&k)?;
                            if keys.contains(&k) {
                                return Err(invalid("a key appears twice in a map"));
                            }
                            keys.push(k);
                        }
                    }
                    NodeKind::Text if !is_whitespace(&c.string_value()) => {
                        return Err(invalid(format!("{local} cannot hold text")));
                    }
                    _ => {}
                }
            }
            if indent && !first {
                new_line(out, depth);
            }
            out.push(if is_map { '}' } else { ']' });
        }
        other => return Err(invalid(format!("the element '{other}' is not allowed"))),
    }
    Ok(key)
}

fn new_line(out: &mut String, depth: usize) {
    out.push('\n');
    for _ in 0..depth {
        out.push_str("  ");
    }
}

/// A key as written in the output, unescaped for comparing keys.
fn unescape_key(k: &str) -> XdmResult<String> {
    let v = json::parse(&format!("\"{k}\""))?;
    let Json::String(chars) = v else {
        return Ok(k.to_owned());
    };
    Ok(chars
        .iter()
        .map(|c| match c {
            JChar::Char(c) => c.to_string(),
            JChar::Lone(e) => e.to_uppercase(),
        })
        .collect())
}

/// Escapes a string for JSON output.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        push_escaped(c, &mut out);
    }
    out
}

fn push_escaped(c: char, out: &mut String) {
    match c {
        '"' => out.push_str("\\\""),
        '\\' => out.push_str("\\\\"),
        '/' => out.push_str("\\/"),
        '\u{8}' => out.push_str("\\b"),
        '\u{C}' => out.push_str("\\f"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        c if (c as u32) < 0x20 || (0x7F..=0x9F).contains(&(c as u32)) => {
            out.push_str(&format!("\\u{:04X}", c as u32));
        }
        c => out.push(c),
    }
}

/// Checks the escapes of an `escaped` string and escapes what JSON needs
/// beyond them.
fn check_escaped(s: &str) -> XdmResult<String> {
    let bad = || XdmError::new("FOJS0007", format!("invalid JSON escape in \"{s}\""));
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            // Unescaped quotes, controls and solidus are escaped
            // (F&O 3.1, 17.5.4).
            push_escaped(c, &mut out);
            continue;
        }
        match chars.next() {
            Some(e @ ('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't')) => {
                out.push('\\');
                out.push(e);
            }
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                if hex.len() != 4 || !hex.chars().all(|h| h.is_ascii_hexdigit()) {
                    return Err(bad());
                }
                out.push_str("\\u");
                out.push_str(&hex);
            }
            _ => return Err(bad()),
        }
    }
    Ok(out)
}

/// `fn:json-to-xml` without a fallback function, and `fn:xml-to-json`.
pub(super) fn call(
    local: &str,
    args: &[Sequence],
    cx: &dyn super::Context,
) -> Option<XdmResult<Sequence>> {
    match local {
        "json-to-xml" => Some((|| {
            let Some(text) = super::opt_string(&args[0])? else {
                return Ok(Sequence::empty());
            };
            let map = args.get(1).map(json::one_map).transpose()?;
            json_to_xml(
                &text,
                map.as_ref(),
                None,
                cx.static_base_uri().as_deref(),
                false,
            )
        })()),
        "xml-to-json" => Some((|| {
            let node = match (args[0].get(0), args[0].len()) {
                (None, _) => None,
                (Some(Item::Node(n)), 1) => Some(n),
                _ => {
                    return Err(XdmError::new("XPTY0004", "xml-to-json takes one node"));
                }
            };
            let map = args.get(1).map(json::one_map).transpose()?;
            xml_to_json(node, map.as_ref())
        })()),
        _ => None,
    }
}
