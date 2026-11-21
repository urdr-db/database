//! Functions on nodes (Functions and Operators 3.1, section 13).

use urdr_xdm::{AtomicValue, Item, NodeHandle, NodeKind, QName, Sequence, XdmError, XdmResult};

use super::{boolean, opt, string, type_error};

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    if local == "QName" && args.len() == 2 {
        return Some(qname(args));
    }
    if let Some(r) = qname_accessor(local, args) {
        return Some(r);
    }
    if let Some(r) = in_scope(local, args) {
        return Some(r);
    }
    let node = match opt_node(&args[0]) {
        Ok(n) => n,
        Err(e) => {
            return matches!(
                local,
                "name"
                    | "local-name"
                    | "namespace-uri"
                    | "node-name"
                    | "root"
                    | "has-children"
                    | "document-uri"
                    | "base-uri"
                    | "nilled"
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
        "document-uri" => opt(node
            .filter(|n| n.kind() == NodeKind::Document)
            .and_then(|n| {
                n.tree()
                    .document_uri(n.key())
                    .map(|u| AtomicValue::any_uri(u.to_string()))
            })),
        "base-uri" => opt(node.and_then(|n| {
            n.tree()
                .base_uri(n.key())
                .map(|u| AtomicValue::any_uri(u.to_string()))
        })),
        "nilled" => opt(node.and_then(|n| n.nilled()).map(AtomicValue::boolean)),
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

/// `fn:QName($uri, $lexical)`.
fn qname(args: &[Sequence]) -> XdmResult<Sequence> {
    let uri = super::string_or_empty(&args[0])?;
    let lexical = super::required_string(&args[1])?;
    let (prefix, local) = match lexical.split_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, &*lexical),
    };
    let invalid = || XdmError::new("FOCA0002", format!("'{lexical}' is not a valid QName"));
    if !urdr_xsd_types::facets::is_ncname(local)
        || prefix.is_some_and(|p| !urdr_xsd_types::facets::is_ncname(p))
    {
        return Err(invalid());
    }
    if uri.is_empty() && prefix.is_some() {
        return Err(XdmError::new(
            "FOCA0002",
            "a QName with a prefix needs a namespace URI",
        ));
    }
    let ns = (!uri.is_empty()).then_some(&*uri);
    Ok(Sequence::one(AtomicValue::qname(QName::new(
        ns, prefix, local,
    ))))
}

/// `fn:prefix-from-QName`, `fn:local-name-from-QName` and
/// `fn:namespace-uri-from-QName`.
fn qname_accessor(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    if !matches!(
        local,
        "prefix-from-QName" | "local-name-from-QName" | "namespace-uri-from-QName"
    ) || args.len() != 1
    {
        return None;
    }
    let q = match super::opt_atomic(&args[0]) {
        Ok(None) => return Some(Ok(Sequence::empty())),
        Ok(Some(a)) => match a.payload() {
            urdr_xdm::Payload::QName(q) => q.clone(),
            // An untyped value cannot become a QName: it has no namespaces
            // to resolve its prefix against.
            _ if a.type_annotation() == urdr_xdm::AtomicType::UntypedAtomic => {
                return Some(Err(XdmError::new(
                    "XPTY0117",
                    "an untyped value cannot be converted to an xs:QName",
                )));
            }
            _ => return Some(Err(type_error("expected an xs:QName"))),
        },
        Err(e) => return Some(Err(e)),
    };
    let ncname = |s: &str| {
        urdr_xsd_types::cast(
            &AtomicValue::string(s),
            urdr_xdm::AtomicType::NcName,
            &urdr_xsd_types::NoPrefixes,
        )
    };
    Some(match local {
        "prefix-from-QName" => match q.prefix().filter(|p| !p.is_empty()) {
            Some(p) => ncname(p).map(Sequence::one),
            None => Ok(Sequence::empty()),
        },
        "local-name-from-QName" => ncname(q.local_name()).map(Sequence::one),
        _ => Ok(Sequence::one(AtomicValue::any_uri(
            q.namespace().unwrap_or_default(),
        ))),
    })
}

/// `fn:in-scope-prefixes`, `fn:namespace-uri-for-prefix` and
/// `fn:resolve-QName`, which read an element's in-scope namespaces.
fn in_scope(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    let element_arg = match (local, args.len()) {
        ("in-scope-prefixes", 1) => 0,
        ("namespace-uri-for-prefix" | "resolve-QName", 2) => 1,
        _ => return None,
    };
    let element = match opt_node(&args[element_arg]) {
        Ok(Some(n)) if n.kind() == NodeKind::Element => n,
        Ok(_) => return Some(Err(type_error("expected an element"))),
        Err(e) => return Some(Err(e)),
    };
    let bindings = element.tree().in_scope_namespaces(element.key());
    let lookup = |prefix: &str| {
        bindings
            .iter()
            .find(|(p, _)| &**p == prefix)
            .map(|(_, u)| u.to_string())
    };
    Some(match local {
        "in-scope-prefixes" => Ok(bindings
            .iter()
            .map(|(p, _)| Item::Atomic(AtomicValue::string(p.as_ref())))
            .collect::<Vec<_>>()
            .into()),
        "namespace-uri-for-prefix" => super::string_or_empty(&args[0]).map(|p| {
            lookup(&p).map_or_else(Sequence::empty, |u| {
                Sequence::one(AtomicValue::any_uri(u.as_str()))
            })
        }),
        _ => (|| {
            let Some(lexical) = super::opt_string(&args[0])? else {
                return Ok(Sequence::empty());
            };
            let (prefix, name) = match lexical.split_once(':') {
                Some((p, l)) => (Some(p), l),
                None => (None, &*lexical),
            };
            if !urdr_xsd_types::facets::is_ncname(name)
                || prefix.is_some_and(|p| !urdr_xsd_types::facets::is_ncname(p))
            {
                return Err(XdmError::new(
                    "FOCA0002",
                    format!("'{lexical}' is not a valid QName"),
                ));
            }
            let uri = match prefix {
                Some(p) => Some(lookup(p).ok_or_else(|| {
                    XdmError::new("FONS0004", format!("the prefix '{p}' is not bound"))
                })?),
                None => lookup(""),
            };
            Ok(Sequence::one(AtomicValue::qname(QName::new(
                uri.as_deref(),
                prefix,
                name,
            ))))
        })(),
    })
}
