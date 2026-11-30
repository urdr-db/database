//! Stylesheet modules read into a small tree with source positions.
//!
//! A stylesheet module is read with `urdr-xml-parse`. Comments and
//! processing instructions are dropped and whitespace-only text is
//! stripped (section 4.3 of the XSLT 3.0 specification), except inside
//! `xsl:text` or where `xml:space="preserve"` is in scope. Every element
//! and attribute value remembers where it is in the module's text, so
//! errors can point there.

use std::sync::{Arc, OnceLock};

use urdr_xml_parse::{Event, ParseOptions, Parser};

use crate::error::{Location, Result, XsltError};
use crate::names::{XML_NS, XSLT_NS};

/// A position in one module: the module's index in the [`SourceMap`] and a
/// byte offset into its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pos {
    /// Index of the module in the source map.
    pub file: u32,
    /// Byte offset into the module's text.
    pub offset: u32,
}

/// The text of every module read, so positions can be turned into lines
/// and columns.
#[derive(Debug, Clone, Default)]
pub struct SourceMap {
    files: Vec<Module>,
}

/// One module of a [`SourceMap`].
#[derive(Debug, Clone, Default)]
struct Module {
    uri: String,
    text: Arc<[u8]>,
    /// The offset each line starts at, found when a location in the
    /// module is first asked for: a transformation may ask for many (one
    /// for every error raised, also those `xsl:try` or a pattern catch).
    lines: OnceLock<Vec<u32>>,
}

impl SourceMap {
    /// Adds a module's text and returns its index.
    pub fn add(&mut self, uri: &str, text: Arc<[u8]>) -> u32 {
        self.files.push(Module {
            uri: uri.to_owned(),
            text,
            lines: OnceLock::new(),
        });
        u32::try_from(self.files.len() - 1).unwrap_or(u32::MAX)
    }

    /// The URI of module `file`.
    #[must_use]
    pub fn uri(&self, file: u32) -> &str {
        self.files.get(file as usize).map_or("", |m| &m.uri)
    }

    /// The line and column of `pos`.
    #[must_use]
    pub fn location(&self, pos: Pos) -> Location {
        let Some(module) = self.files.get(pos.file as usize) else {
            return Location::default();
        };
        let text = &module.text;
        let end = (pos.offset as usize).min(text.len());
        let lines = module.lines.get_or_init(|| {
            let after = text
                .iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .map(|(i, _)| u32::try_from(i + 1).unwrap_or(u32::MAX));
            std::iter::once(0).chain(after).collect()
        });
        // The lines that start at or before the position: the last of
        // them is the position's.
        let line = lines.partition_point(|start| *start as usize <= end);
        let line_start = line
            .checked_sub(1)
            .and_then(|i| lines.get(i))
            .map_or(0, |start| *start as usize);
        let column = String::from_utf8_lossy(text.get(line_start..end).unwrap_or_default())
            .chars()
            .count()
            + 1;
        Location {
            uri: module.uri.clone(),
            line: u32::try_from(line).unwrap_or(u32::MAX),
            column: u32::try_from(column).unwrap_or(u32::MAX),
        }
    }
}

/// An expanded name with the prefix it was written with.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct XName {
    /// Namespace URI, empty for none.
    pub uri: String,
    /// Local part.
    pub local: String,
    /// Prefix as written.
    pub prefix: Option<String>,
}

impl XName {
    /// Whether this is `{uri}local`.
    #[must_use]
    pub fn is(&self, uri: &str, local: &str) -> bool {
        self.uri == uri && self.local == local
    }

    /// The name as written.
    #[must_use]
    pub fn lexical(&self) -> String {
        match &self.prefix {
            Some(p) => format!("{p}:{}", self.local),
            None => self.local.clone(),
        }
    }
}

/// An attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    /// Its name.
    pub name: XName,
    /// The normalized value.
    pub value: String,
    /// Where the value starts.
    pub pos: Pos,
}

/// A node of a stylesheet tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// An element.
    Element(Element),
    /// Text that survived whitespace stripping.
    Text(String, Pos),
}

