//! Sequence normalization (Serialization 3.1, section 2) and the `xml`,
//! `xhtml`, `html` and `text` output methods (sections 5 to 8).

use std::borrow::Cow;
use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, NodeKind, QName, Sequence, XdmError, XdmResult};

use crate::output::{Escape, Out};
use crate::params::{ElementName, Method, Params};

const XHTML: &str = "http://www.w3.org/1999/xhtml";
const SVG: &str = "http://www.w3.org/2000/svg";
const MATHML: &str = "http://www.w3.org/1998/Math/MathML";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

/// One child of the document that sequence normalization builds: a node
/// of the input, or a text node made from atomic values and separators.
#[derive(Debug)]
pub(crate) enum Part {
    Node(NodeHandle),
    Text(String),
}

/// Sequence normalization: arrays are flattened, atomic values become
/// text (separated by a space, or by `item-separator` when given, which
/// then also separates every other item), document nodes are replaced by
/// their children, and attribute, namespace, map and function items are
/// errors (`SENR0001`).
pub(crate) fn normalize(sequence: &Sequence, separator: Option<&str>) -> XdmResult<Vec<Part>> {
    let mut items = Vec::new();
    flatten(sequence.iter(), &mut items);
    let mut parts: Vec<Part> = Vec::new();
    let mut previous_atomic = false;
    for (i, item) in items.into_iter().enumerate() {
        if i > 0
            && let Some(sep) = separator
        {
            push_text(&mut parts, sep);
        }
        match item {
            Item::Atomic(a) => {
                if previous_atomic && separator.is_none() {
                    push_text(&mut parts, " ");
                }
                push_text(&mut parts, &urdr_xsd_types::to_string(&a));
                previous_atomic = true;
            }
            Item::Node(n) => {
                previous_atomic = false;
                match n.kind() {
                    NodeKind::Document => parts.extend(n.children().map(Part::Node)),
                    NodeKind::Attribute | NodeKind::Namespace => {
                        return Err(XdmError::new(
                            "SENR0001",
                            format!(
                                "an {} node cannot be serialized on its own",
                                if n.kind() == NodeKind::Attribute {
                                    "attribute"
                                } else {
                                    "namespace"
                                }
                            ),
                        ));
                    }
                    _ => parts.push(Part::Node(n)),
                }
            }
            Item::Map(_) | Item::Function(_) => {
                return Err(XdmError::new(
                    "SENR0001",
                    "a map or function item cannot be serialized with this output method",
                ));
            }
            Item::Array(_) => {}
        }
    }
    Ok(parts)
}

fn flatten<'a>(items: impl Iterator<Item = &'a Item>, out: &mut Vec<Item>) {
    for item in items {
        match item {
            Item::Array(a) => {
                for member in a.members() {
                    flatten(member.iter(), out);
                }
            }
            other => out.push(other.clone()),
        }
    }
}

fn push_text(parts: &mut Vec<Part>, s: &str) {
    if s.is_empty() {
        return;
    }
    if let Some(Part::Text(t)) = parts.last_mut() {
        t.push_str(s);
    } else {
        parts.push(Part::Text(s.to_owned()));
    }
}

/// The `text` method: the string values of the text nodes, unescaped.
pub(crate) fn text(parts: &[Part], out: &mut Out<'_>) -> XdmResult<()> {
    for part in parts {
        match part {
            Part::Text(t) => out.text(t, Escape::None)?,
            Part::Node(n) => text_node(n, out)?,
        }
    }
    Ok(())
}

