//! Pending update lists (XQUF 3.0, section 3.2).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_xdm::{NodeHandle, NodeKey, NodeKind, QName, SentNode, TreeId};

use crate::error::UpdateError;

/// A namespace binding, `(prefix, uri)`.
type Binding = (Arc<str>, Arc<str>);

/// Where `insert` puts nodes, relative to its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertPlace {
    /// Before the target, among its parent's children.
    Before,
    /// After the target.
    After,
    /// As the target's first children.
    AsFirst,
    /// Among the target's children; Urdr appends them.
    Into,
    /// As the target's last children.
    AsLast,
}

/// One update primitive (`upd:insertBefore`, `upd:delete` and so on).
///
/// The evaluator checks each primitive's operands as it makes it (target
/// kinds, `XUTY…` errors), copies inserted and replacing nodes, and turns
/// attribute nodes among inserted content into [`Primitive::InsertAttributes`].
#[derive(Debug, Clone)]
pub enum Primitive {
    /// Inserts copies of `content` (no attributes) at `place`.
    Insert {
        /// The target node.
        target: NodeHandle,
        /// Where, relative to the target.
        place: InsertPlace,
        /// The nodes to insert, in order.
        content: Vec<NodeHandle>,
    },
    /// Adds attributes to an element (`upd:insertAttributes`).
    InsertAttributes {
        /// The element.
        target: NodeHandle,
        /// The attribute nodes to copy onto it.
        attributes: Vec<NodeHandle>,
    },
    /// Removes a node and its subtree (`upd:delete`). A node with no
    /// parent is left as it is.
    Delete {
        /// The node.
        target: NodeHandle,
    },
    /// Replaces a node by copies of others (`upd:replaceNode`): attributes
    /// by attributes, other nodes by non-attributes.
    ReplaceNode {
        /// The node, which has a parent.
        target: NodeHandle,
        /// The replacement, possibly empty.
        replacement: Vec<NodeHandle>,
    },
    /// Sets the value of an attribute, text, comment or processing
    /// instruction (`upd:replaceValue`).
    ReplaceValue {
        /// The node.
        target: NodeHandle,
        /// The new value.
        value: String,
    },
    /// Replaces all children of an element by one text node, or by none
    /// for the empty string (`upd:replaceElementContent`).
    ReplaceElementContent {
        /// The element.
        target: NodeHandle,
        /// The text.
        text: String,
    },
    /// Renames an element, attribute or processing instruction
    /// (`upd:rename`).
    Rename {
        /// The node.
        target: NodeHandle,
        /// The new name.
        name: QName,
    },
    /// Stores a copy of a node under a URI once the updates are applied
    /// (`upd:put`). The host decides what the URI means.
    Put {
        /// The document or element node to store.
        node: NodeHandle,
        /// The absolute URI.
        uri: String,
    },
    /// Deletes the stored document `uri` once the updates are applied
    /// (`urdr:delete-document`). The host decides what the URI means.
    DeleteDocument {
        /// The document's URI.
        uri: String,
    },
    /// Moves the stored document `uri` to `to` once the updates are
    /// applied (`urdr:rename-document`). The host decides what the URIs
    /// mean.
    RenameDocument {
        /// The document's URI.
        uri: String,
        /// Its new URI.
        to: String,
    },
}

impl Primitive {
    /// The node the primitive changes; for `put`, the node it stores;
    /// `None` for the primitives that act on whole stored documents.
    #[must_use]
    pub fn target(&self) -> Option<&NodeHandle> {
        match self {
            Self::Insert { target, .. }
            | Self::InsertAttributes { target, .. }
            | Self::Delete { target }
            | Self::ReplaceNode { target, .. }
            | Self::ReplaceValue { target, .. }
            | Self::ReplaceElementContent { target, .. }
            | Self::Rename { target, .. } => Some(target),
            Self::Put { node, .. } => Some(node),
            Self::DeleteDocument { .. } | Self::RenameDocument { .. } => None,
        }
    }

    /// The node the primitive changes, for the primitives that change
    /// nodes: `None` for `fn:put` and the document primitives, which the
    /// host applies after the others.
    #[must_use]
    pub fn node_target(&self) -> Option<&NodeHandle> {
        match self {
            Self::Put { .. } | Self::DeleteDocument { .. } | Self::RenameDocument { .. } => None,
            _ => self.target(),
        }
    }
}

