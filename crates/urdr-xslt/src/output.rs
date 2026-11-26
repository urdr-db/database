//! Output definitions: `xsl:output`, `xsl:character-map` and the
//! serialization attributes of `xsl:result-document` (XSLT 3.0 sections
//! 26 and 25.1), turned into the serializer's [`Params`].

use std::collections::BTreeMap;

use urdr_xdm::{Item, NodeHandle, NodeKind, Sequence};
use urdr_xml_serialize::{Method, Params};

use crate::compile::{Stylesheet, XslElement};
use crate::error::{Result, XsltError};
use crate::generate::QName;
use crate::xpath::{NameContext, resolve_qname};

/// The serialization attributes `xsl:output` and `xsl:result-document`
/// share, other than `method` and `use-character-maps`.
pub const SERIALIZATION_ATTRIBUTES: &[&str] = &[
    "allow-duplicate-names",
    "build-tree",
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
    "normalization-form",
    "omit-xml-declaration",
    "standalone",
    "suppress-indentation",
    "undeclare-prefixes",
];

/// The value of an `item-separator` attribute that sets no separator and
/// overrides one set before it (XSLT 3.0, sections 25.1 and 26). The
/// serialization parameter cannot be this string.
const ABSENT: &str = "#absent";

/// The name of the pair an `item-separator="#absent"` attribute makes:
/// from there on the output definition has no item separator. A
/// parameter document has no such value, so `#absent` in it stays the
/// string under `item-separator`.
const NO_ITEM_SEPARATOR: &str = "item-separator #absent";

/// The pair name for the attribute `name` with `value`.
fn pair_name<'a>(name: &'a str, value: &str) -> &'a str {
    if name == "item-separator" && value == ABSENT {
        NO_ITEM_SEPARATOR
    } else {
        name
    }
}

/// Settings of one output definition, as written, with the namespaces
/// that resolve the names in them.
#[derive(Debug, Clone, Default)]
pub struct OutputSettings {
    /// `(parameter name, value)`, later entries winning, except that the
    /// element-name lists add up.
    pub pairs: Vec<(String, String, NameContext)>,
    /// The characters `use-character-maps` maps.
    pub character_maps: BTreeMap<char, String>,
    /// Whether a result whose first element is an XHTML `html` takes the
    /// `xhtml` method by default: always for `xsl:result-document`, and
    /// for the principal result unless the stylesheet's version is 1.0
    /// (XSLT 3.0, section 26.1).
    pub xhtml_by_default: bool,
    /// Parameter documents (`parameter-document`), each with the number
    /// of [`pairs`](Self::pairs) before it: it overrides those, and later
    /// pairs override it.
    pub documents: Vec<(usize, NodeHandle)>,
}

impl OutputSettings {
    /// Adds the serialization attributes of `e` (an `xsl:output`), given as
    /// text.
    fn add_element(&mut self, s: &Stylesheet, e: &XslElement) -> Result<()> {
        let names = &e.settings.names;
        if let Some(m) = e.text("method") {
            self.pairs
                .push(("method".into(), method_name(m, names)?, names.clone()));
        }
        for &a in SERIALIZATION_ATTRIBUTES {
            if let Some(v) = e.text(a) {
                self.pairs
                    .push((pair_name(a, v).to_owned(), v.to_owned(), names.clone()));
            }
        }
        if let Some(v) = e.text("build-tree") {
            self.pairs
                .push(("build-tree".into(), v.to_owned(), names.clone()));
        }
        if let Some(v) = e.text("version") {
            self.pairs
                .push(("version".into(), v.to_owned(), names.clone()));
        }
        if let Some(maps) = e.text("use-character-maps") {
            self.use_character_maps(s, maps, names, &mut Vec::new())?;
        }
        if let Some(href) = e.text("parameter-document") {
            // The parameters in the document override the element's own
            // attributes (XSLT 3.0, section 26.1).
            let uri = urdr_xml_parse::uri::resolve_reference(href, &e.settings.base_uri)
                .unwrap_or_else(|| href.to_owned());
            let text = s
                .parameter_documents
                .iter()
                .find(|(u, _)| *u == uri)
                .map(|(_, t)| t)
                .ok_or_else(|| {
                    XsltError::new(
                        "SEPM0017",
                        format!("cannot read the parameter document {uri}"),
                    )
                })?;
            let options = urdr_xml_parse::ParseOptions {
                base_uri: Some(&uri),
                ..urdr_xml_parse::ParseOptions::default()
            };
            let tree = urdr_xml_parse::parse_tree(text, options).map_err(|e| {
                XsltError::new("SEPM0017", format!("the parameter document {uri}: {e}"))
            })?;
            self.add_document(tree.root_handle(), names)?;
        }
        Ok(())
    }

