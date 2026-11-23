//! Reading RELAX NG schemas in XML syntax (section 3 of the
//! specification) into an abstract syntax, doing the simplification steps
//! of sections 4.1 to 4.16 on the way: annotations are dropped,
//! `datatypeLibrary` and `ns` are inherited, `externalRef` and `include`
//! are replaced by what they name, `div` disappears, QNames are resolved,
//! and `optional`, `zeroOrMore` and `mixed` are written with the core
//! patterns.
//!
//! Sections 4.17 to 4.20 (combining definitions, nested grammars,
//! references) are in `grammar.rs`.

use std::sync::{Arc, OnceLock};

use urdr_xsd_regex::Regex;

use urdr_xdm::{NodeHandle, NodeKind, XML_NAMESPACE};
use urdr_xml_parse::uri::{has_scheme, resolve_reference};

use super::datatype::Context;
use super::pattern::NameClass;
use super::{Resolver, SchemaError};

/// The RELAX NG namespace.
pub const RNG_NAMESPACE: &str = "http://relaxng.org/ns/structure/1.0";
const XMLNS_NAMESPACE: &str = "http://www.w3.org/2000/xmlns";

type R<T> = Result<T, SchemaError>;

/// A pattern after the simplification steps of sections 4.1 to 4.16.
#[derive(Debug, Clone)]
pub(super) enum P {
    Empty,
    NotAllowed,
    Text,
    Element(NameClass, Box<P>),
    Attribute(NameClass, Box<P>),
    Group(Box<P>, Box<P>),
    Interleave(Box<P>, Box<P>),
    Choice(Box<P>, Box<P>),
    OneOrMore(Box<P>),
    List(Box<P>),
    Data {
        library: String,
        name: String,
        params: Vec<(String, String)>,
        except: Option<Box<P>>,
    },
    Value {
        library: String,
        name: String,
        text: String,
        cx: Context,
    },
    /// A reference to a definition of the grammar with this index.
    Ref(usize, String),
    /// The start of the grammar with this index.
    Grammar(usize),
}

/// How definitions of one name are combined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Combine {
    Choice,
    Interleave,
}

/// A `start` or `define` of a grammar.
#[derive(Debug, Clone)]
pub(super) struct Component {
    /// `None` for `start`.
    pub(super) name: Option<String>,
    pub(super) combine: Option<Combine>,
    pub(super) pattern: P,
    /// Where it was written, for messages.
    pub(super) location: String,
}

/// A grammar: its components and the grammar it is nested in.
#[derive(Debug, Default)]
pub(super) struct Grammar {
    pub(super) parent: Option<usize>,
    pub(super) components: Vec<Component>,
}

/// What an element inherits from the elements around it.
#[derive(Debug, Clone)]
struct Cx {
    ns: String,
    library: String,
    base: Option<String>,
    /// Whether the schema is in compact syntax, so the documents it names
    /// are too.
    compact: bool,
}

/// Reads one schema with the documents it refers to.
pub(super) struct Reader<'r> {
    resolver: &'r dyn Resolver,
    pub(super) grammars: Vec<Grammar>,
    /// URIs of the documents being read, to find loops.
    open: Vec<String>,
}

fn error(node: &NodeHandle, message: impl Into<String>) -> SchemaError {
    SchemaError {
        message: message.into(),
        location: Some(location(node)),
    }
}

/// The base URI and path of a node, for messages.
pub(super) fn location(node: &NodeHandle) -> String {
    let mut steps = Vec::new();
    let mut n = Some(node.clone());
    while let Some(x) = n {
        if x.kind() == NodeKind::Element {
            let name = x
                .name()
                .map(|q| q.local_name().to_owned())
                .unwrap_or_default();
            let pos = x
                .parent()
                .map(|p| {
                    p.children()
                        .take_while(|c| *c != x)
                        .filter(|c| c.kind() == NodeKind::Element && c.name() == x.name())
                        .count()
                        + 1
                })
                .unwrap_or(1);
            steps.push(format!("{name}[{pos}]"));
        }
        n = x.parent();
    }
    steps.reverse();
    let path = format!("/{}", steps.join("/"));
    match node.tree().base_uri(node.key()) {
        Some(b) => format!("{b}: {path}"),
        None => path,
    }
}