/// A pending update list: the primitives an updating expression produced,
/// in the order it produced them. Merging two lists (`upd:mergeUpdates`)
/// is appending one to the other; the conflicts merging must find are
/// found by [`PendingUpdates::check`].
#[derive(Debug, Clone, Default)]
pub struct PendingUpdates {
    primitives: Vec<Primitive>,
    /// Some primitive was made under `copy-namespaces …, no-inherit`.
    no_inherit: bool,
    /// How the changed trees are revalidated, under `declare revalidation
    /// strict` or `lax`.
    revalidation: Option<Revalidation>,
}

/// Revalidates the new version of a tree (`upd:revalidate`): gives the
/// validated tree, or the error that it is not valid.
pub type Revalidate = dyn Fn(&NodeHandle) -> Result<NodeHandle, UpdateError> + Send + Sync;

/// How [`apply`](crate::apply) revalidates the trees it changes, as the
/// evaluator sets it from `declare revalidation`.
#[derive(Clone)]
pub struct Revalidation {
    /// `strict` (`true`) or `lax`.
    pub strict: bool,
    /// Validates one tree in that mode.
    pub validate: Arc<Revalidate>,
}

impl std::fmt::Debug for Revalidation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Revalidation")
            .field("strict", &self.strict)
            .finish_non_exhaustive()
    }
}

/// The edits [`PendingUpdates::edits`] gathers for one node, in the order
/// `upd:applyUpdates` applies them: rename and value first, then
/// insertions, then replacement of the node or of its content, then
/// deletion.
#[derive(Debug, Clone, Default)]
pub struct NodeEdits {
    /// The new name.
    pub rename: Option<QName>,
    /// The new value of an attribute, text, comment or processing
    /// instruction.
    pub value: Option<String>,
    /// Nodes inserted before the node.
    pub before: Vec<NodeHandle>,
    /// Nodes inserted after the node.
    pub after: Vec<NodeHandle>,
    /// Nodes inserted as first children.
    pub first: Vec<NodeHandle>,
    /// Nodes inserted `into` the node: after its existing children, before
    /// those inserted `as last` (`upd:applyUpdates` inserts them first).
    pub into: Vec<NodeHandle>,
    /// Nodes inserted as last children.
    pub last: Vec<NodeHandle>,
    /// Attributes added to an element.
    pub attributes: Vec<NodeHandle>,
    /// What replaces the node; the node's own edits other than `before`
    /// and `after` then have no effect.
    pub replace: Option<Vec<NodeHandle>>,
    /// The text that replaces all children of an element (empty for none);
    /// children inserted into the element are replaced too.
    pub content: Option<String>,
    /// The node is removed (unless it is replaced).
    pub delete: bool,
}

/// The edits of one tree: its root and each target node's edits.
#[derive(Debug, Clone)]
pub struct TreeEdits {
    /// The root of the tree as it was.
    pub root: NodeHandle,
    /// Edits by target node.
    pub nodes: HashMap<NodeKey, NodeEdits>,
}

/// A pending update list in the form that crosses from one thread to
/// another (decision `values-per-thread`): its nodes as
/// [`urdr_xdm::SentNode`].
#[derive(Debug, Clone)]
pub struct SentUpdates {
    primitives: Vec<SentPrimitive>,
    no_inherit: bool,
    revalidation: Option<Revalidation>,
}

/// A [`Primitive`] with its nodes in the form that crosses threads.
#[derive(Debug, Clone)]
enum SentPrimitive {
    Insert(SentNode, InsertPlace, Vec<SentNode>),
    InsertAttributes(SentNode, Vec<SentNode>),
    Delete(SentNode),
    ReplaceNode(SentNode, Vec<SentNode>),
    ReplaceValue(SentNode, String),
    ReplaceElementContent(SentNode, String),
    Rename(SentNode, QName),
    Put(SentNode, String),
    DeleteDocument(String),
    RenameDocument(String, String),
}

fn sent(nodes: &[NodeHandle]) -> Vec<SentNode> {
    nodes.iter().map(NodeHandle::to_sent).collect()
}

fn local(nodes: &[SentNode]) -> Vec<NodeHandle> {
    nodes.iter().map(SentNode::to_local).collect()
}