fn text_node(node: &NodeHandle, out: &mut Out<'_>) -> XdmResult<()> {
    match node.kind() {
        NodeKind::Text => out.text(&node.string_value_cow(), Escape::None),
        NodeKind::Element | NodeKind::Document => {
            for child in node.children() {
                text_node(&child, out)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Namespace bindings written by enclosing elements.
pub(crate) type Scope = Vec<(Arc<str>, Arc<str>)>;

/// The namespace declarations an element needs on top of `outer`, as
/// `(prefix, uri)` with an empty URI undeclaring the default namespace,
/// and the scope inside the element.
pub(crate) fn needed_namespaces(node: &NodeHandle, outer: &Scope) -> (Scope, Scope) {
    let (decls, inner, _) = needed(node, outer, None, false, &[]);
    (decls, inner)
}

/// The binding an element's name is written with: prefix (possibly
/// empty) and namespace.
type Own<'a> = (&'a str, &'a str);

/// As [`needed_namespaces`], with the element written as `own` (prefix,
/// namespace) instead of its own name, and with prefixes undeclared when
/// `undeclare` is set (XML 1.1). The third value says whether another
/// element with the same in-scope namespaces and the same `own` needs the
/// same scope: not when a binding is kept or dropped by what the
/// element's attributes use (`unprefixed`).
fn needed(
    node: &NodeHandle,
    outer: &Scope,
    own: Option<(&str, &str)>,
    undeclare: bool,
    unprefixed: &[&str],
) -> (Scope, Scope, bool) {
    // A prefix bound to a namespace whose elements are written unprefixed
    // is still declared where an attribute of the element uses it.
    let attribute_prefix = |p: &str| {
        node.attributes()
            .any(|a| a.name().and_then(|n| n.prefix().map(|q| q == p)) == Some(true))
    };
    let in_scope = node.tree().in_scope_namespaces(node.key());
    // Whether the bindings kept are the same for every element with these
    // in-scope namespaces, whatever its attributes.
    let plain = !in_scope
        .iter()
        .any(|(p, u)| !p.is_empty() && unprefixed.contains(&&**u));
    let mut inner: Scope = in_scope
        .into_iter()
        .filter(|(p, u)| {
            &**p != "xml" && (p.is_empty() || !unprefixed.contains(&&**u) || attribute_prefix(p))
        })
        .collect();
    if let Some((prefix, uri)) = own {
        // The element's own binding, in place so declarations keep their
        // order.
        match inner.iter().position(|(p, _)| &**p == prefix) {
            Some(i) if prefix.is_empty() && uri.is_empty() => {
                inner.remove(i);
            }
            Some(i) => inner[i].1 = Arc::from(uri),
            None if prefix.is_empty() && uri.is_empty() => {}
            None => inner.push((Arc::from(prefix), Arc::from(uri))),
        }
    }
    let mut decls: Scope = inner
        .iter()
        .filter(|binding| !outer.contains(binding))
        .cloned()
        .collect();
    let has_default = |s: &Scope| s.iter().any(|(p, u)| p.is_empty() && !u.is_empty());
    if has_default(outer) && !has_default(&inner) {
        decls.push((Arc::from(""), Arc::from("")));
    }
    if undeclare {
        for (p, _) in outer {
            if !p.is_empty() && !inner.iter().any(|(q, _)| q == p) {
                decls.push((p.clone(), Arc::from("")));
            }
        }
    }
    inner.sort();
    (decls, inner, plain)
}

const VOID_HTML4: &[&str] = &[
    "area", "base", "basefont", "br", "col", "embed", "frame", "hr", "img", "input", "isindex",
    "link", "meta", "param",
];
const VOID_HTML5: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "meta", "param",
    "source", "track", "wbr",
];
const BOOLEAN_ATTRIBUTES: &[&str] = &[
    "checked", "compact", "declare", "defer", "disabled", "ismap", "multiple", "nohref",
    "noresize", "noshade", "nowrap", "readonly", "selected",
];
const URI_ATTRIBUTES: &[&str] = &[
    "action",
    "archive",
    "background",
    "cite",
    "classid",
    "codebase",
    "data",
    "datasrc",
    "formaction",
    "href",
    "longdesc",
    "manifest",
    "poster",
    "profile",
    "src",
    "usemap",
];
/// Elements whose content HTML renders as written, so indentation would
/// change it, and phrasing elements, between which added whitespace shows.
const NO_INDENT_HTML: &[&str] = &["pre", "script", "style", "textarea", "title"];
const INLINE_HTML: &[&str] = &[
    "a", "abbr", "acronym", "b", "bdi", "bdo", "big", "br", "button", "cite", "code", "data",
    "dfn", "em", "font", "i", "img", "input", "kbd", "label", "mark", "q", "s", "samp", "select",
    "small", "span", "strike", "strong", "sub", "sup", "time", "tt", "u", "var",
];

/// The writer for the `xml`, `xhtml` and `html` methods.
pub(crate) struct Markup<'o, 'p> {
    out: &'o mut Out<'p>,
    params: &'p Params,
    method: Method,
    html5: bool,
    first_element: bool,
}

/// What the writer knows about the element being written.
struct ElementInfo<'a> {
    /// Whether the node has a name at all.
    named: bool,
    /// The prefix as written, possibly empty: HTML5 writes the names of
    /// XHTML, SVG and MathML without one.
    prefix: &'a str,
    local: &'a str,
    namespace: &'a str,
    /// Whether the method treats it as an HTML element.
    html: bool,
}

impl ElementInfo<'_> {
    /// The prefix as written, possibly empty.
    fn prefix(&self) -> &str {
        self.prefix
    }

    fn local(&self) -> &str {
        self.local
    }

    fn namespace(&self) -> &str {
        self.namespace
    }

    /// The element's own binding, as its name is written.
    fn own(&self) -> Option<(&str, &str)> {
        self.named.then_some((self.prefix, self.namespace))
    }
}

impl<'o, 'p> Markup<'o, 'p> {
    pub(crate) fn new(out: &'o mut Out<'p>, params: &'p Params, method: Method) -> Self {
        Self {
            out,
            params,
            method,
            html5: params.html5(),
            first_element: true,
        }
    }

    /// Writes a normalized sequence as a document.
    pub(crate) fn document(&mut self, parts: &[Part], declaration: bool) -> XdmResult<()> {
        let version = self.params.version.as_deref().unwrap_or("1.0");
        // The HTML versions this serializer writes are those the
        // Recommendation defines: 1.0 to 5.0 (Serialization 3.1,
        // sections 6.1.2 and 7.4.1). Another one is not supported.
        let html_version = match self.method {
            Method::Html => self
                .params
                .html_version
                .as_ref()
                .or(self.params.version.as_ref()),
            Method::Xhtml => self.params.html_version.as_ref(),
            _ => None,
        };
        if let Some(requested) = html_version
            && !requested
                .trim()
                .parse::<f64>()
                .is_ok_and(|v| (1.0..=5.0).contains(&v))
        {
            return Err(XdmError::new(
                "SESU0013",
                format!("HTML version {requested} is not supported"),
            ));
        }
        if self.method != Method::Html {
            if version != "1.0" && version != "1.1" {
                return Err(XdmError::new(
                    "SESU0013",
                    format!("XML version {version} is not supported"),
                ));
            }
            if self.params.undeclare_prefixes && version == "1.0" {
                return Err(XdmError::new(
                    "SEPM0010",
                    "undeclare-prefixes needs XML version 1.1",
                ));
            }
        }
        // A doctype or a standalone declaration needs a well-formed
        // document: one element and no text at the top (Serialization
        // 3.1, section 5.1.7 and 5.1.8).
        if matches!(self.method, Method::Xml | Method::Xhtml)
            && (self.params.doctype_system.is_some() || self.params.standalone.is_some())
        {
            let elements = parts
                .iter()
                .filter(|p| matches!(p, Part::Node(n) if n.kind() == NodeKind::Element))
                .count();
            let text = parts.iter().any(|p| match p {
                Part::Text(_) => true,
                Part::Node(n) => n.kind() == NodeKind::Text,
            });
            if elements != 1 || text {
                return Err(XdmError::new(
                    "SEPM0004",
                    "doctype-system and standalone need a result with one element and no text \
                     at the top",
                ));
            }
        }
        if declaration && self.method != Method::Html {
            if self.params.omit_xml_declaration {
                if self.params.standalone.is_some()
                    || (version != "1.0" && self.params.doctype_system.is_some())
                {
                    return Err(XdmError::new(
                        "SEPM0009",
                        "standalone or a doctype with XML 1.1 needs the XML declaration",
                    ));
                }
            } else {
                self.out.push("<?xml version=\"");
                self.out.raw(version)?;
                self.out.push("\" encoding=\"");
                self.out.raw(&self.params.encoding)?;
                self.out.push("\"");
                if let Some(s) = self.params.standalone {
                    self.out.push(if s {
                        " standalone=\"yes\""
                    } else {
                        " standalone=\"no\""
                    });
                }
                self.out.push("?>");
                if self.params.indent {
                    self.out.push("\n");
                }
            }
        }
        let scope = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            match part {
                Part::Text(t) => self.out.text(t, self.text_escape())?,
                Part::Node(n) => {
                    let previous_node = i > 0
                        && matches!(&parts[i - 1], Part::Node(p) if p.kind() != NodeKind::Text);
                    if self.params.indent && previous_node && n.kind() != NodeKind::Text {
                        self.out.push("\n");
                    }
                    self.node(n, &scope, None, 0, self.params.indent, false, false)?;
                }
            }
        }
        Ok(())
    }

    fn text_escape(&self) -> Escape {
        if self.method == Method::Html {
            Escape::HtmlText
        } else {
            Escape::XmlText
        }
    }

    /// What is known of an element by its name, which the caller holds.
    fn info<'a>(&self, name: &'a Option<QName>) -> ElementInfo<'a> {
        let namespace = name.as_ref().and_then(QName::namespace).unwrap_or_default();
        let local = name.as_ref().map_or("", QName::local_name);
        let prefix = name.as_ref().and_then(QName::prefix).unwrap_or_default();
        if self.method == Method::Xml {
            return ElementInfo {
                named: name.is_some(),
                prefix,
                local,
                namespace,
                html: false,
            };
        }
        let html = match self.method {
            Method::Html => namespace.is_empty() || (self.html5 && namespace == XHTML),
            Method::Xhtml => namespace == XHTML || (self.html5 && namespace.is_empty()),
            _ => false,
        };
        let unprefixed = self.html5
            && matches!(self.method, Method::Html | Method::Xhtml)
            && [XHTML, SVG, MATHML].contains(&namespace);
        ElementInfo {
            named: name.is_some(),
            prefix: if unprefixed { "" } else { prefix },
            local,
            namespace,
            html,
        }
    }

    fn lexical(info: &ElementInfo<'_>) -> String {
        if info.prefix().is_empty() {
            info.local().to_owned()
        } else {
            format!("{}:{}", info.prefix(), info.local())
        }
    }

    /// Writes the element's name as [`Markup::lexical`] gives it.
    fn name(&mut self, info: &ElementInfo<'_>) -> XdmResult<()> {
        let prefix = info.prefix();
        if !prefix.is_empty() {
            self.out.raw(prefix)?;
            self.out.push(":");
        }
        self.out.raw(info.local())
    }

    fn listed(&self, list: &[ElementName], info: &ElementInfo<'_>) -> bool {
        list.iter().any(|n| {
            (n.namespace == info.namespace() && n.local == info.local())
                || (info.html
                    && self.method == Method::Html
                    && n.namespace.is_empty()
                    && n.local.eq_ignore_ascii_case(info.local()))
        })
    }

    fn doctype(&mut self, info: &ElementInfo<'_>) -> XdmResult<()> {
        let public = self.params.doctype_public.as_deref();
        let system = self.params.doctype_system.as_deref();
        let name = Self::lexical(info);
        let is_html_root = info.html && info.local().eq_ignore_ascii_case("html");
        let (written_name, public, system) = match self.method {
            Method::Xml => match system {
                Some(_) => (name, public, system),
                None => return Ok(()),
            },
            Method::Xhtml => match system {
                Some(_) => (name, public, system),
                None if self.html5 && is_html_root => (name, None, None),
                None => return Ok(()),
            },
            _ => {
                if system.is_none() && public.is_none() {
                    if self.html5 && is_html_root {
                        ("html".to_owned(), None, None)
                    } else {
                        return Ok(());
                    }
                } else {
                    ("html".to_owned(), public, system)
                }
            }
        };
        self.out.push("<!DOCTYPE ");
        self.out.raw(&written_name)?;
        let quoted = |s: &str| {
            if s.contains('"') {
                format!("'{s}'")
            } else {
                format!("\"{s}\"")
            }
        };
        match (public, system) {
            (Some(p), Some(s)) => {
                self.out
                    .raw(&format!(" PUBLIC {} {}", quoted(p), quoted(s)))?;
            }
            (Some(p), None) => self.out.raw(&format!(" PUBLIC {}", quoted(p)))?,
            (None, Some(s)) => self.out.raw(&format!(" SYSTEM {}", quoted(s)))?,
            (None, None) => {}
        }
        self.out.push(">\n");
        Ok(())
    }

    fn newline(&mut self, level: usize) {
        self.out.push("\n");
        for _ in 0..level {
            self.out.push("  ");
        }
    }

    /// Writes one node. `indent` says whether indentation is still allowed
    /// here (it is not inside suppressed elements or `xml:space="preserve"`),
    /// `raw` that text is written unescaped (HTML `script` and `style`),
    /// `cdata` that text children become CDATA sections. `within` is for a
    /// child of an element being written: the binding of that element's
    /// name, when `scope` is what any element with the parent's in-scope
    /// namespaces and that binding has inside (see [`needed`]).
    #[allow(clippy::too_many_arguments)]
    fn node(
        &mut self,
        node: &NodeHandle,
        scope: &Scope,
        within: Option<Own<'_>>,
        level: usize,
        indent: bool,
        raw: bool,
        cdata: bool,
    ) -> XdmResult<()> {
        match node.kind() {
            NodeKind::Document => {
                for child in node.children() {
                    self.node(&child, scope, None, level, indent, raw, cdata)?;
                }
            }
            NodeKind::Element => self.element(node, scope, within, level, indent, raw)?,
            NodeKind::Text => {
                let s = node.string_value_cow();
                // Text marked by `disable-output-escaping` is written as
                // it is, even in a CDATA section element.
                if node.escaping_disabled() {
                    self.out.text(&s, Escape::None)?;
                } else if cdata {
                    self.cdata(&s)?;
                } else if raw {
                    self.out.text(&s, Escape::None)?;
                } else {
                    self.out.text(&s, self.text_escape())?;
                }
            }
            NodeKind::Comment => {
                self.out.push("<!--");
                self.out.raw(&node.string_value())?;
                self.out.push("-->");
            }
            NodeKind::ProcessingInstruction => {
                self.out.push("<?");
                self.out
                    .raw(node.name().as_ref().map_or("", |n| n.local_name()))?;
                let data = node.string_value();
                if self.method == Method::Html && data.contains('>') {
                    // The HTML method ends a processing instruction at `>`.
                    return Err(XdmError::new(
                        "SERE0015",
                        "a processing instruction written with the HTML method cannot contain '>'",
                    ));
                }
                if !data.is_empty() {
                    self.out.push(" ");
                    self.out.raw(&data)?;
                }
                self.out.push(if self.method == Method::Html {
                    ">"
                } else {
                    "?>"
                });
            }
            NodeKind::Attribute | NodeKind::Namespace => {
                return Err(XdmError::new(
                    "SENR0001",
                    "an attribute or namespace node cannot be serialized on its own",
                ));
            }
        }
        Ok(())
    }

    fn cdata(&mut self, s: &str) -> XdmResult<()> {
        if s.is_empty() {
            return Ok(());
        }
        // `normalization-form` applies inside CDATA sections too.
        let s = &*self.out.normalize(s).into_owned();
        let mut open = false;
        let mut chars = s.char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            if !self.out.encodable(c) {
                if open {
                    self.out.push("]]>");
                    open = false;
                }
                self.out.push(&format!("&#x{:X};", u32::from(c)));
                continue;
            }
            if !open {
                self.out.push("<![CDATA[");
                open = true;
            }
            if c == ']' && s[i..].starts_with("]]>") {
                // Split "]]>" across two sections.
                self.out.push("]]]]><![CDATA[");
                chars.next();
                continue;
            }
            self.out.buf.push(c);
        }
        if open {
            self.out.push("]]>");
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn element(
        &mut self,
        node: &NodeHandle,
        scope: &Scope,
        within: Option<Own<'_>>,
        level: usize,
        indent: bool,
        inherited_raw: bool,
    ) -> XdmResult<()> {
        let name = node.name();
        let info = self.info(&name);
        if self.first_element {
            self.first_element = false;
            self.doctype(&info)?;
        }
        let own = info.own();
        // An element that declares no namespaces and is written with the
        // binding its parent is written with has the parent's in-scope
        // namespaces and the parent's scope: it needs no declarations.
        // Most elements are such, and are spared the walk up the tree
        // that finds their in-scope namespaces.
        let computed;
        let (decls, inner, plain): (&[_], _, _) =
            if same_binding(own, within) && !node.declares_namespaces() {
                (&[], scope, true)
            } else {
                let undeclare = self.params.undeclare_prefixes
                    && self.params.version.as_deref() == Some("1.1")
                    && self.method != Method::Html;
                let unprefixed: &[&str] =
                    if self.html5 && matches!(self.method, Method::Html | Method::Xhtml) {
                        &[XHTML, SVG, MATHML]
                    } else {
                        &[]
                    };
                computed = needed(node, scope, own, undeclare, unprefixed);
                (&computed.0[..], &computed.1, computed.2)
            };
        self.out.push("<");
        self.name(&info)?;
        for (prefix, uri) in decls {
            self.out.push(" xmlns");
            if !prefix.is_empty() {
                self.out.push(":");
                self.out.raw(prefix)?;
            }
            self.out.push("=\"");
            self.out.text(uri, Escape::XmlAttribute)?;
            self.out.push("\"");
        }
        let html_attrs = info.html && self.method == Method::Html;
        let is_head = info.html && info.local().eq_ignore_ascii_case("head");
        for attr in node.attributes() {
            let qn = attr.name();
            let local = qn.as_ref().map_or("", QName::local_name);
            let in_no_namespace = qn
                .as_ref()
                .is_none_or(|n| n.namespace().is_none_or(str::is_empty));
            let value = attr.string_value_cow();
            self.out.push(" ");
            if let Some(prefix) = qn.as_ref().and_then(QName::prefix) {
                self.out.raw(prefix)?;
                self.out.push(":");
            }
            self.out.raw(local)?;
            if html_attrs
                && in_no_namespace
                && lists(BOOLEAN_ATTRIBUTES, local)
                && value.eq_ignore_ascii_case(local)
            {
                continue;
            }
            let uri_escaped = info.html
                && in_no_namespace
                && self.params.escape_uri_attributes
                && lists(URI_ATTRIBUTES, local);
            let value = if uri_escaped {
                let value = self.out.normalize(&value);
                // A URI written from an IRI is in NFC (RFC 3987, section
                // 3.1), unless another normalization form was asked for.
                Cow::Owned(
                    if self.params.normalization_form == crate::params::NormalizationForm::None {
                        escape_uri(
                            &icu_normalizer::ComposingNormalizerBorrowed::new_nfc()
                                .normalize(&value),
                        )
                    } else {
                        escape_uri(&value)
                    },
                )
            } else {
                value
            };
            self.out.push("=\"");
            let escape = if inherited_raw {
                Escape::None
            } else if html_attrs {
                Escape::HtmlAttribute
            } else {
                Escape::XmlAttribute
            };
            if uri_escaped {
                // Character maps do not apply to an escaped URI attribute.
                self.out.text_unmapped(&value, escape)?;
            } else {
                self.out.text(&value, escape)?;
            }
            self.out.push("\"");
        }
        let content_type = is_head && self.params.include_content_type;
        // The children are read from the tree each time they are asked
        // for: a list of them for every element costs more than that.
        let children = || {
            node.children()
                .filter(move |c| !(content_type && is_content_type_meta(c)))
        };
        let mut rest = children();
        let first = rest.next();
        if first.is_none() && !content_type {
            let void = info.html
                && match self.method {
                    Method::Html | Method::Xhtml if self.html5 => lists(VOID_HTML5, info.local()),
                    _ => lists(VOID_HTML4, info.local()),
                };
            match self.method {
                Method::Xml => self.out.push("/>"),
                Method::Xhtml if void => self.out.push(" />"),
                Method::Html if void => self.out.push(">"),
                Method::Html if !info.html => self.out.push("/>"),
                _ => {
                    self.out.push("></");
                    self.name(&info)?;
                    self.out.push(">");
                }
            }
            return Ok(());
        }
        self.out.push(">");
        // HTML elements are known by their names in any case.
        let named = |name: &str| info.html && info.local().eq_ignore_ascii_case(name);
        let mut indent_inside = indent
            && !node.attributes().any(|a| {
                a.name()
                    .is_some_and(|n| n.namespace() == Some(XML) && n.local_name() == "space")
                    && a.string_value_cow().trim() == "preserve"
            })
            && !self.listed(&self.params.suppress_indentation, &info)
            && !(info.html && lists(NO_INDENT_HTML, info.local()));
        // What the children are matters only where whitespace may be
        // added.
        let has_text = indent_inside
            && children()
                .any(|c| c.kind() == NodeKind::Text && !c.string_value_cow().trim().is_empty());
        // HTML renders inline elements, comments and processing
        // instructions inline.
        let html_inline = indent_inside
            && info.html
            && children().any(|c| match c.kind() {
                NodeKind::Element => {
                    let name = c.name();
                    let ci = self.info(&name);
                    ci.html && lists(INLINE_HTML, ci.local())
                }
                NodeKind::Comment | NodeKind::ProcessingInstruction => true,
                _ => false,
            });
        let indent_here = indent_inside && !has_text && !html_inline;
        if has_text {
            // Mixed content: whitespace is not added inside, but may be
            // further down where an element holds only elements.
            indent_inside = indent_inside && !info.html;
        }
        let raw =
            inherited_raw || (self.method == Method::Html && (named("script") || named("style")));
        let cdata = (self.method != Method::Html || !info.html)
            && !self.params.cdata_section_elements.is_empty()
            && self.listed(&self.params.cdata_section_elements, &info);
        if content_type {
            if indent_here {
                self.newline(level + 1);
            }
            let media = self.params.media_type.as_deref().unwrap_or("text/html");
            self.out
                .push("<meta http-equiv=\"Content-Type\" content=\"");
            self.out.text(
                &format!("{media}; charset={}", self.params.encoding),
                Escape::XmlAttribute,
            )?;
            self.out.push(if self.method == Method::Html {
                "\">"
            } else {
                "\" />"
            });
        }
        // The children may take this element's scope as theirs when it
        // does not depend on this element's attributes.
        let within = own.filter(|_| plain);
        for child in first.into_iter().chain(rest) {
            if indent_here {
                if child.kind() == NodeKind::Text {
                    // Whitespace-only text is replaced by the indentation.
                    continue;
                }
                self.newline(level + 1);
            }
            self.node(&child, inner, within, level + 1, indent_inside, raw, cdata)?;
        }
        if indent_here {
            self.newline(level);
        }
        self.out.push("</");
        self.name(&info)?;
        self.out.push(">");
        Ok(())
    }
}

