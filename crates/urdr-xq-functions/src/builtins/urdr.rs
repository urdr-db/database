//! Urdr's own functions in `urn:urdr`: the unparsed entities a
//! document's DTD declares, which XSLT's `fn:unparsed-entity-uri` and
//! `fn:unparsed-entity-public-id` run on (decision
//! `unparsed-entity-functions`), `urdr:analyze-string`, which
//! `xsl:analyze-string` runs on (decision `analyze-string-zero-length`),
//! `urdr:unescaped-text`, which `disable-output-escaping` runs on
//! (decision `disable-output-escaping`), and `urdr:attributes-first`,
//! XSLT's rules for the attributes in the content of an element,
//! `urdr:in-scope-namespaces`, the namespace nodes `xsl:copy` gives the
//! copy of an element, `urdr:xml-starts`, which XSLT's
//! `fn:stream-available` runs on, and `urdr:simple-content`, the string
//! XSLT makes of the content of an attribute or text node.
//! `urdr:format-numbers`, which `xsl:number` writes its numbers with, is
//! in [`super::xsl_number`], and `urdr:group-by` and `urdr:group-adjacent`,
//! which find the groups of `xsl:for-each-group`, in [`super::grouping`].

use urdr_xdm::{AtomicValue, Item, NodeKind, Sequence, XdmError, XdmResult};
use urdr_xml_parse::TreeBuilder;

use super::{
    Context, atomic_string, atomize_item, opt_string, required_string, string, type_error,
};

pub(super) fn call(
    local: &str,
    args: &[Sequence],
    cx: &dyn Context,
) -> Option<XdmResult<Sequence>> {
    if local == "analyze-string" {
        return Some(super::analyze::analyze_string_zero_length(args));
    }
    if local == "unescaped-text" {
        return Some(unescaped_text(&args[0]));
    }
    if local == "attributes-first" {
        return Some(attributes_first(&args[0]));
    }
    if local == "in-scope-namespaces" {
        return Some(in_scope_namespaces(&args[0]));
    }
    if local == "xml-starts" {
        return Some(xml_starts(&args[0]));
    }
    if local == "format-numbers" {
        return Some(super::xsl_number::format_numbers(args));
    }
    if local == "simple-content" {
        return Some(simple_content(args));
    }
    if local == "group-by" || local == "group-adjacent" {
        return Some(super::grouping::call(local, args, cx));
    }
    let uri = match local {
        "unparsed-entity-uri" => true,
        "unparsed-entity-public-id" => false,
        _ => return None,
    };
    Some(unparsed_entity(uri, args))
}

/// `urdr:unparsed-entity-uri($name, $node)` and
/// `urdr:unparsed-entity-public-id($name, $node)`: the absolute system
/// identifier or the public identifier of the unparsed entity `$name` of
/// the document `$node` is in, or a zero-length value when there is no
/// such entity, no public identifier, or the tree's root is not a
/// document node.
fn unparsed_entity(uri: bool, args: &[Sequence]) -> XdmResult<Sequence> {
    let name = required_string(&args[0])?;
    let node = match (args[1].get(0), args[1].len()) {
        (Some(Item::Node(n)), 1) => n.root(),
        _ => return Err(type_error("expected one node")),
    };
    let entity = if node.kind() == NodeKind::Document {
        node.unparsed_entity(&name)
    } else {
        None
    };
    Ok(match (uri, entity) {
        (true, Some((system, _))) => Sequence::one(AtomicValue::any_uri(system)),
        (true, None) => Sequence::one(AtomicValue::any_uri("")),
        (false, Some((_, Some(public)))) => string(public),
        (false, _) => string(""),
    })
}

/// `urdr:xml-starts($text as xs:string?) as xs:boolean`: whether `$text`
/// is well-formed XML as far as the start tag of its outermost element,
/// which is as far as XSLT's `fn:stream-available` looks (XSLT 3.0,
/// section 18.1.3). What follows that tag is not read. False for the
/// empty sequence.
fn xml_starts(arg: &Sequence) -> XdmResult<Sequence> {
    let Some(text) = opt_string(arg)? else {
        return Ok(super::boolean(false));
    };
    let Ok(mut parser) = urdr_xml_parse::Parser::from_bytes(
        text.as_bytes(),
        urdr_xml_parse::ParseOptions::default(),
    ) else {
        return Ok(super::boolean(false));
    };
    loop {
        match parser.next_event() {
            Ok(Some(urdr_xml_parse::Event::StartElement(_))) => return Ok(super::boolean(true)),
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => return Ok(super::boolean(false)),
        }
    }
}