/// An element of a stylesheet module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    /// Its name.
    pub name: XName,
    /// Attributes, without namespace declarations.
    pub attrs: Vec<Attr>,
    /// Namespace declarations written on this element, `(prefix, uri)`,
    /// prefix empty for the default namespace.
    pub declared: Vec<(String, String)>,
    /// Namespaces in scope, `(prefix, uri)`; prefix empty for the default
    /// namespace. `xml` is always bound.
    pub namespaces: Arc<Vec<(String, String)>>,
    /// Children in document order.
    pub children: Vec<Node>,
    /// Where the start tag begins.
    pub pos: Pos,
    /// Base URI (from the module URI and `xml:base`).
    pub base_uri: String,
}

impl Element {
    /// Whether this is the XSLT element `xsl:local`.
    #[must_use]
    pub fn is_xsl(&self, local: &str) -> bool {
        self.name.is(XSLT_NS, local)
    }

    /// An attribute in no namespace.
    #[must_use]
    pub fn attr(&self, local: &str) -> Option<&Attr> {
        self.attrs
            .iter()
            .find(|a| a.name.uri.is_empty() && a.name.local == local)
    }

    /// The value of an attribute in no namespace.
    #[must_use]
    pub fn value(&self, local: &str) -> Option<&str> {
        self.attr(local).map(|a| a.value.as_str())
    }

    /// The URI bound to `prefix` (empty for the default namespace).
    #[must_use]
    pub fn namespace(&self, prefix: &str) -> Option<&str> {
        self.namespaces
            .iter()
            .rev()
            .find(|(p, _)| p == prefix)
            .map(|(_, u)| u.as_str())
            .filter(|u| !u.is_empty() || prefix.is_empty())
    }

    /// Child elements, in order.
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            Node::Text(..) => None,
        })
    }
}

/// Finds the attribute values in a raw start tag `<name a="v" ...>` and
/// returns each attribute's name as written with the offset of its value
/// within `tag`.
fn attribute_offsets(tag: &[u8]) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut i = 1;
    // Skip the element name.
    while i < tag.len() && !tag[i].is_ascii_whitespace() && tag[i] != b'>' && tag[i] != b'/' {
        i += 1;
    }
    loop {
        while i < tag.len() && tag[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < tag.len() && !tag[i].is_ascii_whitespace() && tag[i] != b'=' && tag[i] != b'>' {
            i += 1;
        }
        if start == i || i >= tag.len() {
            break;
        }
        let name = String::from_utf8_lossy(&tag[start..i]).into_owned();
        while i < tag.len() && tag[i] != b'"' && tag[i] != b'\'' {
            i += 1;
        }
        let Some(&quote) = tag.get(i) else { break };
        i += 1;
        out.push((name, i));
        while i < tag.len() && tag[i] != quote {
            i += 1;
        }
        i += 1;
    }
    out
}

struct Frame {
    element: Element,
    preserve: bool,
    text: String,
    text_pos: Pos,
    /// How many entities were being expanded at the start tag.
    entities: usize,
}

fn flush_text(frame: &mut Frame) {
    if frame.text.is_empty() {
        return;
    }
    let text = std::mem::take(&mut frame.text);
    let keep = frame.preserve
        || frame.element.is_xsl("text")
        || !text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'));
    if keep {
        frame
            .element
            .children
            .push(Node::Text(text, frame.text_pos));
    }
}

fn qname(n: &urdr_xml_parse::QName) -> XName {
    XName {
        uri: n.uri.clone().unwrap_or_default(),
        local: n.local.clone(),
        prefix: n.prefix.clone(),
    }
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The line and column, from 1, of byte `at` of `text`; the column
/// counts characters.
fn line_column(text: &[u8], at: usize) -> (u32, u32) {
    let before = &text[..at.min(text.len())];
    let line = before.iter().filter(|b| **b == b'\n').count() + 1;
    let start = before
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |n| n + 1);
    let column = String::from_utf8_lossy(&before[start..]).chars().count() + 1;
    (
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(column).unwrap_or(u32::MAX),
    )
}

