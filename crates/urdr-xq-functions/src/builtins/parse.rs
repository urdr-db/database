//! `fn:parse-xml` and `fn:parse-xml-fragment` (Functions and Operators
//! 3.1, sections 14.6.1 and 14.6.2): XML text in a string, parsed into a
//! new document node.
//!
//! External entities and the external DTD subset of the text are read
//! through the host as `fn:unparsed-text` reads resources
//! ([`Context::resource_bytes`]), so a string cannot make the server read
//! files or fetch URLs a query could not. When one cannot be read, the text
//! is parsed without them, as a non-validating parser may. The static base
//! URI becomes the document's base URI; the document has no document URI.

use urdr_xdm::{Item, Sequence, XdmError, XdmResult};
use urdr_xml_parse::{
    EntityResolver, ErrorKind, Event, ParseOptions, Parser, TreeBuilder, XmlError, parse_to_events,
};

use super::{Context, string_or_empty};

pub(super) fn call(
    local: &str,
    args: &[Sequence],
    cx: &dyn Context,
) -> Option<XdmResult<Sequence>> {
    Some(match local {
        "parse-xml" => parse(args, cx, false),
        "parse-xml-fragment" => parse(args, cx, true),
        _ => return None,
    })
}

fn parse(args: &[Sequence], cx: &dyn Context, fragment: bool) -> XdmResult<Sequence> {
    if args[0].is_empty() {
        return Ok(Sequence::empty());
    }
    let text = string_or_empty(&args[0])?;
    let base = cx.static_base_uri();
    let options = ParseOptions {
        xml11: cx.xml11(),
        // The base for the unparsed entities' system identifiers.
        base_uri: base.as_deref(),
        ..ParseOptions::default()
    };
    let mut entities = Vec::new();
    let events = if fragment {
        fragment_events(&text)?
    } else {
        let resolver = Resources(cx);
        let with = ParseOptions {
            resolver: Some(&resolver),
            ..options
        };
        match document_events(&text, with) {
            Err(e) if e.kind() == ErrorKind::External => document_events(&text, options),
            r => r,
        }
        .map(|(events, unparsed)| {
            entities = unparsed;
            events
        })
        .map_err(|e| not_xml(&e))?
    };
    // A fragment's document node keeps text at its top level, which a
    // whole document's does not have.
    let mut builder = if fragment {
        let mut b = TreeBuilder::fragment().with_base_uri(base.as_deref());
        b.start_document().map_err(|e| not_xml(&e))?;
        b
    } else {
        TreeBuilder::new().with_base_uri(base.as_deref())
    };
    for e in events {
        builder.event(e).map_err(|e| not_xml(&e))?;
    }
    if fragment {
        builder.end().map_err(|e| not_xml(&e))?;
    }
    builder.unparsed_entities(entities);
    let tree = builder.finish().map_err(|e| not_xml(&e))?;
    Ok(Sequence::one(Item::Node(tree.root_handle())))
}

type Parsed = (Vec<Event>, Vec<urdr_xml_parse::doctype::UnparsedEntity>);

/// The events of a whole document, and its unparsed entities.
fn document_events(text: &str, options: ParseOptions<'_>) -> Result<Parsed, XmlError> {
    let mut parser = Parser::from_bytes(text.as_bytes(), options)?;
    let mut events = Vec::new();
    while let Some(e) = parser.next_event()? {
        events.push(e);
    }
    Ok((events, parser.unparsed_entities()))
}

/// Reads external entities through the host.
struct Resources<'c>(&'c dyn Context);

impl EntityResolver for Resources<'_> {
    fn resolve(
        &self,
        _public_id: Option<&str>,
        system_id: &str,
        base: Option<&str>,
    ) -> std::io::Result<(Box<dyn std::io::Read>, String)> {
        let missing = |why: String| std::io::Error::new(std::io::ErrorKind::NotFound, why);
        let uri = match base {
            Some(base) => {
                super::resolve_uri(system_id, base).map_err(|e| missing(e.message().to_owned()))?
            }
            None => system_id.to_owned(),
        };
        let bytes = self
            .0
            .resource_bytes(&uri)
            .ok_or_else(|| missing(format!("there is no resource '{uri}'")))?;
        Ok((Box::new(std::io::Cursor::new(bytes)), uri))
    }
}

/// The local name of the element that wraps a fragment while it is
/// parsed. It is never part of the result.
const WRAPPER: &str = "urdr-fragment";

/// Parses `text` as an external general parsed entity: an optional text
/// declaration, then content (any number of elements, text, comments and
/// processing instructions). Returns the content's events.
fn fragment_events(text: &str) -> XdmResult<Vec<Event>> {
    let content = strip_text_declaration(text)?;
    let wrapped = format!("<{WRAPPER}>{content}</{WRAPPER}>");
    let events =
        parse_to_events(wrapped.as_bytes(), ParseOptions::default()).map_err(|e| not_xml(&e))?;
    // Drop the wrapper: its start tag is the first element, its end tag
    // the last. Anything before or after it would have been a parse error.
    let mut depth = 0usize;
    let mut out = Vec::with_capacity(events.len());
    for e in events {
        match &e {
            Event::StartElement(_) => {
                depth += 1;
                if depth == 1 {
                    continue;
                }
            }
            Event::EndElement(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    continue;
                }
            }
            _ if depth == 0 => continue,
            _ => {}
        }
        out.push(e);
    }
    Ok(out)
}

/// `text` without its text declaration (`<?xml version="1.0"
/// encoding="utf-8"?>`), which needs an encoding and must not say
/// `standalone`.
fn strip_text_declaration(text: &str) -> XdmResult<&str> {
    let Some(rest) = text.strip_prefix("<?xml") else {
        return Ok(text);
    };
    if !rest.starts_with([' ', '\t', '\r', '\n']) {
        return Ok(text);
    }
    let Some(end) = rest.find("?>") else {
        return Err(fodc0006("the text declaration is not closed"));
    };
    let decl = &rest[..end];
    if !decl.contains("encoding") {
        return Err(fodc0006("a text declaration needs an encoding"));
    }
    if decl.contains("standalone") {
        return Err(fodc0006("a text declaration cannot say standalone"));
    }
    Ok(&rest[end + 2..])
}

fn not_xml(e: &urdr_xml_parse::XmlError) -> XdmError {
    fodc0006(&e.to_string())
}

fn fodc0006(why: &str) -> XdmError {
    XdmError::new(
        "FODC0006",
        format!("the string is not well-formed XML: {why}"),
    )
}
