//! Serialization parameters (Serialization 3.1, section 3) and the ways to
//! set them: by name and lexical value, as `declare option output:...` and
//! the wire protocol give them, or from a parameter document.

use std::collections::BTreeMap;

use urdr_xdm::{NodeHandle, NodeKind, XdmError, XdmResult};

/// The namespace of serialization parameters and parameter documents.
pub const OUTPUT_NAMESPACE: &str = "http://www.w3.org/2010/xslt-xquery-serialization";

/// A serialization output method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Method {
    /// `xml` (the default).
    #[default]
    Xml,
    /// `json`.
    Json,
    /// `xhtml`.
    Xhtml,
    /// `html`.
    Html,
    /// `text`.
    Text,
    /// `adaptive`.
    Adaptive,
}

impl Method {
    /// Looks a method up by its name in the specification (`"xml"`, `"json"`, ...).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Method> {
        Some(match name {
            "xml" => Method::Xml,
            "json" => Method::Json,
            "xhtml" => Method::Xhtml,
            "html" => Method::Html,
            "text" => Method::Text,
            "adaptive" => Method::Adaptive,
            _ => return None,
        })
    }

    /// The method's name in the specification.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Method::Xml => "xml",
            Method::Json => "json",
            Method::Xhtml => "xhtml",
            Method::Html => "html",
            Method::Text => "text",
            Method::Adaptive => "adaptive",
        }
    }
}

/// The namespace of Urdr's own serialization parameters, which requests
/// name as `Q{urn:urdr:serialization}json-nodes`.
pub const URDR_SERIALIZATION_NAMESPACE: &str = "urn:urdr:serialization";

/// How the JSON method writes element and document nodes (Urdr's
/// `json-nodes` parameter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JsonNodes {
    /// `w3c` (the default): as Serialization 3.1 says, a JSON string
    /// holding the node serialized with `json-node-output-method`.
    #[default]
    W3c,
    /// `direct`: as plain JSON objects, by the mapping of decision
    /// `xml-to-json`. Text, comment and processing-instruction nodes are
    /// their string values.
    Direct,
}

/// The `normalization-form` parameter: Unicode normalization of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NormalizationForm {
    /// `none` (the default).
    #[default]
    None,
    /// `NFC`.
    Nfc,
    /// `NFD`.
    Nfd,
    /// `NFKC`.
    Nfkc,
    /// `NFKD`.
    Nfkd,
    /// `fully-normalized`, written as NFC.
    FullyNormalized,
}

/// An expanded element name, as listed in `cdata-section-elements` and
/// `suppress-indentation`. An empty namespace is no namespace.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ElementName {
    /// The namespace URI, or empty.
    pub namespace: String,
    /// The local name.
    pub local: String,
}

impl ElementName {
    /// A name from its namespace and local part.
    #[must_use]
    pub fn new(namespace: impl Into<String>, local: impl Into<String>) -> Self {
        Self {
            namespace: namespace.into(),
            local: local.into(),
        }
    }
}