fn is_rng(node: &NodeHandle, local: &str) -> bool {
    node.kind() == NodeKind::Element
        && node
            .name()
            .is_some_and(|n| n.namespace() == Some(RNG_NAMESPACE) && n.local_name() == local)
}

fn rng_name(node: &NodeHandle) -> Option<String> {
    node.name()
        .filter(|n| n.namespace() == Some(RNG_NAMESPACE))
        .map(|n| n.local_name().to_owned())
}

/// The value of the unqualified attribute `name`.
fn attr(node: &NodeHandle, name: &str) -> Option<String> {
    node.attributes()
        .find(|a| {
            a.name()
                .is_some_and(|n| n.namespace().is_none() && n.local_name() == name)
        })
        .map(|a| a.string_value())
}

/// Like [`attr`], with whitespace trimmed (section 4.2).
fn trimmed(node: &NodeHandle, name: &str) -> Option<String> {
    attr(node, name).map(|v| trim(&v).to_owned())
}

fn trim(s: &str) -> &str {
    s.trim_matches([' ', '\t', '\n', '\r'])
}

/// Checks that an element has only the unqualified attributes `allowed`
/// (besides `ns` and `datatypeLibrary`). Qualified attributes in other
/// namespaces are annotations (section 4.1); those in the RELAX NG
/// namespace are errors.
fn check_attributes(node: &NodeHandle, allowed: &[&str]) -> R<()> {
    for a in node.attributes() {
        let Some(n) = a.name() else { continue };
        match n.namespace() {
            None => {
                let l = n.local_name();
                if !allowed.contains(&l) && l != "ns" && l != "datatypeLibrary" {
                    return Err(error(node, format!("attribute '{l}' is not allowed here")));
                }
            }
            Some(RNG_NAMESPACE) => {
                return Err(error(
                    node,
                    format!(
                        "attribute '{}' in the RELAX NG namespace is not allowed",
                        n.local_name()
                    ),
                ));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// The RELAX NG child elements of a node. Elements in other namespaces
/// are annotations and are skipped (section 4.1); text other than
/// whitespace is an error.
fn rng_children(node: &NodeHandle) -> R<Vec<NodeHandle>> {
    let mut out = Vec::new();
    for c in node.children() {
        match c.kind() {
            NodeKind::Element => {
                if c.name()
                    .is_some_and(|n| n.namespace() == Some(RNG_NAMESPACE))
                {
                    out.push(c);
                }
            }
            NodeKind::Text if !super::pattern::is_whitespace(&c.string_value()) => {
                return Err(error(node, "text is not allowed here"));
            }
            _ => {}
        }
    }
    Ok(out)
}

/// The text of `name`, `value` and `param`, which may hold no elements.
fn text_content(node: &NodeHandle) -> R<String> {
    if node.children().any(|c| c.kind() == NodeKind::Element) {
        return Err(error(node, "elements are not allowed here"));
    }
    Ok(node.string_value())
}

fn no_children(node: &NodeHandle) -> R<()> {
    if rng_children(node)?.is_empty() {
        Ok(())
    } else {
        Err(error(node, "this element must be empty"))
    }
}

/// Whether `s` is an NCName. Names follow the character classes of
/// XML 1.0 before its fifth edition, as RELAX NG does: a name starts with
/// a letter or `_`, never with a combining mark or digit.
fn is_ncname(s: &str) -> bool {
    static NCNAME: OnceLock<Option<Regex>> = OnceLock::new();
    NCNAME
        .get_or_init(|| Regex::xsd(r"[\p{L}\p{Nl}_][\c-[:]]*").ok())
        .as_ref()
        .is_some_and(|r| r.is_match(s).unwrap_or(false))
}

fn ncname_attr(node: &NodeHandle, name: &str) -> R<String> {
    let v = trimmed(node, name)
        .ok_or_else(|| error(node, format!("the attribute '{name}' is missing")))?;
    if !is_ncname(&v) {
        return Err(error(node, format!("'{v}' is not a valid NCName")));
    }
    Ok(v)
}

/// Joins patterns with a binary operator, nesting to the left (4.12).
fn fold(mut ps: Vec<P>, f: fn(Box<P>, Box<P>) -> P) -> Option<P> {
    if ps.is_empty() {
        return None;
    }
    let first = ps.remove(0);
    Some(
        ps.into_iter()
            .fold(first, |acc, p| f(Box::new(acc), Box::new(p))),
    )
}

fn fold_nc(ncs: Vec<NameClass>) -> Option<NameClass> {
    let mut it = ncs.into_iter();
    let first = it.next()?;
    Some(it.fold(first, |acc, n| {
        NameClass::Choice(Box::new(acc), Box::new(n))
    }))
}

impl<'r> Reader<'r> {
    pub(super) fn new(resolver: &'r dyn Resolver) -> Self {
        Reader {
            resolver,
            grammars: Vec::new(),
            open: Vec::new(),
        }
    }

    /// Reads the schema whose top element (or document) is `node`, and
    /// returns the index of its top grammar: the schema's own grammar,
    /// or one made around a schema that is a single pattern (4.18).
    pub(super) fn read(&mut self, node: &NodeHandle, compact: bool) -> R<usize> {
        let top = document_element(node)
            .ok_or_else(|| error(node, "the schema has no document element"))?;
        // The base URI around the top element: its own xml:base is
        // applied when it is read.
        let base = top
            .parent()
            .and_then(|p| p.tree().base_uri(p.key()))
            .or_else(|| top.tree().base_uri(top.key()))
            .map(|b| b.to_string());
        let cx = Cx {
            ns: String::new(),
            library: String::new(),
            base,
            compact,
        };
        if let Some(b) = &cx.base {
            self.open.push(b.clone());
        }
        if is_rng(&top, "grammar") {
            let cx = self.own(&top, &cx, true)?;
            check_attributes(&top, &[])?;
            self.grammar(&top, &cx, None)
        } else {
            self.grammars.push(Grammar::default());
            let g = self.grammars.len() - 1;
            let p = self.pattern(&top, &cx, g)?;
            self.grammars[g].components.push(Component {
                name: None,
                combine: None,
                pattern: p,
                location: location(&top),
            });
            Ok(g)
        }
    }

    /// The context of `node` itself: its own `ns`, `datatypeLibrary` and
    /// `xml:base` over those inherited. `apply_base` is false for the top
    /// element, whose base URI already includes its `xml:base`.
    fn own(&self, node: &NodeHandle, inherited: &Cx, apply_base: bool) -> R<Cx> {
        let mut cx = inherited.clone();
        if let Some(ns) = attr(node, "ns") {
            cx.ns = ns;
        }
        if let Some(lib) = attr(node, "datatypeLibrary") {
            let lib = trim(&lib).to_owned();
            if !lib.is_empty() && !is_absolute_uri(&lib) {
                return Err(error(
                    node,
                    format!("datatypeLibrary '{lib}' is not an absolute URI without a fragment"),
                ));
            }
            cx.library = lib;
        }
        if apply_base
            && let Some(b) = node.attributes().find(|a| {
                a.name().is_some_and(|n| {
                    n.namespace() == Some(XML_NAMESPACE) && n.local_name() == "base"
                })
            })
        {
            let b = b.string_value();
            cx.base = match &cx.base {
                Some(base) => resolve_reference(&b, base).or(Some(b)),
                None => Some(b),
            };
        }
        Ok(cx)
    }

    /// Reads a pattern element.
    fn pattern(&mut self, node: &NodeHandle, inherited: &Cx, g: usize) -> R<P> {
        let cx = self.own(node, inherited, true)?;
        let Some(kind) = rng_name(node) else {
            return Err(error(node, "expected a RELAX NG pattern"));
        };
        match kind.as_str() {
            "element" => {
                check_attributes(node, &["name"])?;
                let mut children = rng_children(node)?;
                let nc = match trimmed(node, "name") {
                    Some(n) => {
                        let (ns, local) = self.qname(node, &n, &cx.ns)?;
                        NameClass::Name(ns, local)
                    }
                    None => {
                        if children.is_empty() {
                            return Err(error(node, "an element needs a name"));
                        }
                        let first = children.remove(0);
                        self.name_class(&first, &cx)?
                    }
                };
                let content = self.patterns(node, &children, &cx, g, fold_group)?;
                Ok(P::Element(nc, Box::new(content)))
            }
            "attribute" => {
                check_attributes(node, &["name"])?;
                let mut children = rng_children(node)?;
                let nc = match trimmed(node, "name") {
                    Some(n) => {
                        // 4.8: without an ns attribute of its own, an
                        // attribute's unprefixed name is in no namespace.
                        let ns = attr(node, "ns").unwrap_or_default();
                        let (ns, local) = self.qname(node, &n, &ns)?;
                        NameClass::Name(ns, local)
                    }
                    None => {
                        if children.is_empty() {
                            return Err(error(node, "an attribute needs a name"));
                        }
                        let first = children.remove(0);
                        self.name_class(&first, &cx)?
                    }
                };
                check_attribute_name(node, &nc)?;
                let value = match children.len() {
                    0 => P::Text,
                    1 => self.pattern(&children[0], &cx, g)?,
                    _ => return Err(error(node, "an attribute has at most one pattern")),
                };
                Ok(P::Attribute(nc, Box::new(value)))
            }
            "group" | "interleave" | "choice" | "optional" | "zeroOrMore" | "oneOrMore"
            | "list" | "mixed" => {
                check_attributes(node, &[])?;
                let children = rng_children(node)?;
                let f = match kind.as_str() {
                    "interleave" => fold_interleave,
                    "choice" => fold_choice,
                    _ => fold_group,
                };
                let p = Box::new(self.patterns(node, &children, &cx, g, f)?);
                Ok(match kind.as_str() {
                    "optional" => P::Choice(p, Box::new(P::Empty)),
                    "zeroOrMore" => P::Choice(Box::new(P::OneOrMore(p)), Box::new(P::Empty)),
                    "oneOrMore" => P::OneOrMore(p),
                    "list" => P::List(p),
                    "mixed" => P::Interleave(p, Box::new(P::Text)),
                    _ => *p,
                })
            }
            "ref" | "parentRef" => {
                check_attributes(node, &["name"])?;
                no_children(node)?;
                let name = ncname_attr(node, "name")?;
                let scope = if kind == "ref" {
                    g
                } else {
                    self.grammars[g]
                        .parent
                        .ok_or_else(|| error(node, "parentRef outside a nested grammar"))?
                };
                Ok(P::Ref(scope, name))
            }
            "empty" | "notAllowed" | "text" => {
                check_attributes(node, &[])?;
                no_children(node)?;
                Ok(match kind.as_str() {
                    "empty" => P::Empty,
                    "notAllowed" => P::NotAllowed,
                    _ => P::Text,
                })
            }
            "data" => {
                check_attributes(node, &["type"])?;
                let name = ncname_attr(node, "type")?;
                let children = rng_children(node)?;
                let mut params = Vec::new();
                let mut except = None;
                for (i, c) in children.iter().enumerate() {
                    match rng_name(c).as_deref() {
                        Some("param") if except.is_none() => {
                            self.own(c, &cx, true)?;
                            check_attributes(c, &["name"])?;
                            let pname = ncname_attr(c, "name")?;
                            params.push((pname, text_content(c)?));
                        }
                        Some("except") if i == children.len() - 1 => {
                            let ecx = self.own(c, &cx, true)?;
                            check_attributes(c, &[])?;
                            let inner = rng_children(c)?;
                            except =
                                Some(Box::new(self.patterns(c, &inner, &ecx, g, fold_choice)?));
                        }
                        _ => {
                            return Err(error(
                                c,
                                "only param and a final except are allowed in data",
                            ));
                        }
                    }
                }
                Ok(P::Data {
                    library: cx.library.clone(),
                    name,
                    params,
                    except,
                })
            }
            "value" => {
                check_attributes(node, &["type"])?;
                let text = text_content(node)?;
                // 4.4: a value without a type is a built-in token.
                let (library, name) = match trimmed(node, "type") {
                    Some(t) => {
                        if !is_ncname(&t) {
                            return Err(error(node, format!("'{t}' is not a valid NCName")));
                        }
                        (cx.library.clone(), t)
                    }
                    None => (String::new(), "token".to_owned()),
                };
                let value_cx = Context {
                    bindings: node.tree().in_scope_namespaces(node.key()),
                    default: cx.ns.clone(),
                };
                Ok(P::Value {
                    library,
                    name,
                    text,
                    cx: value_cx,
                })
            }
            "externalRef" => {
                check_attributes(node, &["href"])?;
                no_children(node)?;
                let (uri, doc) = self.fetch(node, &cx)?;
                let top = document_element(&doc)
                    .ok_or_else(|| error(node, format!("'{uri}' has no document element")))?;
                // 4.6: the pattern keeps the ns in scope where it is used,
                // but its datatype library comes from its own document.
                let rcx = Cx {
                    ns: cx.ns.clone(),
                    library: String::new(),
                    base: Some(uri.clone()),
                    compact: cx.compact,
                };
                let result = self.pattern(&top, &rcx, g);
                self.open.pop();
                result
            }
            "grammar" => {
                check_attributes(node, &[])?;
                let inner = self.grammar(node, &cx, Some(g))?;
                Ok(P::Grammar(inner))
            }
            _ => Err(error(node, format!("'{kind}' is not a pattern"))),
        }
    }

    /// Reads the pattern children of `node` (one or more) and joins them.
    fn patterns(
        &mut self,
        node: &NodeHandle,
        children: &[NodeHandle],
        cx: &Cx,
        g: usize,
        f: fn(Box<P>, Box<P>) -> P,
    ) -> R<P> {
        let mut ps = Vec::new();
        for c in children {
            ps.push(self.pattern(c, cx, g)?);
        }
        fold(ps, f).ok_or_else(|| error(node, "at least one pattern is required"))
    }

    /// Resolves a QName written in a schema: prefixes through the
    /// element's namespaces, no prefix to `default`.
    fn qname(&self, node: &NodeHandle, qname: &str, default: &str) -> R<(String, String)> {
        match qname.split_once(':') {
            Some((prefix, local)) => {
                if !is_ncname(prefix) || !is_ncname(local) {
                    return Err(error(node, format!("'{qname}' is not a valid QName")));
                }
                let uri = if prefix == "xml" {
                    Some(Arc::from(XML_NAMESPACE))
                } else {
                    node.tree()
                        .in_scope_namespaces(node.key())
                        .into_iter()
                        .find(|(p, _)| &**p == prefix)
                        .map(|(_, u)| u)
                };
                match uri {
                    Some(u) => Ok((u.to_string(), local.to_owned())),
                    None => Err(error(
                        node,
                        format!("the prefix '{prefix}' is not declared"),
                    )),
                }
            }
            None => {
                if !is_ncname(qname) {
                    return Err(error(node, format!("'{qname}' is not a valid name")));
                }
                Ok((default.to_owned(), qname.to_owned()))
            }
        }
    }

    fn name_class(&mut self, node: &NodeHandle, inherited: &Cx) -> R<NameClass> {
        let cx = self.own(node, inherited, true)?;
        let kind = rng_name(node).unwrap_or_default();
        match kind.as_str() {
            "name" => {
                check_attributes(node, &[])?;
                let text = text_content(node)?;
                let (ns, local) = self.qname(node, trim(&text), &cx.ns)?;
                Ok(NameClass::Name(ns, local))
            }
            "anyName" | "nsName" => {
                check_attributes(node, &[])?;
                let children = rng_children(node)?;
                let except = match children.as_slice() {
                    [] => None,
                    [e] if is_rng(e, "except") => {
                        let ecx = self.own(e, &cx, true)?;
                        check_attributes(e, &[])?;
                        let mut ncs = Vec::new();
                        for c in rng_children(e)? {
                            ncs.push(self.name_class(&c, &ecx)?);
                        }
                        let nc =
                            fold_nc(ncs).ok_or_else(|| error(e, "except needs a name class"))?;
                        // 4.16.
                        if contains_any_name(&nc) || (kind == "nsName" && contains_ns_name(&nc)) {
                            return Err(error(
                                e,
                                format!("this name class is not allowed in the except of {kind}"),
                            ));
                        }
                        Some(Box::new(nc))
                    }
                    _ => return Err(error(node, format!("{kind} holds at most one except"))),
                };
                Ok(if kind == "anyName" {
                    NameClass::AnyName(except)
                } else {
                    NameClass::NsName(cx.ns.clone(), except)
                })
            }
            "choice" => {
                check_attributes(node, &[])?;
                let mut ncs = Vec::new();
                for c in rng_children(node)? {
                    ncs.push(self.name_class(&c, &cx)?);
                }
                fold_nc(ncs).ok_or_else(|| error(node, "choice needs a name class"))
            }
            _ => Err(error(node, "expected a name class")),
        }
    }

    /// Resolves `href` and fetches the document; the URI is pushed on the
    /// loop stack, and the caller pops it.
    fn fetch(&mut self, node: &NodeHandle, cx: &Cx) -> R<(String, NodeHandle)> {
        let href =
            trimmed(node, "href").ok_or_else(|| error(node, "the attribute 'href' is missing"))?;
        if href.contains('#') {
            return Err(error(node, "href must not have a fragment identifier"));
        }
        let uri = if has_scheme(&href) {
            href.clone()
        } else {
            cx.base
                .as_deref()
                .and_then(|b| resolve_reference(&href, b))
                .ok_or_else(|| error(node, format!("cannot resolve '{href}' without a base URI")))?
        };
        if self.open.contains(&uri) {
            return Err(error(node, format!("'{uri}' refers to itself")));
        }
        let doc = if cx.compact {
            let text = self
                .resolver
                .resolve_compact(&uri)
                .map_err(|e| error(node, format!("'{uri}': {e}")))?
                .ok_or_else(|| error(node, format!("'{uri}' was not found")))?;
            super::compact::to_xml(&text, Some(&uri))?
        } else {
            self.resolver
                .resolve(&uri)
                .map_err(|e| error(node, format!("'{uri}': {e}")))?
                .ok_or_else(|| error(node, format!("'{uri}' was not found")))?
        };
        self.open.push(uri.clone());
        Ok((uri, doc))
    }

    /// Reads a `grammar` element into a new grammar; returns its index.
    fn grammar(&mut self, node: &NodeHandle, cx: &Cx, parent: Option<usize>) -> R<usize> {
        self.grammars.push(Grammar {
            parent,
            components: Vec::new(),
        });
        let g = self.grammars.len() - 1;
        let components = self.grammar_content(node, cx, g, false)?;
        self.grammars[g].components = components;
        Ok(g)
    }

    /// The components inside a `grammar`, `div` or `include` element, with
    /// `div` flattened and `include` replaced (4.7, 4.11).
    fn grammar_content(
        &mut self,
        node: &NodeHandle,
        cx: &Cx,
        g: usize,
        in_include: bool,
    ) -> R<Vec<Component>> {
        let mut out = Vec::new();
        for c in rng_children(node)? {
            let ccx = self.own(&c, cx, true)?;
            match rng_name(&c).as_deref() {
                Some("start") => {
                    check_attributes(&c, &["combine"])?;
                    let combine = combine(&c)?;
                    let children = rng_children(&c)?;
                    let [p] = children.as_slice() else {
                        return Err(error(&c, "start holds exactly one pattern"));
                    };
                    let pattern = self.pattern(p, &ccx, g)?;
                    out.push(Component {
                        name: None,
                        combine,
                        pattern,
                        location: location(&c),
                    });
                }
                Some("define") => {
                    check_attributes(&c, &["name", "combine"])?;
                    let name = ncname_attr(&c, "name")?;
                    let combine = combine(&c)?;
                    let children = rng_children(&c)?;
                    let pattern = self.patterns(&c, &children, &ccx, g, fold_group)?;
                    out.push(Component {
                        name: Some(name),
                        combine,
                        pattern,
                        location: location(&c),
                    });
                }
                Some("div") => {
                    check_attributes(&c, &[])?;
                    out.extend(self.grammar_content(&c, &ccx, g, in_include)?);
                }
                Some("include") if !in_include => {
                    check_attributes(&c, &["href"])?;
                    out.extend(self.include(&c, &ccx, g)?);
                }
                _ => return Err(error(&c, "not allowed in a grammar")),
            }
        }
        Ok(out)
    }

    /// The components an `include` element brings in (4.7): those of the
    /// included grammar, with the ones the include element redefines
    /// replaced by its own.
    fn include(&mut self, node: &NodeHandle, cx: &Cx, g: usize) -> R<Vec<Component>> {
        let (uri, doc) = self.fetch(node, cx)?;
        let result = (|| {
            let top = document_element(&doc)
                .ok_or_else(|| error(node, format!("'{uri}' has no document element")))?;
            if !is_rng(&top, "grammar") {
                return Err(error(node, format!("'{uri}' is not a RELAX NG grammar")));
            }
            let icx = Cx {
                ns: cx.ns.clone(),
                library: String::new(),
                base: Some(uri.clone()),
                compact: cx.compact,
            };
            let icx = self.own(&top, &icx, true)?;
            check_attributes(&top, &[])?;
            self.grammar_content(&top, &icx, g, false)
        })();
        self.open.pop();
        let included = result?;
        let own = self.grammar_content(node, cx, g, true)?;
        let overrides_start = own.iter().any(|c| c.name.is_none());
        let mut kept = Vec::new();
        for c in &own {
            let found = included.iter().any(|i| i.name == c.name);
            if !found {
                return Err(error(
                    node,
                    match &c.name {
                        Some(n) => format!("the included grammar has no definition of '{n}'"),
                        None => "the included grammar has no start".to_owned(),
                    },
                ));
            }
        }
        for i in included {
            let replaced = match &i.name {
                None => overrides_start,
                Some(n) => own.iter().any(|c| c.name.as_deref() == Some(n.as_str())),
            };
            if !replaced {
                kept.push(i);
            }
        }
        kept.extend(own);
        Ok(kept)
    }
}

/// Whether `s` is an absolute URI without a fragment, by RFC 2396: a
/// scheme, then at least one character; `%` only in escapes of two hex
/// digits; no spaces or other characters URIs exclude.
fn is_absolute_uri(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once(':') else {
        return false;
    };
    let mut sc = scheme.chars();
    if !sc.next().is_some_and(|c| c.is_ascii_alphabetic())
        || !sc.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        || rest.is_empty()
    {
        return false;
    }
    let bytes = rest.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = rest[i..].chars().next().unwrap_or(' ');
        match c {
            '%' => {
                let hex = |j: usize| bytes.get(j).is_some_and(u8::is_ascii_hexdigit);
                if !hex(i + 1) || !hex(i + 2) {
                    return false;
                }
                i += 3;
                continue;
            }
            '#' | ' ' | '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`' => return false,
            c if c.is_control() => return false,
            _ => {}
        }
        i += c.len_utf8();
    }
    true
}

fn fold_group(a: Box<P>, b: Box<P>) -> P {
    P::Group(a, b)
}

fn fold_interleave(a: Box<P>, b: Box<P>) -> P {
    P::Interleave(a, b)
}

fn fold_choice(a: Box<P>, b: Box<P>) -> P {
    P::Choice(a, b)
}

fn combine(node: &NodeHandle) -> R<Option<Combine>> {
    match trimmed(node, "combine").as_deref() {
        None => Ok(None),
        Some("choice") => Ok(Some(Combine::Choice)),
        Some("interleave") => Ok(Some(Combine::Interleave)),
        Some(other) => Err(error(
            node,
            format!("combine '{other}' is not choice or interleave"),
        )),
    }
}

fn contains_any_name(nc: &NameClass) -> bool {
    match nc {
        NameClass::AnyName(_) => true,
        NameClass::NsName(_, e) => e.as_deref().is_some_and(contains_any_name),
        NameClass::Name(..) => false,
        NameClass::Choice(a, b) => contains_any_name(a) || contains_any_name(b),
    }
}

fn contains_ns_name(nc: &NameClass) -> bool {
    match nc {
        NameClass::NsName(..) => true,
        NameClass::AnyName(e) => e.as_deref().is_some_and(contains_ns_name),
        NameClass::Name(..) => false,
        NameClass::Choice(a, b) => contains_ns_name(a) || contains_ns_name(b),
    }
}

/// 4.16: attributes may not be namespace declarations.
fn check_attribute_name(node: &NodeHandle, nc: &NameClass) -> R<()> {
    fn bad(nc: &NameClass) -> bool {
        match nc {
            NameClass::Name(ns, l) => ns == XMLNS_NAMESPACE || (ns.is_empty() && l == "xmlns"),
            NameClass::NsName(ns, e) => ns == XMLNS_NAMESPACE || e.as_deref().is_some_and(bad),
            NameClass::AnyName(e) => e.as_deref().is_some_and(bad),
            NameClass::Choice(a, b) => bad(a) || bad(b),
        }
    }
    if bad(nc) {
        return Err(error(
            node,
            "an attribute cannot be a namespace declaration (xmlns)",
        ));
    }
    Ok(())
}

/// The element of a document node, or the element itself.
pub(super) fn document_element(node: &NodeHandle) -> Option<NodeHandle> {
    match node.kind() {
        NodeKind::Document => {
            let mut els = node.children().filter(|c| c.kind() == NodeKind::Element);
            match (els.next(), els.next()) {
                (Some(e), None) => Some(e),
                _ => None,
            }
        }
        NodeKind::Element => Some(node.clone()),
        _ => None,
    }
}