impl Primitive {
    fn to_sent(&self) -> SentPrimitive {
        match self {
            Self::Insert {
                target,
                place,
                content,
            } => SentPrimitive::Insert(target.to_sent(), *place, sent(content)),
            Self::InsertAttributes { target, attributes } => {
                SentPrimitive::InsertAttributes(target.to_sent(), sent(attributes))
            }
            Self::Delete { target } => SentPrimitive::Delete(target.to_sent()),
            Self::ReplaceNode {
                target,
                replacement,
            } => SentPrimitive::ReplaceNode(target.to_sent(), sent(replacement)),
            Self::ReplaceValue { target, value } => {
                SentPrimitive::ReplaceValue(target.to_sent(), value.clone())
            }
            Self::ReplaceElementContent { target, text } => {
                SentPrimitive::ReplaceElementContent(target.to_sent(), text.clone())
            }
            Self::Rename { target, name } => SentPrimitive::Rename(target.to_sent(), name.clone()),
            Self::Put { node, uri } => SentPrimitive::Put(node.to_sent(), uri.clone()),
            Self::DeleteDocument { uri } => SentPrimitive::DeleteDocument(uri.clone()),
            Self::RenameDocument { uri, to } => {
                SentPrimitive::RenameDocument(uri.clone(), to.clone())
            }
        }
    }
}

impl SentPrimitive {
    fn to_local(&self) -> Primitive {
        match self {
            Self::Insert(target, place, content) => Primitive::Insert {
                target: target.to_local(),
                place: *place,
                content: local(content),
            },
            Self::InsertAttributes(target, attributes) => Primitive::InsertAttributes {
                target: target.to_local(),
                attributes: local(attributes),
            },
            Self::Delete(target) => Primitive::Delete {
                target: target.to_local(),
            },
            Self::ReplaceNode(target, replacement) => Primitive::ReplaceNode {
                target: target.to_local(),
                replacement: local(replacement),
            },
            Self::ReplaceValue(target, value) => Primitive::ReplaceValue {
                target: target.to_local(),
                value: value.clone(),
            },
            Self::ReplaceElementContent(target, text) => Primitive::ReplaceElementContent {
                target: target.to_local(),
                text: text.clone(),
            },
            Self::Rename(target, name) => Primitive::Rename {
                target: target.to_local(),
                name: name.clone(),
            },
            Self::Put(node, uri) => Primitive::Put {
                node: node.to_local(),
                uri: uri.clone(),
            },
            Self::DeleteDocument(uri) => Primitive::DeleteDocument { uri: uri.clone() },
            Self::RenameDocument(uri, to) => Primitive::RenameDocument {
                uri: uri.clone(),
                to: to.clone(),
            },
        }
    }
}

impl SentUpdates {
    /// The list, for the thread that calls this: the same primitives in
    /// the same order.
    #[must_use]
    pub fn to_local(&self) -> PendingUpdates {
        PendingUpdates {
            primitives: self
                .primitives
                .iter()
                .map(SentPrimitive::to_local)
                .collect(),
            no_inherit: self.no_inherit,
            revalidation: self.revalidation.clone(),
        }
    }
}

impl PendingUpdates {
    /// The list in the form that crosses threads.
    #[must_use]
    pub fn to_sent(&self) -> SentUpdates {
        SentUpdates {
            primitives: self.primitives.iter().map(Primitive::to_sent).collect(),
            no_inherit: self.no_inherit,
            revalidation: self.revalidation.clone(),
        }
    }

    /// An empty list.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one primitive.
    pub fn push(&mut self, primitive: Primitive) {
        self.primitives.push(primitive);
    }

    /// Appends another list (`upd:mergeUpdates`).
    pub fn merge(&mut self, other: PendingUpdates) {
        self.primitives.extend(other.primitives);
        self.no_inherit |= other.no_inherit;
        if self.revalidation.is_none() {
            self.revalidation = other.revalidation;
        }
    }

    /// Records that the changed trees are to be revalidated
    /// (`declare revalidation strict` or `lax`). The first mode set stays:
    /// one query rarely mixes modes.
    pub fn set_revalidation(&mut self, revalidation: Revalidation) {
        if self.revalidation.is_none() {
            self.revalidation = Some(revalidation);
        }
    }

    /// How the changed trees are revalidated, if they are.
    #[must_use]
    pub fn revalidation(&self) -> Option<&Revalidation> {
        self.revalidation.as_ref()
    }

    /// Records that the list was made under `copy-namespaces …,
    /// no-inherit`. [`apply`](crate::apply) then neither gives inserted
    /// nodes the namespaces of their new parent nor passes the bindings an
    /// update adds to an element (by a new name or attribute) on to its
    /// descendants: every element keeps the namespaces it had, plus those
    /// its own names need. One query rarely mixes modes; a list with any
    /// primitive made under `no-inherit` applies all of them so.
    pub fn set_no_inherit(&mut self) {
        self.no_inherit = true;
    }