/// Reads one stylesheet module. `file` is its index in the source map;
/// `uri` is its base URI. With `xml11`, a module that declares
/// `version="1.1"` is read by the XML 1.1 rules.
///
/// # Errors
/// `XTSE0165` if the module is not well-formed XML: it then does not
/// contain a stylesheet module.
pub fn read_module(
    text: &[u8],
    file: u32,
    uri: &str,
    resolver: Option<&dyn urdr_xml_parse::EntityResolver>,
    xml11: bool,
) -> Result<Element> {
    let options = ParseOptions {
        base_uri: Some(uri),
        resolver,
        xml11,
        ..ParseOptions::default()
    };
    // The parser counts from after a byte order mark.
    let skip = if text.starts_with("\u{feff}".as_bytes()) {
        3
    } else {
        0
    };
    let not_xml = |e: &urdr_xml_parse::XmlError| {
        let at = usize::try_from(e.offset())
            .unwrap_or(usize::MAX)
            .saturating_add(skip);
        let (line, column) = line_column(text, at);
        XsltError::new(
            "XTSE0165",
            format!(
                "the stylesheet module {uri} is not well-formed XML: {}",
                e.message()
            ),
        )
        .at(Some(Location {
            uri: uri.to_owned(),
            line,
            column,
        }))
    };
    let mut parser = Parser::from_bytes(text, options).map_err(|e| not_xml(&e))?;
    // A byte order mark is not counted in parser positions.
    let bom = if text.starts_with("\u{feff}".as_bytes()) {
        3
    } else {
        0
    };
    let xml_ns = Arc::new(vec![("xml".to_owned(), XML_NS.to_owned())]);
    let mut stack: Vec<Frame> = Vec::new();
    let mut root: Option<Element> = None;
    // The entities being expanded, each with the location it was loaded
    // from when it is external: the base URI of the elements in it.
    let mut entities: Vec<Option<String>> = Vec::new();
    while let Some(event) = parser.next_event().map_err(|e| not_xml(&e))? {
        let here = Pos {
            file,
            offset: to_u32(usize::try_from(parser.position()).unwrap_or(0) + bom),
        };
        match event {
            Event::StartElement(s) => {
                if let Some(top) = stack.last_mut() {
                    flush_text(top);
                }
                let end = (here.offset as usize).min(text.len());
                let start = text[..end].iter().rposition(|b| *b == b'<').unwrap_or(0);
                let offsets = attribute_offsets(&text[start..end]);
                let (parent_ns, parent_base, parent_preserve) = match stack.last() {
                    Some(f) => (
                        Arc::clone(&f.element.namespaces),
                        f.element.base_uri.clone(),
                        f.preserve,
                    ),
                    None => (Arc::clone(&xml_ns), uri.to_owned(), false),
                };
                // An element written in an external entity its parent is
                // not in takes the entity's location as its base URI.
                let outer = stack.last().map_or(0, |f| f.entities);
                let parent_base = entities
                    .get(outer..)
                    .and_then(|inner| inner.iter().rev().flatten().next())
                    .cloned()
                    .unwrap_or(parent_base);
                let declared: Vec<(String, String)> = s
                    .namespaces
                    .iter()
                    .map(|d| (d.prefix.clone().unwrap_or_default(), d.uri.clone()))
                    .collect();
                let namespaces = if declared.is_empty() {
                    parent_ns
                } else {
                    let mut ns: Vec<(String, String)> = parent_ns
                        .iter()
                        .filter(|(p, _)| !declared.iter().any(|(d, _)| d == p))
                        .cloned()
                        .collect();
                    // An XML 1.1 undeclaration (`xmlns:p=""`) takes the
                    // prefix out of scope; an empty default namespace
                    // stays, as the record that it is undeclared.
                    ns.extend(
                        declared
                            .iter()
                            .filter(|(p, u)| p.is_empty() || !u.is_empty())
                            .cloned(),
                    );
                    Arc::new(ns)
                };
                let mut attrs = Vec::new();
                let mut preserve = parent_preserve;
                let mut base_uri = parent_base;
                for a in &s.attributes {
                    let name = qname(&a.name);
                    let lexical = a.name.lexical();
                    let offset = offsets
                        .iter()
                        .find(|(n, _)| *n == lexical)
                        .map_or(start, |(_, o)| start + o);
                    if name.is(XML_NS, "space") {
                        preserve = a.value == "preserve";
                    }
                    if name.is(XML_NS, "base") {
                        base_uri = urdr_xml_parse::uri::resolve_reference(&a.value, &base_uri)
                            .unwrap_or_else(|| a.value.clone());
                    }
                    attrs.push(Attr {
                        name,
                        value: a.value.clone(),
                        pos: Pos {
                            file,
                            offset: to_u32(offset),
                        },
                    });
                }
                stack.push(Frame {
                    element: Element {
                        name: qname(&s.name),
                        attrs,
                        declared,
                        namespaces,
                        children: Vec::new(),
                        pos: Pos {
                            file,
                            offset: to_u32(start),
                        },
                        base_uri,
                    },
                    preserve,
                    text: String::new(),
                    text_pos: here,
                    entities: entities.len(),
                });
            }
            Event::EndElement(_) => {
                let Some(mut frame) = stack.pop() else {
                    continue;
                };
                flush_text(&mut frame);
                match stack.last_mut() {
                    Some(parent) => {
                        parent.element.children.push(Node::Element(frame.element));
                        parent.text_pos = here;
                    }
                    None => root = Some(frame.element),
                }
            }
            Event::Text(t) | Event::CData(t) => {
                if let Some(top) = stack.last_mut() {
                    if top.text.is_empty() {
                        top.text_pos = here;
                    }
                    top.text.push_str(&t);
                }
            }
            Event::Comment(_) | Event::ProcessingInstruction { .. } => {
                // Comments and processing instructions are not part of the
                // stylesheet; text on either side joins up.
            }
            Event::StartEntity(_) => entities.push(parser.entity_location().map(str::to_owned)),
            Event::EndEntity(_) => {
                entities.pop();
            }
            Event::XmlDeclaration { .. } | Event::Doctype { .. } => {}
            Event::SkippedEntity(name) => {
                return Err(XsltError::new(
                    "XTSE0165",
                    format!(
                        "the stylesheet module {uri} refers to an entity that cannot be read: &{name};"
                    ),
                ));
            }
        }
    }
    root.ok_or_else(|| XsltError::new("XTSE0165", format!("{uri} has no root element")))
}

