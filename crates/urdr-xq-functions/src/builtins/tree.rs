//! Functions that look at a node's place in its tree: `fn:innermost`,
//! `fn:outermost`, `fn:path`, `fn:generate-id` and `fn:lang`
//! (Functions and Operators 3.1, sections 13 and 14).

use std::collections::HashSet;

use urdr_xdm::{Item, NodeHandle, NodeKind, Sequence, XdmResult};

use super::{string, type_error};

/// The namespace of `xml:lang`.
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    Some(match (local, args.len()) {
        ("innermost", 1) => nodes(&args[0]).map(|n| innermost(n).into()),
        ("outermost", 1) => nodes(&args[0]).map(|n| outermost(n).into()),
        ("path", 1) => opt_node(&args[0], "fn:path").map(|n| match n {
            Some(n) => string(path(&n)),
            None => Sequence::empty(),
        }),
        ("generate-id", 1) => opt_node(&args[0], "fn:generate-id")
            .map(|n| string(n.map_or_else(String::new, |n| generate_id(&n)))),
        ("lang", 2) => lang(args),
        _ => return None,
    })
}

/// A `node()*` argument, without duplicates, in document order.
fn nodes(arg: &Sequence) -> XdmResult<Vec<NodeHandle>> {
    let mut out = arg
        .iter()
        .map(|i| match i {
            Item::Node(n) => Ok(n.clone()),
            _ => Err(type_error("expected a sequence of nodes")),
        })
        .collect::<XdmResult<Vec<_>>>()?;
    out.sort();
    out.dedup();
    Ok(out)
}

/// A `node()?` argument.
fn opt_node(arg: &Sequence, f: &str) -> XdmResult<Option<NodeHandle>> {
    match (arg.get(0), arg.len()) {
        (None, _) => Ok(None),
        (Some(Item::Node(n)), 1) => Ok(Some(n.clone())),
        _ => Err(type_error(format!("{f} expects at most one node"))),
    }
}

fn ancestors(n: &NodeHandle) -> impl Iterator<Item = NodeHandle> {
    std::iter::successors(n.parent(), NodeHandle::parent)
}

/// The nodes that are not an ancestor of another node in the set.
fn innermost(nodes: Vec<NodeHandle>) -> Vec<Item> {
    let mut has_descendant = HashSet::new();
    for n in &nodes {
        for a in ancestors(n) {
            if !has_descendant.insert(a) {
                break;
            }
        }
    }
    nodes
        .into_iter()
        .filter(|n| !has_descendant.contains(n))
        .map(Item::Node)
        .collect()
}

/// The nodes that have no ancestor in the set.
fn outermost(nodes: Vec<NodeHandle>) -> Vec<Item> {
    let set: HashSet<NodeHandle> = nodes.iter().cloned().collect();
    nodes
        .into_iter()
        .filter(|n| !ancestors(n).any(|a| set.contains(&a)))
        .map(Item::Node)
        .collect()
}

/// `fn:path`: an XPath expression that selects `node` from the root of
/// its tree, with every name written as `Q{uri}local`.
fn path(node: &NodeHandle) -> String {
    let mut steps = Vec::new();
    let mut cur = node.clone();
    loop {
        if cur.kind() == NodeKind::Document {
            break;
        }
        let Some(parent) = cur.parent() else {
            steps.push("Q{http://www.w3.org/2005/xpath-functions}root()".to_owned());
            steps.reverse();
            return steps.join("/");
        };
        steps.push(step(&cur, &parent));
        cur = parent;
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

/// One step of `fn:path`, from `parent` to `node`.
fn step(node: &NodeHandle, parent: &NodeHandle) -> String {
    let name = node.name();
    let eqname = || {
        let q = name.clone().unwrap_or_else(|| urdr_xdm::QName::local(""));
        format!(
            "Q{{{}}}{}",
            q.namespace().unwrap_or_default(),
            q.local_name()
        )
    };
    // The 1-based position among the siblings that `same` accepts.
    let position = |same: &dyn Fn(&NodeHandle) -> bool| {
        parent
            .children()
            .take_while(|c| c != node)
            .filter(|c| same(c))
            .count()
            + 1
    };
    let kind = node.kind();
    match kind {
        NodeKind::Element => {
            let n = position(&|c| c.kind() == NodeKind::Element && c.name() == name);
            format!("{}[{n}]", eqname())
        }
        NodeKind::Attribute => match name.as_ref().and_then(|q| q.namespace()) {
            Some(_) => format!("@{}", eqname()),
            None => format!(
                "@{}",
                name.map(|q| q.local_name().to_owned()).unwrap_or_default()
            ),
        },
        NodeKind::Text => format!("text()[{}]", position(&|c| c.kind() == NodeKind::Text)),
        NodeKind::Comment => format!(
            "comment()[{}]",
            position(&|c| c.kind() == NodeKind::Comment)
        ),
        NodeKind::ProcessingInstruction => {
            let target = name
                .as_ref()
                .map(|q| q.local_name().to_owned())
                .unwrap_or_default();
            let n = position(&|c| c.kind() == NodeKind::ProcessingInstruction && c.name() == name);
            format!("processing-instruction({target})[{n}]")
        }
        NodeKind::Namespace => match name.map(|q| q.local_name().to_owned()) {
            Some(p) if !p.is_empty() => format!("namespace::{p}"),
            _ => "namespace::*[Q{http://www.w3.org/2005/xpath-functions}local-name()=\"\"]"
                .to_owned(),
        },
        NodeKind::Document => String::new(),
    }
}

/// `fn:generate-id`: a name that is the same for the same node and
/// different for different nodes, made of ASCII letters and digits.
fn generate_id(node: &NodeHandle) -> String {
    format!("d{}n{}", node.tree().tree_id().get(), node.key().0)
}

/// `fn:lang($testlang, $node)`: whether the language declared by the
/// nearest `xml:lang` on the node or an ancestor is `$testlang` or a
/// sublanguage of it, ignoring case.
fn lang(args: &[Sequence]) -> XdmResult<Sequence> {
    let test = super::string_or_empty(&args[0])?;
    let node = match (args[1].get(0), args[1].len()) {
        (Some(Item::Node(n)), 1) => n.clone(),
        _ => return Err(type_error("fn:lang expects one node")),
    };
    let declared = std::iter::once(node.clone())
        .chain(ancestors(&node))
        .filter(|n| n.kind() == NodeKind::Element)
        .find_map(|e| {
            e.attributes()
                .find(|a| {
                    a.name().is_some_and(|q| {
                        q.local_name() == "lang" && q.namespace() == Some(XML_NAMESPACE)
                    })
                })
                .map(|a| a.string_value())
        });
    let matches = declared.is_some_and(|d| {
        let (d, t) = (d.to_ascii_lowercase(), test.to_ascii_lowercase());
        d == t || d.strip_prefix(&t).is_some_and(|rest| rest.starts_with('-'))
    });
    Ok(super::boolean(matches))
}