    /// Whether the list applies with namespace inheritance (the default,
    /// `copy-namespaces …, inherit`).
    #[must_use]
    pub fn inherits(&self) -> bool {
        !self.no_inherit
    }

    /// Whether the list holds no primitive.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.primitives.is_empty()
    }

    /// The primitives, in order.
    #[must_use]
    pub fn primitives(&self) -> &[Primitive] {
        &self.primitives
    }

    /// The nodes to store and their URIs (`fn:put`), in order.
    pub fn puts(&self) -> impl Iterator<Item = (&NodeHandle, &str)> {
        self.primitives.iter().filter_map(|p| match p {
            Primitive::Put { node, uri } => Some((node, uri.as_str())),
            _ => None,
        })
    }

    /// The root of every tree the list changes (`fn:put` and the document
    /// primitives aside), each
    /// once, in the order first touched.
    #[must_use]
    pub fn roots(&self) -> Vec<NodeHandle> {
        let mut seen: Vec<TreeId> = Vec::new();
        let mut out = Vec::new();
        for p in &self.primitives {
            let Some(target) = p.node_target() else {
                continue;
            };
            let root = target.root();
            let id = root.tree().tree_id();
            if !seen.contains(&id) {
                seen.push(id);
                out.push(root);
            }
        }
        out
    }

    /// Checks the list for conflicts, as `upd:mergeUpdates` and the first
    /// step of `upd:applyUpdates` do: two renames (`XUDY0015`), two
    /// replacements (`XUDY0016`) or two value replacements (`XUDY0017`) of
    /// one node, namespace bindings that contradict each other
    /// (`XUDY0024`) or the element's own (`XUDY0023`), and two `fn:put`
    /// calls with one URI (`XUDY0031`).
    ///
    /// # Errors
    /// The first conflict found.
    pub fn check(&self) -> Result<(), UpdateError> {
        // Sets: one query may change every node of a large document.
        let mut renamed: HashSet<&NodeHandle> = HashSet::new();
        let mut replaced: HashSet<&NodeHandle> = HashSet::new();
        let mut values: HashSet<&NodeHandle> = HashSet::new();
        let mut uris: HashSet<&str> = HashSet::new();
        for p in &self.primitives {
            let (seen, code, what) = match p {
                Primitive::Rename { .. } => (&mut renamed, "XUDY0015", "renamed"),
                Primitive::ReplaceNode { .. } => (&mut replaced, "XUDY0016", "replaced"),
                Primitive::ReplaceValue { .. } | Primitive::ReplaceElementContent { .. } => {
                    (&mut values, "XUDY0017", "given a new value")
                }
                Primitive::Put { uri, .. } => {
                    if !uris.insert(uri) {
                        return Err(UpdateError::new(
                            "XUDY0031",
                            format!("two fn:put calls store at {uri}"),
                        ));
                    }
                    continue;
                }
                _ => continue,
            };
            let Some(target) = p.target() else {
                continue;
            };
            if !seen.insert(target) {
                return Err(UpdateError::new(
                    code,
                    format!("a node is {what} more than once"),
                ));
            }
        }
        self.check_namespaces()
    }

    /// `XUDY0024` and `XUDY0023`: the namespace bindings that renames and
    /// inserted attributes add to each element.
    fn check_namespaces(&self) -> Result<(), UpdateError> {
        let mut implied: HashMap<NodeHandle, Vec<Binding>> = HashMap::new();
        let mut add = |element: NodeHandle, name: &QName| -> Result<(), UpdateError> {
            let Some(uri) = name.namespace().filter(|u| !u.is_empty()) else {
                return Ok(());
            };
            let prefix = name.prefix().unwrap_or("");
            let list = implied.entry(element).or_default();
            if let Some((_, u)) = list.iter().find(|(p, _)| &**p == prefix) {
                if &**u != uri {
                    return Err(UpdateError::new(
                        "XUDY0024",
                        format!("the updates bind the prefix '{prefix}' to two namespaces"),
                    ));
                }
                return Ok(());
            }
            list.push((Arc::from(prefix), Arc::from(uri)));
            Ok(())
        };
        for p in &self.primitives {
            match p {
                Primitive::Rename { target, name } => match target.kind() {
                    NodeKind::Element => add(target.clone(), name)?,
                    NodeKind::Attribute => {
                        if let Some(e) = target.parent() {
                            add(e, name)?;
                        }
                    }
                    _ => {}
                },
                Primitive::InsertAttributes { target, attributes } => {
                    for a in attributes {
                        if let Some(n) = a.name() {
                            add(target.clone(), &n)?;
                        }
                    }
                }
                Primitive::ReplaceNode {
                    target,
                    replacement,
                } if target.kind() == NodeKind::Attribute => {
                    if let Some(e) = target.parent() {
                        for a in replacement {
                            if let Some(n) = a.name() {
                                add(e.clone(), &n)?;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for (element, bindings) in &implied {
            let in_scope = element.tree().in_scope_namespaces(element.key());
            // The binding an element's own name or attributes use may be
            // the one a rename replaces, so those do not conflict.
            // A binding the element inherits from its parent stays in its
            // namespaces property whatever the element is called, so it
            // still conflicts.
            let own = own_prefixes(element, self);
            let inherited = element
                .parent()
                .filter(|p| p.kind() == NodeKind::Element)
                .map(|p| p.tree().in_scope_namespaces(p.key()))
                .unwrap_or_default();
            for (prefix, uri) in bindings {
                let existing = in_scope
                    .iter()
                    .rev()
                    .find(|(p, _)| p == prefix)
                    .map(|(_, u)| u.clone());
                if let Some(e) = existing
                    && !e.is_empty()
                    && e != *uri
                    && (!own.contains(prefix)
                        || inherited.iter().any(|(p, u)| p == prefix && *u == e))
                {
                    return Err(UpdateError::new(
                        "XUDY0023",
                        format!(
                            "binding the prefix '{prefix}' to {uri} conflicts with its binding to {e}"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Groups the primitives (`fn:put` and the document primitives aside)
    /// by tree and by target node,
    /// as `upd:applyUpdates` applies them. Call [`check`](Self::check)
    /// first.
    #[must_use]
    pub fn edits(&self) -> Vec<TreeEdits> {
        let mut trees: Vec<TreeEdits> = Vec::new();
        for p in &self.primitives {
            let Some(target) = p.node_target() else {
                continue;
            };
            let root = target.root();
            let id = root.tree().tree_id();
            let index = match trees.iter().position(|t| t.root.tree().tree_id() == id) {
                Some(i) => i,
                None => {
                    trees.push(TreeEdits {
                        root,
                        nodes: HashMap::new(),
                    });
                    trees.len() - 1
                }
            };
            let Some(tree) = trees.get_mut(index) else {
                continue;
            };
            let e = tree.nodes.entry(target.key()).or_default();
            match p {
                Primitive::Insert { place, content, .. } => {
                    let list = match place {
                        InsertPlace::Before => &mut e.before,
                        InsertPlace::After => &mut e.after,
                        InsertPlace::AsFirst => &mut e.first,
                        InsertPlace::Into => &mut e.into,
                        InsertPlace::AsLast => &mut e.last,
                    };
                    list.extend(content.iter().cloned());
                }
                Primitive::InsertAttributes { attributes, .. } => {
                    e.attributes.extend(attributes.iter().cloned());
                }
                Primitive::Delete { .. } => e.delete = true,
                Primitive::ReplaceNode { replacement, .. } => {
                    e.replace = Some(replacement.clone());
                }
                Primitive::ReplaceValue { value, .. } => e.value = Some(value.clone()),
                Primitive::ReplaceElementContent { text, .. } => e.content = Some(text.clone()),
                Primitive::Rename { name, .. } => e.rename = Some(name.clone()),
                Primitive::Put { .. }
                | Primitive::DeleteDocument { .. }
                | Primitive::RenameDocument { .. } => {}
            }
        }
        trees
    }
}

/// The prefixes that the element's renames in `pul` take away from it: the
/// element's own prefix when the element is renamed, and the prefixes of
/// its attributes that are renamed or replaced.
fn own_prefixes(element: &NodeHandle, pul: &PendingUpdates) -> Vec<Arc<str>> {
    let mut out = Vec::new();
    for p in &pul.primitives {
        let changes_name = matches!(
            p,
            Primitive::Rename { .. } | Primitive::ReplaceNode { .. } | Primitive::Delete { .. }
        );
        let Some(target) = p.node_target().filter(|_| changes_name) else {
            continue;
        };
        let mine = target == element
            || (target.kind() == NodeKind::Attribute && target.parent().as_ref() == Some(element));
        if mine && let Some(n) = target.name() {
            out.push(Arc::from(n.prefix().unwrap_or("")));
        }
    }
    out
}