/// Whether an element's own binding is the one its parent is written
/// with. The strings are most often the very same, or empty, and are
/// then not compared byte by byte.
fn same_binding(own: Option<Own<'_>>, within: Option<Own<'_>>) -> bool {
    let same = |a: &str, b: &str| {
        a.len() == b.len() && (a.is_empty() || std::ptr::eq(a.as_ptr(), b.as_ptr()) || a == b)
    };
    match (own, within) {
        (Some(a), Some(b)) => same(a.0, b.0) && same(a.1, b.1),
        _ => false,
    }
}

/// Whether `list`, of names in lower case, has `name` in any case.
fn lists(list: &[&str], name: &str) -> bool {
    list.iter().any(|n| n.eq_ignore_ascii_case(name))
}

fn is_content_type_meta(node: &NodeHandle) -> bool {
    node.kind() == NodeKind::Element
        && node
            .name()
            .is_some_and(|n| n.local_name().eq_ignore_ascii_case("meta"))
        && node.attributes().any(|a| {
            a.name()
                .is_some_and(|n| n.local_name().eq_ignore_ascii_case("http-equiv"))
                && a.string_value().trim().eq_ignore_ascii_case("content-type")
        })
}

/// `escape-uri-attributes`: characters outside printable ASCII are written
/// as `%HH` escapes of their UTF-8 bytes (of the value in NFC, unless the
/// `normalization-form` parameter asks for another form).
fn escape_uri(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if (' '..='~').contains(&c) {
            out.push(c);
        } else {
            let mut b = [0u8; 4];
            for byte in c.encode_utf8(&mut b).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}
