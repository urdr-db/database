//! Whitespace stripping of source documents: `xsl:strip-space` and
//! `xsl:preserve-space` (XSLT 3.0 section 4.3).
//!
//! The rules apply while a source document is built, so stripped text
//! nodes never exist and node identity, document order and the document
//! URI stay as the parser made them.
//!
//! Whitespace in an element whose type the document's DTD declares with
//! element content is left out as well, whatever the stylesheet declares
//! ([`ElementContent`], decision `source-element-content`).
//!
//! In a validated document, whitespace in an element with simple content
//! stays, whatever the stylesheet declares ([`SimpleContent`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_xdm::{ContentVariety, NodeHandle, NodeKind};
use urdr_xml_parse::doctype::{ContentSpec, DocumentType};
use urdr_xml_parse::tree::{Tree, TreeBuilder};
use urdr_xml_parse::{Event, ParseOptions, Parser, QName, XmlError};

use crate::compile::Stylesheet;
use crate::names::XML_NS;
use crate::xpath::resolve_qname;

/// The element names a `xsl:strip-space` or `xsl:preserve-space` lists.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NameTest {
    /// `*`
    Any,
    /// `prefix:*` or `Q{uri}*`
    Namespace(String),
    /// `*:local`
    Local(String),
    /// A name: namespace URI and local part.
    Name(String, String),
}

impl NameTest {
    fn matches(&self, uri: &str, local: &str) -> bool {
        match self {
            NameTest::Any => true,
            NameTest::Namespace(u) => u == uri,
            NameTest::Local(l) => l == local,
            NameTest::Name(u, l) => u == uri && l == local,
        }
    }

    /// The default priority, as for the same test in a pattern.
    fn priority(&self) -> f64 {
        match self {
            NameTest::Any => -0.5,
            NameTest::Namespace(_) | NameTest::Local(_) => -0.25,
            NameTest::Name(..) => 0.0,
        }
    }
}

struct Rule {
    test: NameTest,
    precedence: u32,
    /// Declaration order, so a later rule wins a tie.
    order: usize,
    strip: bool,
}

/// The stylesheet's whitespace stripping rules.
#[derive(Default)]
pub struct SpaceRules {
    rules: Vec<Rule>,
}

impl std::fmt::Debug for SpaceRules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpaceRules")
            .field("rules", &self.rules.len())
            .finish()
    }
}

impl SpaceRules {
    /// The rules of the `xsl:strip-space` and `xsl:preserve-space`
    /// declarations of `stylesheet`'s top-level package. They apply to
    /// the source documents and to the documents the code of that
    /// package reads; a package it uses has rules of its own
    /// ([`SpaceRules::of_package`]).
    #[must_use]
    pub fn of(stylesheet: &Stylesheet) -> Self {
        Self::of_package(stylesheet, 0)
    }

    /// The rules of the `xsl:strip-space` and `xsl:preserve-space`
    /// declarations of one package of `stylesheet`: 0 for the top-level
    /// package, otherwise the use of a package as
    /// [`crate::compile::Declaration::package`] numbers it. The
    /// declarations of a package are local to it (section 4.3): they
    /// decide the stripping of the documents that `doc`, `document`,
    /// `collection` and `xsl:source-document` read from the code of that
    /// package, and of no others.
    #[must_use]
    pub fn of_package(stylesheet: &Stylesheet, package: u32) -> Self {
        let mut rules = Vec::new();
        for d in stylesheet
            .declarations
            .iter()
            .filter(|d| d.package == package)
        {
            let strip = match d.element.name {
                "strip-space" => true,
                "preserve-space" => false,
                _ => continue,
            };
            let names = &d.element.settings.names;
            for token in d.element.text("elements").unwrap_or("").split_whitespace() {
                let test = if token == "*" {
                    NameTest::Any
                } else if let Some(local) = token.strip_prefix("*:") {
                    NameTest::Local(local.to_owned())
                } else if let Some(rest) = token.strip_prefix("Q{")
                    && let Some(uri) = rest.strip_suffix("}*")
                {
                    NameTest::Namespace(uri.to_owned())
                } else if let Some(prefix) = token.strip_suffix(":*") {
                    match resolve_qname(&format!("{prefix}:x"), names, None) {
                        Ok(n) => NameTest::Namespace(n.uri),
                        Err(_) => continue,
                    }
                } else {
                    let default = names.default_element_namespace.as_str();
                    match resolve_qname(token, names, Some(default)) {
                        Ok(n) => NameTest::Name(n.uri, n.local),
                        Err(_) => continue,
                    }
                };
                let order = rules.len();
                rules.push(Rule {
                    test,
                    precedence: d.precedence,
                    order,
                    strip,
                });
            }
        }
        SpaceRules { rules }
    }

