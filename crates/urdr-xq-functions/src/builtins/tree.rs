//! Functions that look at a node's place in its tree: `fn:innermost`,
//! `fn:outermost`, `fn:path`, `fn:generate-id`, `fn:lang`, and the
//! identifier functions `fn:id`, `fn:element-with-id` and `fn:idref`
//! (Functions and Operators 3.1, sections 13 and 14).
//!
//! An *ID* is an attribute value that names its element, like a primary
//! key: the DTD declares the attribute as type `ID`, or it is `xml:id`.
//! An *IDREF* attribute refers to such a name (`IDREFS`: to several,
//! separated by spaces). `fn:id('a1')` finds the element whose ID is `a1`;
//! `fn:idref('a1')` finds the attributes that refer to it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, NodeKind, Sequence, XML_NAMESPACE, XdmResult};

use super::{string, type_error};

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
        ("id" | "element-with-id", 2) => ids(&args[0], &args[1], local),
        ("idref", 2) => idrefs(&args[0], &args[1]),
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
    // A namespace node is identified by its element and prefix (the prefix
    // in hexadecimal UTF-8), as node identity is.
    if let Some((element, prefix)) = node.namespace_owner() {
        let hex: String = prefix.bytes().map(|b| format!("{b:02x}")).collect();
        return format!("{}x{hex}", generate_id(&element));
    }
    // The tree's part comes from where the tree was made when a query's
    // work is divided, so that it is the same at every run.
    format!(
        "{}n{}",
        urdr_xdm::place::tree_name(node.tree().as_ref()),
        node.key().0
    )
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

/// The NCName tokens of an `xs:string*` argument, each value split at
/// whitespace. Tokens that are not NCNames can match no ID.
fn tokens(arg: &Sequence) -> XdmResult<HashSet<String>> {
    let mut out = HashSet::new();
    for v in super::atomize(arg)? {
        for t in super::atomic_string(&v).split([' ', '\t', '\n', '\r']) {
            if urdr_xsd_types::facets::is_ncname(t) {
                out.insert(t.to_owned());
            }
        }
    }
    Ok(out)
}

/// The document node the target node belongs to (`FODC0001` if its tree
/// has none).
fn document_of(arg: &Sequence, f: &str) -> XdmResult<NodeHandle> {
    let node = match (arg.get(0), arg.len()) {
        (Some(Item::Node(n)), 1) => n.clone(),
        _ => return Err(type_error(format!("{f} expects one node"))),
    };
    let root = node.root();
    if root.kind() == NodeKind::Document {
        Ok(root)
    } else {
        Err(urdr_xdm::XdmError::new(
            "FODC0001",
            format!("{f} needs a node in a tree whose root is a document node"),
        ))
    }
}

/// Every element of the tree below `root`, in document order.
fn elements(root: &NodeHandle) -> Vec<NodeHandle> {
    let mut out = Vec::new();
    let mut stack: Vec<NodeHandle> = root.children().collect();
    stack.reverse();
    while let Some(n) = stack.pop() {
        if n.kind() != NodeKind::Element {
            continue;
        }
        let mut children: Vec<NodeHandle> = n.children().collect();
        children.reverse();
        stack.extend(children);
        out.push(n);
    }
    out
}

/// `fn:id` and `fn:element-with-id`: the elements whose ID is one of the
/// tokens; for an ID that several elements carry, the first. An ID
/// attribute identifies its element. An element that is itself an ID (a
/// validated element of type `xs:ID`) identifies itself for `fn:id` and
/// its parent for `fn:element-with-id`.
fn ids(arg: &Sequence, node: &Sequence, f: &str) -> XdmResult<Sequence> {
    let wanted = tokens(arg)?;
    let root = document_of(node, &format!("fn:{f}"))?;
    if wanted.is_empty() {
        return Ok(Sequence::empty());
    }
    // A tree that keeps a table of its IDs answers without the walk.
    let tree = root.tree();
    if root.key() == tree.root()
        && let Some(index) = tree.id_index()
    {
        let mut out: Vec<NodeHandle> = wanted
            .iter()
            .filter_map(|w| {
                if f == "id" {
                    index.id(w)
                } else {
                    index.element_with_id(w)
                }
            })
            .map(|k| NodeHandle::new(Arc::clone(tree), k))
            .collect();
        out.sort();
        out.dedup();
        return Ok(out.into_iter().map(Item::Node).collect::<Vec<_>>().into());
    }
    let trim = |v: String| v.trim_matches([' ', '\t', '\n', '\r']).to_owned();
    // The first element, in document order, that each wanted ID identifies.
    let mut first: HashMap<String, NodeHandle> = HashMap::new();
    let mut offer = |value: String, target: NodeHandle| {
        if wanted.contains(value.as_str()) {
            first
                .entry(value)
                .and_modify(|t| {
                    if target < *t {
                        *t = target.clone();
                    }
                })
                .or_insert(target);
        }
    };
    for e in elements(&root) {
        for a in e.attributes().filter(NodeHandle::is_id) {
            offer(trim(a.string_value()), e.clone());
        }
        if e.is_id() {
            let target = if f == "id" {
                Some(e.clone())
            } else {
                e.parent()
            };
            if let Some(t) = target.filter(|t| t.kind() == NodeKind::Element) {
                offer(trim(e.string_value()), t);
            }
        }
    }
    let mut out: Vec<NodeHandle> = first.into_values().collect();
    out.sort();
    out.dedup();
    Ok(out.into_iter().map(Item::Node).collect::<Vec<_>>().into())
}

/// `fn:idref`: the `IDREF` and `IDREFS` attributes and elements that
/// refer to one of the candidate IDs, in document order. Each string of
/// the argument is one candidate: unlike `fn:id`, `fn:idref` does not
/// split it at whitespace, so a string with a space in it refers to
/// nothing.
fn idrefs(arg: &Sequence, node: &Sequence) -> XdmResult<Sequence> {
    let wanted: HashSet<String> = super::atomize(arg)?
        .iter()
        .map(super::atomic_string)
        .filter(|t| urdr_xsd_types::facets::is_ncname(t))
        .collect();
    let root = document_of(node, "fn:idref")?;
    if wanted.is_empty() {
        return Ok(Sequence::empty());
    }
    let refers = |n: &NodeHandle| {
        n.is_idrefs()
            && n.string_value()
                .split([' ', '\t', '\n', '\r'])
                .any(|t| wanted.contains(t))
    };
    let mut out = Vec::new();
    for e in elements(&root) {
        if refers(&e) {
            out.push(Item::Node(e.clone()));
        }
        for a in e.attributes() {
            if refers(&a) {
                out.push(Item::Node(a));
            }
        }
    }
    Ok(out.into())
}