/// Serialization parameters, with the defaults of Serialization 3.1 where
/// it gives one. Defaults it leaves to the host language follow XQuery:
/// the XML declaration is written unless `omit_xml_declaration` is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Params {
    /// `method`.
    pub method: Method,
    /// `allow-duplicate-names` for the JSON method (default `false`).
    pub allow_duplicate_names: bool,
    /// `byte-order-mark`: write one in front of encoded output.
    pub byte_order_mark: bool,
    /// `cdata-section-elements`.
    pub cdata_section_elements: Vec<ElementName>,
    /// `doctype-public`.
    pub doctype_public: Option<String>,
    /// `doctype-system`.
    pub doctype_system: Option<String>,
    /// `encoding` (default `UTF-8`). Characters it cannot hold are written
    /// as character references where markup allows them.
    pub encoding: String,
    /// `escape-uri-attributes` for the HTML and XHTML methods (default `true`).
    pub escape_uri_attributes: bool,
    /// `html-version`, as written (`"5.0"`). Absent means HTML5.
    pub html_version: Option<String>,
    /// `include-content-type` for the HTML and XHTML methods (default `true`).
    pub include_content_type: bool,
    /// `indent`.
    pub indent: bool,
    /// `item-separator`.
    pub item_separator: Option<String>,
    /// `json-node-output-method`: how the JSON method writes nodes (default `xml`).
    pub json_node_output_method: Method,
    /// `media-type` (default `text/html` in the content-type `meta` element).
    pub media_type: Option<String>,
    /// `normalization-form`.
    pub normalization_form: NormalizationForm,
    /// `omit-xml-declaration` (default `false`).
    pub omit_xml_declaration: bool,
    /// `standalone`: `None` for `omit`.
    pub standalone: Option<bool>,
    /// `suppress-indentation`.
    pub suppress_indentation: Vec<ElementName>,
    /// `undeclare-prefixes` (XML 1.1 only).
    pub undeclare_prefixes: bool,
    /// `use-character-maps`: each character is written as its string,
    /// without escaping.
    pub character_maps: BTreeMap<char, String>,
    /// `version`: the XML version for `xml` and `xhtml`, the HTML version
    /// for `html` when `html-version` is absent.
    pub version: Option<String>,
    /// Urdr extension, off by default: the JSON method writes an attribute
    /// node as a string holding its value instead of raising `SENR0001`.
    /// Server results use it (maintainer's decision, slice 1 of Phase 1);
    /// `fn:serialize` does not.
    pub json_attribute_values: bool,
    /// Urdr extension `json-nodes`: how the JSON method writes element and
    /// document nodes (default [`JsonNodes::W3c`]). Server results use
    /// [`JsonNodes::Direct`] (decision `xml-to-json`); `fn:serialize` does
    /// not.
    pub json_nodes: JsonNodes,
    /// Urdr extension `json-arrays`: with [`JsonNodes::Direct`], elements
    /// with these prefixed names are always JSON arrays, even when one
    /// occurs alone.
    pub json_arrays: Vec<String>,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            method: Method::Xml,
            allow_duplicate_names: false,
            byte_order_mark: false,
            cdata_section_elements: Vec::new(),
            doctype_public: None,
            doctype_system: None,
            encoding: "UTF-8".to_owned(),
            escape_uri_attributes: true,
            html_version: None,
            include_content_type: true,
            indent: false,
            item_separator: None,
            json_node_output_method: Method::Xml,
            media_type: None,
            normalization_form: NormalizationForm::None,
            omit_xml_declaration: false,
            standalone: None,
            suppress_indentation: Vec::new(),
            undeclare_prefixes: false,
            character_maps: BTreeMap::new(),
            version: None,
            json_attribute_values: false,
            json_nodes: JsonNodes::W3c,
            json_arrays: Vec::new(),
        }
    }
}

/// Every parameter name [`Params::set`] knows, in the specification's order.
pub const PARAMETER_NAMES: &[&str] = &[
    "allow-duplicate-names",
    "byte-order-mark",
    "cdata-section-elements",
    "doctype-public",
    "doctype-system",
    "encoding",
    "escape-uri-attributes",
    "html-version",
    "include-content-type",
    "indent",
    "item-separator",
    "json-node-output-method",
    "media-type",
    "method",
    "normalization-form",
    "omit-xml-declaration",
    "standalone",
    "suppress-indentation",
    "undeclare-prefixes",
    "use-character-maps",
    "version",
];

fn bad_value(name: &str, value: &str) -> XdmError {
    XdmError::new(
        "SEPM0016",
        format!("{value:?} is not a valid value for the serialization parameter {name}"),
    )
}

/// Reads `yes`/`true`/`1` or `no`/`false`/`0`, ignoring surrounding spaces.
fn boolean(name: &str, value: &str) -> XdmResult<bool> {
    match value.trim() {
        "yes" | "true" | "1" => Ok(true),
        "no" | "false" | "0" => Ok(false),
        _ => Err(bad_value(name, value)),
    }
}

impl Params {
    /// Default parameters for `method`.
    #[must_use]
    pub fn for_method(method: Method) -> Self {
        Self {
            method,
            ..Self::default()
        }
    }