    /// Whether these rules and `other` strip the same elements: the
    /// same name tests, each stripping or preserving, in the same order
    /// of import precedence and declaration; or no stripping at all in
    /// either. Rules that differ only in how they are written may count
    /// as different, which costs a second copy of a document and nothing
    /// else.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        if self.is_empty() && other.is_empty() {
            return true;
        }
        // Import precedences are counted across the packages of a
        // stylesheet, so only their order within a package compares.
        fn shape(rules: &[Rule]) -> Vec<(&NameTest, bool, usize)> {
            let mut precedences: Vec<u32> = rules.iter().map(|r| r.precedence).collect();
            precedences.sort_unstable();
            precedences.dedup();
            rules
                .iter()
                .map(|r| {
                    let rank = precedences.binary_search(&r.precedence).unwrap_or(0);
                    (&r.test, r.strip, rank)
                })
                .collect()
        }
        shape(&self.rules) == shape(&other.rules)
    }

    /// Whether there are no rules, so nothing is stripped.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.rules.iter().any(|r| r.strip)
    }

    /// Whether whitespace text nodes are stripped from elements named
    /// `{uri}local`: the best matching rule by import precedence, then
    /// priority, then declaration order.
    #[must_use]
    pub fn strips(&self, uri: &str, local: &str) -> bool {
        self.rules
            .iter()
            .filter(|r| r.test.matches(uri, local))
            .max_by(|a, b| {
                a.precedence
                    .cmp(&b.precedence)
                    .then(a.test.priority().total_cmp(&b.test.priority()))
                    .then(a.order.cmp(&b.order))
            })
            .is_some_and(|r| r.strip)
    }
}

/// The element types a document's DTD declares with element content:
/// children only, as in `<!ELEMENT list (item*)>`. Whitespace between
/// the children of such an element is not part of the document's
/// content (the data model builds no text node for it), so a source
/// document is read without it, as the note in XSLT 3.0 section 4.3.1
/// describes. `xml:space="preserve"` keeps it, as it keeps the
/// whitespace `xsl:strip-space` names.
#[derive(Debug, Default)]
pub(crate) struct ElementContent(HashSet<String>);

impl ElementContent {
    /// The element types of `doctype`, each by its first declaration.
    pub(crate) fn of(doctype: Option<&DocumentType>) -> Self {
        let mut seen = HashSet::new();
        let mut names = HashSet::new();
        for e in doctype.map_or(&[][..], |d| &d.elements) {
            if seen.insert(e.name.as_str()) && matches!(e.content, ContentSpec::Children(_)) {
                names.insert(e.name.clone());
            }
        }
        ElementContent(names)
    }

    /// Whether the DTD declares the element type of `name`, compared as
    /// written (a DTD knows prefixes, not namespaces).
    pub(crate) fn holds(&self, name: &QName) -> bool {
        if self.0.is_empty() {
            return false;
        }
        match &name.prefix {
            Some(p) => self.0.contains(&format!("{p}:{}", name.local)),
            None => self.0.contains(&name.local),
        }
    }
}

/// The elements of a validated document whose whitespace text nodes
/// stay whatever `xsl:strip-space` says: those whose type annotation is
/// a simple type or a complex type with simple content (XSLT 3.0,
/// section 4.4.2). Stripping there could make the element invalid: a
/// value of `xs:string` with `minLength` 1 may be one space.
///
/// Elements are known by their place in document order, so the set is
/// for the text the validated document was parsed from.
#[derive(Debug, Default)]
pub struct SimpleContent(HashSet<usize>);

