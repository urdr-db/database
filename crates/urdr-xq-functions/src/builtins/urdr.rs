//! Urdr's own functions on nodes, in `urn:urdr` (decision
//! `unparsed-entity-functions`): the unparsed entities a document's DTD declares,
//! which XSLT's `fn:unparsed-entity-uri` and `fn:unparsed-entity-public-id`
//! run on.

use urdr_xdm::{AtomicValue, Item, NodeKind, Sequence, XdmResult};

use super::{required_string, string, type_error};

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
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