    /// Sets one parameter from its lexical value, as `declare option
    /// output:name "value"` gives it. Names in `cdata-section-elements` and
    /// `suppress-indentation` are EQNames or prefixed names; `resolve` maps
    /// a prefix to its namespace, with the empty prefix giving the default
    /// element namespace (or `None` for none).
    ///
    /// `use-character-maps` and `parameter-document` cannot be set this way
    /// (character maps come from a parameter document, see
    /// [`Params::apply_document`]).
    ///
    /// # Errors
    /// `SEPM0016` for an invalid value, `SEPM0017` for an unknown name and
    /// `SESU0007`, `SESU0011` or `SESU0013` for an encoding, normalization
    /// form or version Urdr does not support.
    pub fn set(
        &mut self,
        name: &str,
        value: &str,
        resolve: &dyn Fn(&str) -> Option<String>,
    ) -> XdmResult<()> {
        let trimmed = value.trim();
        match name {
            "allow-duplicate-names" => self.allow_duplicate_names = boolean(name, value)?,
            "byte-order-mark" => self.byte_order_mark = boolean(name, value)?,
            "cdata-section-elements" => {
                self.cdata_section_elements = names(name, value, resolve)?;
            }
            "doctype-public" => {
                // A public identifier holds only `PubidChar`s (XML 1.0,
                // production 13).
                let pubid =
                    |c: char| c.is_ascii_alphanumeric() || " \r\n-'()+,./:=?;!*#@$_%".contains(c);
                if !trimmed.chars().all(pubid) {
                    return Err(bad_value(name, value));
                }
                self.doctype_public = Some(trimmed.to_owned());
            }
            "doctype-system" => self.doctype_system = Some(value.to_owned()),
            "encoding" => {
                crate::output::check_encoding(trimmed)?;
                self.encoding = trimmed.to_owned();
            }
            "escape-uri-attributes" => self.escape_uri_attributes = boolean(name, value)?,
            "html-version" => {
                if trimmed.parse::<f64>().is_err() {
                    return Err(bad_value(name, value));
                }
                self.html_version = Some(trimmed.to_owned());
            }
            "include-content-type" => self.include_content_type = boolean(name, value)?,
            "indent" => self.indent = boolean(name, value)?,
            "item-separator" => self.item_separator = Some(value.to_owned()),
            "json-node-output-method" => {
                self.json_node_output_method = method(name, value)?;
            }
            "media-type" => self.media_type = Some(trimmed.to_owned()),
            "method" => self.method = method(name, value)?,
            "normalization-form" => {
                self.normalization_form = match trimmed {
                    "none" => NormalizationForm::None,
                    "NFC" => NormalizationForm::Nfc,
                    "NFD" => NormalizationForm::Nfd,
                    "NFKC" => NormalizationForm::Nfkc,
                    "NFKD" => NormalizationForm::Nfkd,
                    "fully-normalized" => NormalizationForm::FullyNormalized,
                    _ if is_nmtoken(trimmed) => {
                        return Err(XdmError::new(
                            "SESU0011",
                            format!("the normalization form {trimmed} is not supported"),
                        ));
                    }
                    _ => return Err(bad_value(name, value)),
                };
            }
            "omit-xml-declaration" => self.omit_xml_declaration = boolean(name, value)?,
            "standalone" => {
                self.standalone = match trimmed {
                    "omit" => None,
                    _ => Some(boolean(name, value)?),
                };
            }
            "suppress-indentation" => {
                self.suppress_indentation = names(name, value, resolve)?;
            }
            "undeclare-prefixes" => self.undeclare_prefixes = boolean(name, value)?,
            "version" => {
                if trimmed.is_empty() {
                    return Err(bad_value(name, value));
                }
                self.version = Some(trimmed.to_owned());
            }
            _ => {
                return Err(XdmError::new(
                    "SEPM0017",
                    format!("{name} is not a serialization parameter"),
                ));
            }
        }
        Ok(())
    }

