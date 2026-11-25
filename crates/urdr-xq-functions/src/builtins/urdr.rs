//! Urdr's own functions in `urn:urdr`: the unparsed entities a
//! document's DTD declares, which XSLT's `fn:unparsed-entity-uri` and
//! `fn:unparsed-entity-public-id` run on (decision
//! `unparsed-entity-functions`), `urdr:analyze-string`, which
//! `xsl:analyze-string` runs on (decision `analyze-string-zero-length`),
//! and `urdr:unescaped-text`, which `disable-output-escaping` runs on
//! (decision `disable-output-escaping`).

use urdr_xdm::{AtomicValue, Item, NodeKind, Sequence, XdmError, XdmResult};
use urdr_xml_parse::TreeBuilder;

use super::{opt_string, required_string, string, type_error};

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    if local == "analyze-string" {
        return Some(super::analyze::analyze_string_zero_length(args));
    }
    if local == "unescaped-text" {
        return Some(unescaped_text(&args[0]));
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