impl SimpleContent {
    /// The elements with simple content in the tree of `validated`, a
    /// document node or an element as validation annotated it.
    #[must_use]
    pub fn of(validated: &NodeHandle) -> Self {
        let mut found = HashSet::new();
        let mut seen = 0;
        // Document order, without recursion: the next nodes to visit,
        // last first.
        let mut next = vec![validated.clone()];
        while let Some(n) = next.pop() {
            if n.kind() == NodeKind::Element {
                let simple = n
                    .type_annotation()
                    .is_some_and(|t| t.content_variety() == ContentVariety::Simple);
                if simple {
                    found.insert(seen);
                }
                seen += 1;
            }
            let children: Vec<NodeHandle> = n.children().collect();
            next.extend(children.into_iter().rev());
        }
        SimpleContent(found)
    }

    /// Whether no element has simple content.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn whitespace(text: &str) -> bool {
    text.bytes()
        .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
}

/// Parses a source document, leaving out the whitespace text nodes that
/// `rules` strip and those in elements the document's DTD declares with
/// element content. Whitespace inside an element with
/// `xml:space="preserve"` (or below one, up to an `xml:space="default"`)
/// is kept.
///
/// # Errors
/// The first parse error.
pub fn parse_source(
    input: &[u8],
    options: ParseOptions<'_>,
    rules: &SpaceRules,
) -> Result<Arc<Tree>, XmlError> {
    parse_validated_source(input, options, rules, &SimpleContent::default())
}