    /// Adds a serialization parameter document (`parameter-document`):
    /// its parameters override the settings added before it, and those
    /// added after it override its parameters.
    ///
    /// # Errors
    /// `SEPM0016` for a method name that is not valid.
    pub fn add_document(&mut self, document: NodeHandle, names: &NameContext) -> Result<()> {
        // The settings that shape the result before it is serialized are
        // read here as well.
        let parameters: Vec<NodeHandle> = document
            .children()
            .filter(|c| c.kind() == NodeKind::Element)
            .flat_map(|r| r.children().collect::<Vec<_>>())
            .collect();
        self.documents.push((self.pairs.len(), document));
        for p in parameters {
            let Some(qn) = p.name() else { continue };
            let local = qn.local_name();
            if qn.namespace() != Some(urdr_xml_serialize::OUTPUT_NAMESPACE)
                || !matches!(local, "method" | "build-tree" | "item-separator")
            {
                continue;
            }
            if let Some(v) = p
                .attributes()
                .find(|a| a.name().is_some_and(|n| n.local_name() == "value"))
            {
                let v = v.string_value();
                let v = if local == "method" {
                    method_name(&v, &NameContext::default())?
                } else {
                    v
                };
                self.pairs.push((local.to_owned(), v, names.clone()));
            }
        }
        Ok(())
    }

    /// Adds `(name, value)` settings computed at run time, as from the
    /// attributes of `xsl:result-document`.
    pub fn add(&mut self, name: &str, value: &str, names: &NameContext) -> Result<()> {
        let value = if name == "method" {
            method_name(value, names)?
        } else {
            value.to_owned()
        };
        let name = if name == "output-version" {
            "version"
        } else {
            name
        };
        self.pairs
            .push((pair_name(name, &value).to_owned(), value, names.clone()));
        Ok(())
    }

    /// Adds the character maps that `xsl:result-document`'s
    /// `use-character-maps` names: they take precedence over the maps of
    /// the output definition (XSLT 3.0, section 25.1).
    ///
    /// # Errors
    /// `XTSE1590` when no character map has one of the names.
    pub fn add_character_maps(
        &mut self,
        s: &Stylesheet,
        list: &str,
        names: &NameContext,
    ) -> Result<()> {
        self.use_character_maps(s, list, names, &mut Vec::new())
    }