/// `urdr:unescaped-text($text as xs:string?) as text()?`: a text node
/// marked to be serialized without escaping, or the empty sequence for
/// the empty sequence.
fn unescaped_text(arg: &Sequence) -> XdmResult<Sequence> {
    let Some(text) = opt_string(arg)? else {
        return Ok(Sequence::empty());
    };
    let error = |e: &urdr_xml_parse::XmlError| XdmError::new("FOER0000", e.to_string());
    let mut tree = TreeBuilder::fragment();
    tree.text_root_unescaped(&text).map_err(|e| error(&e))?;
    let tree = tree.finish().map_err(|e| error(&e))?;
    Ok(Sequence::one(Item::Node(tree.root_handle())))
}

/// `urdr:attributes-first($content as item()*) as item()*`: the content
/// of an element under XSLT's rules for attributes (XSLT 3.0, section
/// 11.1.3). Of the attributes among the leading attribute and namespace
/// nodes, one replaces an earlier one of the same name; an attribute
/// after any other item is `XTDE0410`. Everything else is returned as it
/// is, in its order.
fn attributes_first(content: &Sequence) -> XdmResult<Sequence> {
    let kind = |i: &Item| match i {
        Item::Node(n) => Some(n.kind()),
        _ => None,
    };
    let attribute = |i: &Item| kind(i) == Some(NodeKind::Attribute);
    let items = content.as_slice();
    let lead = items
        .iter()
        .position(|i| !matches!(kind(i), Some(NodeKind::Attribute | NodeKind::Namespace)))
        .unwrap_or(items.len());
    if items[lead..].iter().any(attribute) {
        return Err(XdmError::new(
            "XTDE0410",
            "an attribute is added to an element after its other content",
        ));
    }
    // Whether a later attribute of the leading ones has the name of the
    // one at `p`.
    let replaced = |p: usize| {
        let Item::Node(a) = &items[p] else {
            return false;
        };
        attribute(&items[p])
            && items[p + 1..lead]
                .iter()
                .any(|i| matches!(i, Item::Node(b) if attribute(i) && b.name() == a.name()))
    };
    if !(0..lead).any(replaced) {
        return Ok(content.clone());
    }
    Ok(items
        .iter()
        .enumerate()
        .filter(|(p, _)| *p >= lead || !replaced(*p))
        .map(|(_, i)| i.clone())
        .collect::<Vec<_>>()
        .into())
}

/// `urdr:simple-content($items as item()*, $separator as xs:string) as
/// xs:string`: the string the items make as the content of an attribute,
/// text node, comment or processing instruction (XSLT 3.0, section
/// 5.7.2). Text nodes with no characters are dropped, and text nodes that
/// then follow one another count as one; every other item is atomized.
/// The strings of the values are joined with `$separator` between them.
///
/// # Errors
/// `FOTY0013` for a function item or map among the items, `FOTY0012` for
/// an element whose type has no typed value.
fn simple_content(args: &[Sequence]) -> XdmResult<Sequence> {
    let separator = required_string(&args[1])?;
    let mut out = String::new();
    // Whether anything is written yet, and whether what was written last
    // is text nodes, which the next text node continues.
    let (mut any, mut text) = (false, false);
    let mut atoms = Vec::new();
    for item in args[0].iter() {
        if let Item::Node(n) = item
            && n.kind() == NodeKind::Text
        {
            let value = n.string_value();
            if value.is_empty() {
                continue;
            }
            if !text && any {
                out.push_str(&separator);
            }
            (any, text) = (true, true);
            out.push_str(&value);
            continue;
        }
        text = false;
        atoms.clear();
        atomize_item(item, &mut atoms)?;
        for a in &atoms {
            if any {
                out.push_str(&separator);
            }
            any = true;
            out.push_str(&atomic_string(a));
        }
    }
    Ok(string(out))
}

/// `urdr:in-scope-namespaces($element as element()) as namespace-node()*`:
/// a namespace node for each in-scope namespace of the element other
/// than `xml`, in the order the tree lists them, so that a copy of the
/// element declares its namespaces as the original does.
fn in_scope_namespaces(arg: &Sequence) -> XdmResult<Sequence> {
    match (arg.get(0), arg.len()) {
        (Some(Item::Node(n)), 1) if n.kind() == NodeKind::Element => Ok(n
            .declared_namespace_nodes()
            .into_iter()
            .map(Item::Node)
            .collect::<Vec<_>>()
            .into()),
        _ => Err(type_error("expected an element")),
    }
}