    /// Sets one of Urdr's own parameters, in the namespace
    /// [`URDR_SERIALIZATION_NAMESPACE`], by its local name:
    ///
    /// - `json-nodes`: `direct` or `w3c` (see [`JsonNodes`]);
    /// - `json-arrays`: prefixed element names, separated by spaces or
    ///   commas, that the direct mapping always writes as arrays.
    ///
    /// # Errors
    /// `SEPM0016` for an invalid value and `SEPM0017` for an unknown name.
    pub fn set_extension(&mut self, name: &str, value: &str) -> XdmResult<()> {
        match name {
            "json-nodes" => {
                self.json_nodes = match value.trim() {
                    "direct" => JsonNodes::Direct,
                    "w3c" => JsonNodes::W3c,
                    _ => return Err(bad_value(name, value)),
                };
            }
            "json-arrays" => self.json_arrays = crate::direct::array_names(value),
            _ => {
                return Err(XdmError::new(
                    "SEPM0017",
                    format!("{name} is not one of Urdr's serialization parameters"),
                ));
            }
        }
        Ok(())
    }

    /// Applies a parameter document (Serialization 3.1, section 3.1): an
    /// `output:serialization-parameters` element, or a document holding
    /// one, whose children set parameters with a `value` attribute, and
    /// whose `output:use-character-maps` child lists `output:character-map`
    /// elements. Elements in other namespaces are ignored.
    ///
    /// # Errors
    /// `SEPM0017` when the document is not a valid parameter document,
    /// `SEPM0019` when it sets a parameter twice, and the errors of
    /// [`Params::set`].
    pub fn apply_document(&mut self, node: &NodeHandle) -> XdmResult<()> {
        let root = match node.kind() {
            NodeKind::Document => node
                .children()
                .find(|c| c.kind() == NodeKind::Element)
                .ok_or_else(|| invalid_document("the document has no element"))?,
            NodeKind::Element => node.clone(),
            _ => return Err(invalid_document("not an element or document")),
        };
        if !is_output(&root, "serialization-parameters") {
            return Err(invalid_document(
                "the element is not output:serialization-parameters",
            ));
        }
        only_attributes(&root, &[])?;
        let mut seen: Vec<(String, String)> = Vec::new();
        for child in root.children() {
            match child.kind() {
                NodeKind::Element => {}
                NodeKind::Text if child.string_value().trim().is_empty() => continue,
                NodeKind::Comment | NodeKind::ProcessingInstruction => continue,
                _ => return Err(invalid_document("unexpected content")),
            }
            let Some(qn) = child.name() else { continue };
            let ns = qn.namespace().unwrap_or("").to_owned();
            let local = qn.local_name().to_owned();
            if seen.contains(&(ns.clone(), local.clone())) {
                return Err(XdmError::new(
                    "SEPM0019",
                    format!("the parameter document sets {local} twice"),
                ));
            }
            seen.push((ns.clone(), local.clone()));
            if ns != OUTPUT_NAMESPACE {
                if ns.is_empty() {
                    return Err(invalid_document("an element in no namespace"));
                }
                continue;
            }
            if local == "use-character-maps" {
                only_attributes(&child, &[])?;
                self.character_maps = character_maps(&child)?;
                continue;
            }
            if !PARAMETER_NAMES.contains(&local.as_str()) {
                return Err(invalid_document(&format!("unknown parameter {local}")));
            }
            only_attributes(&child, &["value"])?;
            let value = child
                .attributes()
                .find(|a| {
                    a.name().is_some_and(|n| {
                        n.local_name() == "value" && n.namespace().is_none_or(str::is_empty)
                    })
                })
                .map(|a| a.string_value())
                .ok_or_else(|| invalid_document(&format!("{local} has no value attribute")))?;
            // An unprefixed element name in a list (`cdata-section-elements`,
            // `suppress-indentation`) is in the default namespace in scope
            // on the parameter's element.
            let scope = child.tree().in_scope_namespaces(child.key());
            let resolve = |prefix: &str| {
                scope
                    .iter()
                    .find(|(p, _)| &**p == prefix)
                    .map(|(_, u)| u.to_string())
                    .filter(|u| !prefix.is_empty() || !u.is_empty())
            };
            // In a document an invalid value makes the document invalid.
            self.set(&local, &value, &resolve).map_err(|e| {
                if e.code() == "SEPM0016" {
                    invalid_document(e.message())
                } else {
                    e
                }
            })?;
        }
        Ok(())
    }