/// The stylesheet embedded in a document: the element
/// below `root`, or `root` itself, whose `xml:id`, or `id` on an
/// `xsl:stylesheet`, `xsl:transform` or `xsl:package`, is `id`. It keeps
/// the namespaces its ancestors declare; their attributes have no effect.
#[must_use]
pub fn embedded(root: Element, id: &str) -> Option<Element> {
    let own = root.name.uri == XSLT_NS
        && matches!(
            root.name.local.as_str(),
            "stylesheet" | "transform" | "package"
        )
        && root.value("id").is_some_and(|v| v.trim() == id);
    let xml_id = root
        .attrs
        .iter()
        .any(|a| a.name.is(XML_NS, "id") && a.value.trim() == id);
    if own || xml_id {
        return Some(root);
    }
    root.children.into_iter().find_map(|n| match n {
        Node::Element(e) => embedded(e, id),
        Node::Text(..) => None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    fn read(text: &str) -> Element {
        read_module(text.as_bytes(), 0, "file:///s.xsl", None, false).unwrap()
    }

    #[test]
    fn strips_whitespace_and_comments() {
        let e = read(
            "<xsl:stylesheet xmlns:xsl='http://www.w3.org/1999/XSL/Transform' version='3.0'>\n  <!-- c -->\n  <xsl:template>a<!--x-->b <xsl:text> </xsl:text></xsl:template>\n</xsl:stylesheet>",
        );
        assert_eq!(e.children.len(), 1);
        let Node::Element(t) = &e.children[0] else {
            panic!()
        };
        assert_eq!(t.children.len(), 2);
        assert!(matches!(&t.children[0], Node::Text(s, _) if s == "ab "));
        let Node::Element(text) = &t.children[1] else {
            panic!()
        };
        assert!(matches!(&text.children[0], Node::Text(s, _) if s == " "));
    }

    #[test]
    fn keeps_whitespace_under_xml_space_preserve() {
        let e = read("<a xml:space='preserve'><b> </b><c xml:space='default'> </c></a>");
        let b = e.elements().next().unwrap();
        assert_eq!(b.children.len(), 1);
        let c = e.elements().nth(1).unwrap();
        assert!(c.children.is_empty());
    }

    #[test]
    fn positions_point_at_tags_and_values() {
        let src = "<a>\n  <b x='1'\n     y=\"&lt;2\"/></a>";
        let e = read(src);
        let b = e.elements().next().unwrap();
        assert_eq!(&src[b.pos.offset as usize..][..2], "<b");
        let y = b.attr("y").unwrap();
        assert_eq!(y.value, "<2");
        assert_eq!(&src[y.pos.offset as usize..][..5], "&lt;2");
        let mut map = SourceMap::default();
        map.add("file:///s.xsl", Arc::from(src.as_bytes()));
        let l = map.location(y.pos);
        assert_eq!((l.line, l.column), (3, 9));
    }

    #[test]
    fn locations_are_lines_and_columns() {
        // Every offset of a text, also those past its end, has the line
        // and column counted from the start of the text.
        let src = "<a>\n\n  <b>\u{17e}lu\u{165}</b>\r\n\n</a>\n";
        let mut map = SourceMap::default();
        let other = map.add("file:///o.xsl", Arc::from(&b"one line"[..]));
        let file = map.add("file:///s.xsl", Arc::from(src.as_bytes()));
        for offset in 0..=src.len() + 2 {
            let before = &src.as_bytes()[..offset.min(src.len())];
            let line = before.iter().filter(|b| **b == b'\n').count() + 1;
            let start = before
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |i| i + 1);
            let column = String::from_utf8_lossy(&before[start..]).chars().count() + 1;
            let pos = Pos {
                file,
                offset: u32::try_from(offset).unwrap(),
            };
            // Asked twice: the second answer comes from the lines found
            // for the first.
            for _ in 0..2 {
                let l = map.location(pos);
                assert_eq!(
                    (l.uri.as_str(), l.line as usize, l.column as usize),
                    ("file:///s.xsl", line, column),
                    "offset {offset}"
                );
            }
        }
        let l = map.location(Pos {
            file: other,
            offset: 4,
        });
        assert_eq!((l.uri.as_str(), l.line, l.column), ("file:///o.xsl", 1, 5));
        // A copy of the map answers as the map does.
        let l = map.clone().location(Pos { file, offset: 8 });
        assert_eq!((l.line, l.column), (3, 4));
        // A module the map does not have.
        assert_eq!(
            map.location(Pos { file: 9, offset: 0 }),
            Location::default()
        );
    }

    #[test]
    fn namespaces_in_scope() {
        let e = read("<a xmlns='u1' xmlns:p='u2'><b xmlns:p='u3'/></a>");
        let b = e.elements().next().unwrap();
        assert_eq!(b.namespace("p"), Some("u3"));
        assert_eq!(b.namespace(""), Some("u1"));
        assert_eq!(b.namespace("xml"), Some(XML_NS));
        assert_eq!(b.name.uri, "u1");
    }

    #[test]
    fn an_xml_1_1_undeclaration_takes_a_prefix_out_of_scope() {
        let src = b"<?xml version='1.1'?><a xmlns:p='u'><b xmlns:p=''/></a>";
        let e = read_module(src, 0, "file:///s.xsl", None, true).unwrap();
        let b = e.elements().next().unwrap();
        assert_eq!(b.namespace("p"), None);
        assert!(b.namespaces.iter().all(|(p, _)| p != "p"));
        // Read as XML 1.0, the undeclaration is not well-formed.
        let e = read_module(src, 0, "file:///s.xsl", None, false).unwrap_err();
        assert_eq!(e.code(), "XTSE0165");
    }

    #[test]
    fn finds_an_embedded_stylesheet_by_its_id() {
        let e = read(
            "<doc xmlns:x='u' x:a='1'><head><xsl:stylesheet id='s' version='3.0' \
             xmlns:xsl='http://www.w3.org/1999/XSL/Transform'/></head></doc>",
        );
        let s = embedded(e.clone(), "s").unwrap();
        assert!(s.is_xsl("stylesheet"));
        assert_eq!(s.namespace("x"), Some("u"));
        assert!(embedded(e, "t").is_none());
    }

    #[test]
    fn not_well_formed() {
        let e = read_module(b"<a><b></a>", 0, "file:///s.xsl", None, false).unwrap_err();
        assert_eq!(e.code(), "XTSE0165");
    }
}
