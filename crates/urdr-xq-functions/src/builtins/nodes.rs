//! Functions on nodes (Functions and Operators 3.1, section 13).

use urdr_xdm::{AtomicValue, Item, NodeHandle, NodeKind, Sequence, XdmResult};

use super::{boolean, opt, string, type_error};

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    let node = match opt_node(&args[0]) {
        Ok(n) => n,
        Err(e) => {
            return matches!(
                local,
                "name" | "local-name" | "namespace-uri" | "node-name" | "root" | "has-children"
            )
            .then_some(Err(e));
        }
    };
    Some(Ok(match local {
        "name" => string(node.and_then(|n| n.name()).map_or_else(
            String::new,
            |q| match q.prefix() {
                Some(p) if !p.is_empty() => format!("{p}:{}", q.local_name()),
                _ => q.local_name().to_owned(),
            },
        )),
        "local-name" => string(
            node.and_then(|n| n.name())
                .map_or_else(String::new, |q| q.local_name().to_owned()),
        ),
        "namespace-uri" => Sequence::one(AtomicValue::any_uri(
            node.and_then(|n| n.name())
                .and_then(|q| q.namespace().map(str::to_owned))
                .unwrap_or_default(),
        )),
        "node-name" => opt(node.and_then(|n| match n.kind() {
            // A processing instruction's name is its target.
            NodeKind::Element
            | NodeKind::Attribute
            | NodeKind::ProcessingInstruction
            | NodeKind::Namespace => n.name().map(AtomicValue::qname),
            _ => None,
        })),
        "root" => node.map_or_else(Sequence::empty, |n| Sequence::one(Item::Node(n.root()))),
        "has-children" => boolean(node.is_some_and(|n| n.children().next().is_some())),
        _ => return None,
    }))
}

/// A `node()?` argument.
fn opt_node(arg: &Sequence) -> XdmResult<Option<NodeHandle>> {
    match (arg.get(0), arg.len()) {
        (None, _) => Ok(None),
        (Some(Item::Node(n)), 1) => Ok(Some(n.clone())),
        (Some(Item::Node(_)), _) => Err(type_error("expected at most one node")),
        _ => Err(type_error("expected a node")),
    }
}
