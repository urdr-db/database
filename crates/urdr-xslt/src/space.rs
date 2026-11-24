//! Whitespace stripping of source documents: `xsl:strip-space` and
//! `xsl:preserve-space` (XSLT 3.0 section 4.3).
//!
//! The rules apply while a source document is built, so stripped text
//! nodes never exist and node identity, document order and the document
//! URI stay as the parser made them.

use std::sync::Arc;

use urdr_xml_parse::tree::{Tree, TreeBuilder};
use urdr_xml_parse::{Event, ParseOptions, Parser, XmlError};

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
    /// declarations of `stylesheet`.
    #[must_use]
    pub fn of(stylesheet: &Stylesheet) -> Self {
        let mut rules = Vec::new();
        for d in &stylesheet.declarations {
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

fn whitespace(text: &str) -> bool {
    text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
}

/// Parses a source document, leaving out the whitespace text nodes that
/// `rules` strip. Whitespace inside an element with `xml:space="preserve"`
/// (or below one, up to an `xml:space="default"`) is kept.
///
/// # Errors
/// The first parse error.
pub fn parse_source(
    input: &[u8],
    options: ParseOptions<'_>,
    rules: &SpaceRules,
) -> Result<Arc<Tree>, XmlError> {
    let mut parser = Parser::new(input, options)?;
    let mut builder = TreeBuilder::new().with_document_uri(options.base_uri);
    // For each open element: whether whitespace in it is stripped, and
    // whether xml:space="preserve" is in force.
    let mut open: Vec<(bool, bool)> = Vec::new();
    // Character data since the last other event.
    let mut pending: Vec<Event> = Vec::new();
    let mut pending_text = String::new();
    let flush = |builder: &mut TreeBuilder,
                 pending: &mut Vec<Event>,
                 text: &mut String,
                 strip: bool|
     -> Result<(), XmlError> {
        if !(strip && whitespace(text)) {
            for e in pending.drain(..) {
                builder.event(e)?;
            }
        }
        pending.clear();
        text.clear();
        Ok(())
    };
    while let Some(e) = parser.next_event()? {
        match e {
            Event::Text(ref t) | Event::CData(ref t) => {
                pending_text.push_str(t);
                pending.push(e);
                continue;
            }
            _ => {}
        }
        let strip = open.last().is_some_and(|&(s, preserve)| s && !preserve);
        flush(&mut builder, &mut pending, &mut pending_text, strip)?;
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
                open.push((rules.strips(uri, &s.name.local), preserve));
            }
            Event::EndElement(_) => {
                open.pop();
            }
            _ => {}
        }
        builder.event(e)?;
    }
    flush(&mut builder, &mut pending, &mut pending_text, false)?;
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
    }
}