/// [`parse_source`] for a document that is validated, which keeps its
/// whitespace in elements with simple content: `keep` names them
/// ([`SimpleContent::of`] the same text, parsed with no rules and
/// validated). The tree returned is not validated; validating it gives
/// the source document with its type annotations.
///
/// # Errors
/// The first parse error.
pub fn parse_validated_source(
    input: &[u8],
    options: ParseOptions<'_>,
    rules: &SpaceRules,
    keep: &SimpleContent,
) -> Result<Arc<Tree>, XmlError> {
    let mut parser = Parser::from_bytes(input, options)?;
    let mut builder = TreeBuilder::located(&options);
    // For each open element: whether whitespace in it is stripped, and
    // whether xml:space="preserve" is in force.
    let mut open: Vec<(bool, bool)> = Vec::new();
    // Character data since the last other event, and whether all of it
    // is whitespace.
    let mut pending: Vec<Event> = Vec::new();
    let mut blank = true;
    // Known once the document type declaration is read, which is before
    // the first element.
    let mut element_content: Option<ElementContent> = None;
    // How many start tags came before, which numbers the elements as
    // `keep` does.
    let mut elements = 0;
    // What `rules` say of each element name met so far, by local name
    // and then namespace: a stylesheet can have hundreds of rules, each
    // tried for a name, and a document has few names.
    let mut by_name: HashMap<String, Vec<(String, bool)>> = HashMap::new();
    let flush = |builder: &mut TreeBuilder,
                 pending: &mut Vec<Event>,
                 blank: &mut bool,
                 strip: bool|
     -> Result<(), XmlError> {
        if !(strip && *blank) {
            for e in pending.drain(..) {
                builder.event(e)?;
            }
        }
        pending.clear();
        *blank = true;
        Ok(())
    };
    while let Some(e) = parser.next_event()? {
        let strip = open.last().is_some_and(|&(s, preserve)| s && !preserve);
        match e {
            // Where nothing is stripped, character data goes straight
            // into the tree; none is pending there.
            Event::Text(_) | Event::CData(_) if !strip => {
                builder.event(e)?;
                continue;
            }
            Event::Text(ref t) | Event::CData(ref t) => {
                blank = blank && whitespace(t);
                pending.push(e);
                continue;
            }
            _ => {}
        }
        flush(&mut builder, &mut pending, &mut blank, strip)?;
        match &e {
            Event::StartElement(s) => {
                let inherited = open.last().is_some_and(|&(_, p)| p);
                let preserve = s
                    .attributes
                    .iter()
                    .find(|a| a.name.local == "space" && a.name.uri.as_deref() == Some(XML_NS))
                    .map_or(inherited, |a| match a.value.trim() {
                        "preserve" => true,
                        "default" => false,
                        _ => inherited,
                    });
                let uri = s.name.uri.as_deref().unwrap_or("");
                let declared = element_content
                    .get_or_insert_with(|| ElementContent::of(parser.document_type()));
                let known = by_name
                    .get(&*s.name.local)
                    .and_then(|names| names.iter().find(|(u, _)| u == uri));
                let by_rule = match known {
                    Some(&(_, strips)) => strips,
                    None => {
                        let strips = rules.strips(uri, &s.name.local);
                        by_name
                            .entry(s.name.local.to_string())
                            .or_default()
                            .push((uri.to_owned(), strips));
                        strips
                    }
                };
                let named = by_rule && !keep.0.contains(&elements);
                elements += 1;
                open.push((named || declared.holds(&s.name), preserve));
            }
            Event::EndElement(_) => {
                open.pop();
            }
            _ => {}
        }
        builder.event_of(&parser, e)?;
    }
    flush(&mut builder, &mut pending, &mut blank, false)?;
    builder.unparsed_entities(parser.unparsed_entities());
    builder.finish()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::compile::{CompileOptions, read_stylesheet};

    fn rules(decls: &str) -> SpaceRules {
        let text = format!(
            r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns:p="urn:p" version="3.0">{decls}</xsl:stylesheet>"#
        );
        let s =
            read_stylesheet(text.as_bytes(), "file:///s.xsl", &CompileOptions::default()).unwrap();
        SpaceRules::of(&s)
    }

    fn strip(decls: &str, xml: &str) -> String {
        let tree = parse_source(xml.as_bytes(), ParseOptions::default(), &rules(decls)).unwrap();
        let root = tree.root_handle();
        let mut out = Vec::new();
        fn walk(n: &urdr_xdm::NodeHandle, out: &mut Vec<String>) {
            for c in n.children() {
                if c.kind() == urdr_xdm::NodeKind::Text {
                    out.push(format!("[{}]", c.string_value()));
                }
                walk(&c, out);
            }
        }
        walk(&root, &mut out);
        out.concat()
    }

    #[test]
    fn strips_by_name_and_priority() {
        let xml = "<a xmlns:p='urn:p'> <b> </b><p:c> </p:c><d xml:space='preserve'> <b> </b></d><b>x </b></a>";
        assert_eq!(
            strip(r#"<xsl:strip-space elements="*"/>"#, xml),
            "[ ][ ][x ]"
        );
        assert_eq!(
            strip(
                r#"<xsl:strip-space elements="*"/><xsl:preserve-space elements="b"/>"#,
                xml
            ),
            "[ ][ ][ ][x ]"
        );
        assert_eq!(
            strip(r#"<xsl:strip-space elements="p:*"/>"#, xml),
            "[ ][ ][ ][ ][x ]"
        );
        assert_eq!(strip("", xml), "[ ][ ][ ][ ][ ][x ]");
        // A name met again gets the answer it got, and a name is its
        // namespace too.
        let xml = "<a xmlns:p='urn:p'><b> </b><p:b> </p:b><b>  </b><p:b>  </p:b><b xmlns='urn:p'> </b></a>";
        assert_eq!(
            strip(r#"<xsl:strip-space elements="p:b"/>"#, xml),
            "[ ][  ]"
        );
        assert_eq!(
            strip(r#"<xsl:strip-space elements="b"/>"#, xml),
            "[ ][  ][ ]"
        );
    }

    #[test]
    fn leaves_out_whitespace_in_dtd_element_content() {
        // `list` and `p:pair` have element content; `item` is mixed and
        // `any` may hold anything.
        let dtd = "<!DOCTYPE list [<!ELEMENT list (item|p:pair|any)*><!ELEMENT item (#PCDATA|b)*>\
                   <!ELEMENT p:pair (item, item)><!ELEMENT any ANY><!ELEMENT b EMPTY>]>";
        let xml = format!(
            "{dtd}<list xmlns:p='urn:p'> <item> </item> <p:pair> <item>x</item> <item/> </p:pair> <any> </any> </list>"
        );
        assert_eq!(strip("", &xml), "[ ][x][ ]");
        // No stylesheet declaration brings it back.
        assert_eq!(
            strip(r#"<xsl:preserve-space elements="*"/>"#, &xml),
            "[ ][x][ ]"
        );
        // `xml:space="preserve"` does.
        let xml = format!("{dtd}<list xml:space='preserve'> <item/> </list>");
        assert_eq!(strip("", &xml), "[ ][ ]");
        // Without a declaration for the element, nothing is left out.
        assert_eq!(strip("", "<list> <item/> </list>"), "[ ][ ]");
    }
}