    /// Adds the characters of the character maps `list` names, the maps
    /// each uses first.
    fn use_character_maps(
        &mut self,
        s: &Stylesheet,
        list: &str,
        names: &NameContext,
        seen: &mut Vec<QName>,
    ) -> Result<()> {
        for n in list.split_whitespace() {
            let q = resolve_qname(n, names, None)?;
            let q = (q.uri, q.local);
            if seen.contains(&q) {
                continue;
            }
            seen.push(q.clone());
            let maps: Vec<&XslElement> = s
                .declarations
                .iter()
                .map(|d| &d.element)
                .filter(|e| {
                    e.name == "character-map"
                        && e.text("name").is_some_and(|m| {
                            resolve_qname(m, &e.settings.names, None)
                                .is_ok_and(|m| m.uri == q.0 && m.local == q.1)
                        })
                })
                .collect();
            if maps.is_empty() {
                return Err(XsltError::new(
                    "XTSE1590",
                    format!("no character map is named {n}"),
                ));
            }
            // The highest precedence declaration comes last.
            if let Some(m) = maps.last() {
                if let Some(used) = m.text("use-character-maps") {
                    self.use_character_maps(s, used, &m.settings.names, seen)?;
                }
                for c in &m.children {
                    if let crate::compile::Instr::Xsl(o) = c
                        && o.name == "output-character"
                        && let (Some(ch), Some(st)) = (o.text("character"), o.text("string"))
                        && let Some(ch) = ch.chars().next()
                    {
                        self.character_maps.insert(ch, st.to_owned());
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether the result is a tree (`build-tree`): by default it is,
    /// except for the `json` and `adaptive` methods, which serialize the
    /// raw sequence.
    #[must_use]
    pub fn build_tree(&self) -> bool {
        let set = self
            .pairs
            .iter()
            .rev()
            .find(|(n, _, _)| n == "build-tree")
            .map(|(_, v, _)| matches!(v.trim(), "yes" | "true" | "1"));
        set.unwrap_or(!matches!(self.method(), Some("json" | "adaptive")))
    }

    /// The `item-separator`, when one is set. The last attribute or
    /// parameter document that speaks of it decides, and an attribute
    /// that says `#absent` leaves none.
    #[must_use]
    pub fn item_separator(&self) -> Option<String> {
        self.pairs
            .iter()
            .rev()
            .find(|(n, _, _)| n == "item-separator" || n == NO_ITEM_SEPARATOR)
            .filter(|(n, _, _)| n != NO_ITEM_SEPARATOR)
            .map(|(_, v, _)| v.clone())
    }

    /// Whether `method` is set.
    fn method(&self) -> Option<&str> {
        self.pairs
            .iter()
            .rev()
            .find(|(n, _, _)| n == "method")
            .map(|(_, v, _)| v.as_str())
    }

    /// The serialization parameters for `result`: the method is the one
    /// set, or `html` when the result's first element is an `html` in no
    /// namespace, `xhtml` when it is an XHTML `html` and
    /// [`xhtml_by_default`](Self::xhtml_by_default) holds, or `xml`
    /// (section 26.1). The HTML and XHTML methods indent
    /// unless told otherwise.
    ///
    /// # Errors
    /// The serializer's errors for invalid values (`SEPM0016`,
    /// `SESU0007`...).
    pub fn params(&self, result: &Sequence) -> Result<Params> {
        let method = match (self.method(), first_html(result)) {
            (Some(m), _) => m.to_owned(),
            (None, Some(false)) => "html".to_owned(),
            (None, Some(true)) if self.xhtml_by_default => "xhtml".to_owned(),
            (None, _) => "xml".to_owned(),
        };
        let m = Method::from_name(&method).unwrap_or(Method::Xml);
        let mut params = Params::for_method(m);
        if matches!(m, Method::Html | Method::Xhtml) {
            params.indent = true;
        }
        let serr =
            |e: urdr_xdm::XdmError| XsltError::new(e.code().to_owned(), e.message().to_owned());
        let apply = |params: &mut Params, at: usize| -> Result<()> {
            for (_, d) in self.documents.iter().filter(|(i, _)| *i == at) {
                params.apply_document(d).map_err(serr)?;
            }
            Ok(())
        };
        for (at, (name, value, names)) in self.pairs.iter().enumerate() {
            apply(&mut params, at)?;
            if name == "method" || name == "build-tree" {
                continue;
            }
            if name == NO_ITEM_SEPARATOR {
                params.item_separator = None;
                continue;
            }
            let resolve = |prefix: &str| -> Option<String> {
                names
                    .namespaces
                    .iter()
                    .rev()
                    .find(|(p, _)| p == prefix)
                    .map(|(_, u)| u.clone())
                    .filter(|u| !u.is_empty() || !prefix.is_empty())
            };
            let lists = matches!(
                name.as_str(),
                "cdata-section-elements" | "suppress-indentation"
            );
            if lists {
                // The lists add up across declarations.
                let mut p = Params::default();
                p.set(name, value, &resolve).map_err(serr)?;
                if name == "cdata-section-elements" {
                    params
                        .cdata_section_elements
                        .extend(p.cdata_section_elements);
                } else {
                    params.suppress_indentation.extend(p.suppress_indentation);
                }
            } else {
                params.set(name, value, &resolve).map_err(serr)?;
            }
        }
        apply(&mut params, self.pairs.len())?;
        // A zero-length `doctype-system` or `doctype-public` is the same as
        // leaving it out, and so overrides an imported value (XSLT 3.0,
        // erratum E31).
        if params.doctype_system.as_deref() == Some("") {
            params.doctype_system = None;
        }
        if params.doctype_public.as_deref() == Some("") {
            params.doctype_public = None;
        }
        params.character_maps.extend(self.character_maps.clone());
        Ok(params)
    }
}

/// `method` as the serializer names it: a `Q{uri}local` for a method in
/// a namespace (which the serializer rejects), the name otherwise.
fn method_name(m: &str, names: &NameContext) -> Result<String> {
    let m = m.trim();
    if m.contains(':') {
        let q = resolve_qname(m, names, None)?;
        return Ok(format!("Q{{{}}}{}", q.uri, q.local));
    }
    Ok(m.to_owned())
}

/// Whether the first element of `result`, with only whitespace text
/// before it, is an `html` element: `Some(false)` in no namespace (any
/// case), `Some(true)` in the XHTML namespace, `None` otherwise.
fn first_html(result: &Sequence) -> Option<bool> {
    let mut nodes: Vec<urdr_xdm::NodeHandle> = Vec::new();
    for item in result.iter() {
        match item {
            Item::Node(n) if n.kind() == NodeKind::Document => nodes.extend(n.children()),
            Item::Node(n) => nodes.push(n.clone()),
            _ => return None,
        }
    }
    for n in nodes {
        match n.kind() {
            NodeKind::Element => {
                let q = n.name()?;
                return match q.namespace() {
                    None | Some("") if q.local_name().eq_ignore_ascii_case("html") => Some(false),
                    Some(XHTML_NS) if q.local_name() == "html" => Some(true),
                    _ => None,
                };
            }
            NodeKind::Text if n.string_value().trim().is_empty() => {}
            NodeKind::Comment | NodeKind::ProcessingInstruction => {}
            _ => return None,
        }
    }
    None
}

/// The XHTML namespace.
const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";

/// The output definition named `name` (`None`: the unnamed one) of
/// `stylesheet`: its `xsl:output` declarations, lowest precedence first,
/// so the higher precedence ones win.
///
/// # Errors
/// `XTDE1460` for a name no `xsl:output` declares, and `XTSE1590` for an
/// unknown character map.
pub fn output_settings(stylesheet: &Stylesheet, name: Option<&QName>) -> Result<OutputSettings> {
    let mut out = OutputSettings {
        xhtml_by_default: !stylesheet.settings.backwards_compatible(),
        ..OutputSettings::default()
    };
    let mut found = name.is_none();
    for d in &stylesheet.declarations {
        let e = &d.element;
        if e.name != "output" {
            continue;
        }
        let n = match e.text("name") {
            Some(n) => {
                let q = resolve_qname(n, &e.settings.names, None)?;
                Some((q.uri, q.local))
            }
            None => None,
        };
        if n.as_ref() == name {
            found = true;
            out.add_element(stylesheet, e)?;
        }
    }
    if !found {
        let n = name.map(|n| n.1.clone()).unwrap_or_default();
        return Err(XsltError::new(
            "XTDE1460",
            format!("no xsl:output is named {n}"),
        ));
    }
    Ok(out)
}