    /// Whether the HTML version in effect for `method` is 5 or later.
    pub(crate) fn html5(&self) -> bool {
        let version = match self.method {
            Method::Html => self.html_version.as_ref().or(self.version.as_ref()),
            _ => self.html_version.as_ref(),
        };
        version
            .and_then(|v| v.parse::<f64>().ok())
            .is_none_or(|v| v >= 5.0)
    }
}

fn is_output(node: &NodeHandle, local: &str) -> bool {
    node.name()
        .is_some_and(|n| n.namespace() == Some(OUTPUT_NAMESPACE) && n.local_name() == local)
}

/// Whether `node` is an `output:serialization-parameters` element.
#[must_use]
pub fn is_parameter_document(node: &NodeHandle) -> bool {
    node.kind() == NodeKind::Element && is_output(node, "serialization-parameters")
}

/// Checks that an element of a parameter document has no attributes in no
/// namespace other than `allowed`.
fn only_attributes(node: &NodeHandle, allowed: &[&str]) -> XdmResult<()> {
    for a in node.attributes() {
        if let Some(n) = a.name()
            && n.namespace().is_none_or(str::is_empty)
            && !allowed.contains(&n.local_name())
        {
            return Err(invalid_document(&format!(
                "unexpected attribute {}",
                n.local_name()
            )));
        }
    }
    Ok(())
}

fn invalid_document(why: &str) -> XdmError {
    XdmError::new(
        "SEPM0017",
        format!("the serialization parameter document is not valid: {why}"),
    )
}

fn character_maps(node: &NodeHandle) -> XdmResult<BTreeMap<char, String>> {
    let mut maps = BTreeMap::new();
    for entry in node.children().filter(|c| c.kind() == NodeKind::Element) {
        if !is_output(&entry, "character-map") {
            return Err(invalid_document("use-character-maps holds another element"));
        }
        only_attributes(&entry, &["character", "map-string"])?;
        let attr = |name: &str| {
            entry
                .attributes()
                .find(|a| a.name().is_some_and(|n| n.local_name() == name))
                .map(|a| a.string_value())
        };
        let (Some(character), Some(string)) = (attr("character"), attr("map-string")) else {
            return Err(invalid_document("a character-map lacks an attribute"));
        };
        let mut chars = character.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return Err(invalid_document("character is not one character"));
        };
        if maps.insert(c, string).is_some() {
            return Err(XdmError::new(
                "SEPM0018",
                format!("the character {c:?} is mapped twice"),
            ));
        }
    }
    Ok(maps)
}

fn method(name: &str, value: &str) -> XdmResult<Method> {
    let v = value.trim();
    let v = v.strip_prefix("Q{}").unwrap_or(v);
    Method::from_name(v).ok_or_else(|| {
        if v.contains(':') || v.starts_with("Q{") {
            XdmError::new(
                "SEPM0016",
                format!("the output method {v} is not supported"),
            )
        } else {
            bad_value(name, value)
        }
    })
}

fn is_nmtoken(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
}

fn is_ncname(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '\u{B7}'))
}

/// Reads a whitespace-separated list of EQNames and prefixed names.
fn names(
    name: &str,
    value: &str,
    resolve: &dyn Fn(&str) -> Option<String>,
) -> XdmResult<Vec<ElementName>> {
    let mut out = Vec::new();
    for token in value.split_whitespace() {
        let parsed = if let Some(rest) = token.strip_prefix("Q{") {
            let (uri, local) = rest.split_once('}').ok_or_else(|| bad_value(name, value))?;
            ElementName::new(uri, local)
        } else if let Some((prefix, local)) = token.split_once(':') {
            if !is_ncname(prefix) {
                return Err(bad_value(name, value));
            }
            let uri = resolve(prefix).ok_or_else(|| {
                XdmError::new(
                    "SEPM0016",
                    format!("the prefix {prefix} in {name} is not declared"),
                )
            })?;
            ElementName::new(uri, local)
        } else {
            ElementName::new(resolve("").unwrap_or_default(), token)
        };
        if !is_ncname(&parsed.local) {
            return Err(bad_value(name, value));
        }
        out.push(parsed);
    }
    Ok(out)
}
