//! Applying a pending update list to in-memory trees (`upd:applyUpdates`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_xdm::{NodeHandle, NodeKey, NodeKind, QName, TreeSource, TypeAnnotation};
use urdr_xml_parse::{AttributeType, Event, NamespaceDecl, Tree, TreeBuilder, XmlError};

use crate::error::UpdateError;
use crate::pul::{NodeEdits, PendingUpdates, TreeEdits};
use crate::typed::{Kept, TypedTree};

/// A namespace binding, `(prefix, uri)`.
type Binding = (Arc<str>, Arc<str>);

/// Old and new keys of elements followed through a rebuild.
type Moved = Vec<(NodeKey, NodeKey)>;

/// The types the nodes of a rebuilt tree keep, by new key.
type Retyped = HashMap<NodeKey, Kept>;

/// An attribute an element ends up with: name, value, whether it is an
/// ID, and the attribute it was, if it is not new, or else the attribute
/// it copies.
type FinalAttribute = (QName, String, bool, Result<NodeKey, NodeHandle>);

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The outcome of [`apply`]: the next version of every changed tree.
#[derive(Debug, Clone, Default)]
pub struct Applied {
    /// `(old root, new root)` for each changed tree, in the order the list
    /// first touched them.
    pub trees: Vec<(NodeHandle, NodeHandle)>,
    /// `(old node, new node)` for the nodes `fn:put` stores that are not
    /// roots, in changed trees, where the node survived.
    pub stored: Vec<(NodeHandle, NodeHandle)>,
}

impl Applied {
    /// The new root that replaces `old`, a root of a changed tree.
    #[must_use]
    pub fn new_root(&self, old: &NodeHandle) -> Option<&NodeHandle> {
        self.trees.iter().find(|(o, _)| o == old).map(|(_, n)| n)
    }

    /// The new version of a node that `fn:put` stores: the node as the
    /// updates left it, or `None` if its tree did not change. A node the
    /// updates removed has no new version either.
    #[must_use]
    pub fn new_node(&self, old: &NodeHandle) -> Option<&NodeHandle> {
        self.new_root(old)
            .or_else(|| self.stored.iter().find(|(o, _)| o == old).map(|(_, n)| n))
    }
}

/// Checks `pul` ([`PendingUpdates::check`]) and builds the changed version
/// of every tree it touches. `fn:put` primitives are left to the caller.
///
/// A validated tree's new version keeps the types of the nodes the
/// updates leave alone; the changed nodes and their ancestors lose theirs
/// (`upd:removeType`), and nodes inserted under an `xs:untyped` parent
/// are untyped (`upd:setToUntyped`). Under `declare revalidation strict`
/// or `lax` ([`PendingUpdates::revalidation`]), each new version is then
/// validated afresh (`upd:revalidate`).
///
/// # Errors
/// The first conflict, `XUDY0021` if a change would give an element two
/// attributes of one name, or the revalidation's error (`XQDY0027`).
pub fn apply(pul: &PendingUpdates) -> Result<Applied, UpdateError> {
    pul.check()?;
    let mut out = Applied::default();
    let stored: Vec<&NodeHandle> = pul.puts().map(|(n, _)| n).collect();
    for edits in pul.edits() {
        let wanted: HashSet<NodeKey> = stored
            .iter()
            .filter(|n| n.root() == edits.root && **n != &edits.root)
            .map(|n| n.key())
            .collect();
        let (tree, moved, kept) = rebuild_keeping(&edits, &wanted, pul.inherits())?;
        let mut new_tree: Arc<dyn TreeSource> = if kept.is_empty() {
            tree
        } else {
            Arc::new(TypedTree { inner: tree, kept })
        };
        if let Some(r) = pul.revalidation() {
            let root = NodeHandle::new(Arc::clone(&new_tree), new_tree.root());
            new_tree = Arc::clone((r.validate)(&root)?.tree());
        }
        for (old, new) in moved {
            out.stored.push((
                NodeHandle::new(Arc::clone(edits.root.tree()), old),
                NodeHandle::new(Arc::clone(&new_tree), new),
            ));
        }
        let root = new_tree.root();
        out.trees
            .push((edits.root, NodeHandle::new(new_tree, root)));
    }
    Ok(out)
}

/// Builds the changed version of one tree.
///
/// # Errors
/// `XUDY0021` for two attributes of one name on an element, or `XUDY0021`
/// if the tree grows past the in-memory limit.
pub fn rebuild(edits: &TreeEdits) -> Result<Arc<Tree>, UpdateError> {
    rebuild_keeping(edits, &HashSet::new(), true).map(|(t, ..)| t)
}

/// [`rebuild`], also giving the new keys of the `wanted` elements that
/// survive, as `(old key, new key)`, and the types the new tree's nodes
/// keep ([`TypedTree`]), by new key.
fn rebuild_keeping(
    edits: &TreeEdits,
    wanted: &HashSet<NodeKey>,
    inherit: bool,
) -> Result<(Arc<Tree>, Moved, Retyped), UpdateError> {
    let src: &dyn TreeSource = &**edits.root.tree();
    let root = edits.root.key();
    let builder = match src.document_uri(root) {
        Some(uri) => TreeBuilder::fragment().with_document_uri(Some(&uri)),
        None => TreeBuilder::fragment().with_base_uri(src.base_uri(root).as_deref()),
    };
    let untyped = untyped_by(src, &edits.nodes);
    let mut r = Rebuild {
        src,
        edits: &edits.nodes,
        b: TreeOut {
            b: builder,
            origins: Vec::new(),
        },
        scopes: vec![Scope::default()],
        wanted,
        moved: Vec::new(),
        inherit,
        untyped: &untyped,
        keep_copy_types: true,
    };
    r.check_detached()?;
    r.root(root)?;
    let moved = std::mem::take(&mut r.moved);
    let TreeOut { b, origins } = r.b;
    let mut kept = HashMap::new();
    for (new, origin) in origins {
        let k = match origin {
            Origin::Old(old) if untyped.contains(&old) => Kept::removed(src, old),
            Origin::Old(old) => Kept::of(src, old),
            Origin::Copy(n) => Kept::of(&**n.tree(), n.key()),
        };
        if let Some(k) = k {
            kept.insert(new, k);
        }
    }
    Ok((b.finish().map_err(xml)?, moved, kept))
}

/// The nodes whose type the updates remove (`upd:removeType`, XQUF 3.0,
/// section 8.2.5), with their ancestors: the parent of an element,
/// attribute or text node deleted or replaced, or of elements or text
/// inserted next to a node; an element that gets attributes, new content,
/// or elements or text inserted into it; a renamed element or attribute;
/// an attribute with a new value, or the parent of a text node with one.
/// Comments and processing instructions leave types alone.
fn untyped_by(src: &dyn TreeSource, edits: &HashMap<NodeKey, NodeEdits>) -> HashSet<NodeKey> {
    let typed = |kind: NodeKind| {
        matches!(
            kind,
            NodeKind::Element | NodeKind::Attribute | NodeKind::Text | NodeKind::Document
        )
    };
    let any_typed = |nodes: &[NodeHandle]| nodes.iter().any(|n| typed(n.kind()));
    let mut marked: Vec<NodeKey> = Vec::new();
    for (k, e) in edits {
        let kind = src.kind(*k);
        let replaced = e
            .replace
            .as_ref()
            .is_some_and(|r| typed(kind) || any_typed(r));
        if any_typed(&e.before) || any_typed(&e.after) || replaced || (e.delete && typed(kind)) {
            marked.extend(src.parent(*k));
        }
        if any_typed(&e.first)
            || any_typed(&e.into)
            || any_typed(&e.last)
            || !e.attributes.is_empty()
            || e.content.is_some()
        {
            marked.push(*k);
        }
        if e.value.is_some() || e.rename.is_some() {
            match kind {
                NodeKind::Element | NodeKind::Attribute => marked.push(*k),
                NodeKind::Text => marked.extend(src.parent(*k)),
                _ => {}
            }
        }
    }
    let mut untyped = HashSet::new();
    for mut k in marked {
        while untyped.insert(k) {
            match src.parent(k) {
                Some(p) => k = p,
                None => break,
            }
        }
    }
    untyped
}

/// The next version of a document the updates change, as the events a
/// parser would give for it, without the markup a tree does not keep
/// (U-04). `origins` has one entry per node after the document node, in
/// node order (an element, its attributes, its content; adjacent text
/// is one node): the key of the node in the old tree that the node is
/// (renamed, with a new value, or as it was), or `None` for a node the
/// updates made, such as a copy or new element content.
#[derive(Debug, Clone)]
pub struct DocumentVersion {
    /// The events of the new version.
    pub events: Vec<Event>,
    /// Where each node of the new version comes from.
    pub origins: Vec<Option<NodeKey>>,
}

/// Builds the next version of the document whose edits are `edits`, as
/// events, for storing it ([`DocumentVersion`]). The list must have been
/// checked ([`PendingUpdates::check`]).
///
/// # Errors
/// `XUDY0021` as for [`rebuild`], or `XUDY0021` if the tree's root is not
/// a document node.
pub fn document_version(edits: &TreeEdits) -> Result<DocumentVersion, UpdateError> {
    let src: &dyn TreeSource = &**edits.root.tree();
    let root = edits.root.key();
    if src.kind(root) != NodeKind::Document {
        return Err(UpdateError::new(
            "XUDY0021",
            "only a document can be stored as a new version",
        ));
    }
    let none = HashSet::new();
    let mut r = Rebuild {
        src,
        edits: &edits.nodes,
        b: EventOut::default(),
        scopes: vec![Scope::default()],
        wanted: &none,
        moved: Vec::new(),
        untyped: &none,
        keep_copy_types: false,
        // A stored document is XML 1.0, which cannot undeclare a prefix,
        // so its new version always inherits.
        inherit: true,
    };
    r.check_detached()?;
    r.root(root)?;
    let b = r.b;
    Ok(DocumentVersion {
        events: b.events,
        origins: b.origins,
    })
}

/// Where [`Rebuild`] writes the new version: a tree, or events.
trait Out {
    fn start_document(&mut self) -> Result<(), UpdateError>;
    fn start_element(
        &mut self,
        name: QName,
        decls: Vec<Binding>,
        origin: Option<NodeKey>,
    ) -> Result<(), UpdateError>;
    fn attribute(
        &mut self,
        name: QName,
        value: &str,
        declared: AttributeType,
        origin: Option<NodeKey>,
    ) -> Result<(), UpdateError>;
    /// Text that runs on into the next text.
    fn text(&mut self, text: &str, origin: Option<NodeKey>);
    fn text_root(&mut self, text: &str) -> Result<(), UpdateError>;
    fn comment(&mut self, text: &str, origin: Option<NodeKey>) -> Result<(), UpdateError>;
    fn processing_instruction(
        &mut self,
        target: &str,
        data: &str,
        origin: Option<NodeKey>,
    ) -> Result<(), UpdateError>;
    fn namespace(&mut self, prefix: &str, uri: &str) -> Result<(), UpdateError>;
    fn end(&mut self) -> Result<(), UpdateError>;
    /// The new key of the element just started, where there is one.
    fn open_key(&self) -> Option<NodeKey>;
    /// The element just started, or the attribute just added, is a copy
    /// of `node`.
    fn copy_of(&mut self, _node: &NodeHandle, _element: bool) {}
}

/// Where an element or attribute of the new tree comes from.
enum Origin {
    /// A node of the old tree.
    Old(NodeKey),
    /// A copy of a node the updates insert.
    Copy(NodeHandle),
}

/// A new tree, with the origin of each element and attribute.
struct TreeOut {
    b: TreeBuilder,
    origins: Vec<(NodeKey, Origin)>,
}

impl Out for TreeOut {
    fn start_document(&mut self) -> Result<(), UpdateError> {
        self.b.start_document().map_err(xml)
    }
    fn start_element(
        &mut self,
        name: QName,
        decls: Vec<Binding>,
        origin: Option<NodeKey>,
    ) -> Result<(), UpdateError> {
        self.b.start_element(name, decls).map_err(xml)?;
        if let (Some(old), Some(new)) = (origin, self.b.open_key()) {
            self.origins.push((new, Origin::Old(old)));
        }
        Ok(())
    }
    fn attribute(
        &mut self,
        name: QName,
        value: &str,
        declared: AttributeType,
        origin: Option<NodeKey>,
    ) -> Result<(), UpdateError> {
        self.b.typed_attribute(name, value, declared).map_err(xml)?;
        if let (Some(old), Some(new)) = (origin, self.b.last_key()) {
            self.origins.push((new, Origin::Old(old)));
        }
        Ok(())
    }
    fn text(&mut self, text: &str, _: Option<NodeKey>) {
        self.b.text(text);
    }
    fn text_root(&mut self, text: &str) -> Result<(), UpdateError> {
        self.b.text_root(text).map_err(xml)
    }
    fn comment(&mut self, text: &str, _: Option<NodeKey>) -> Result<(), UpdateError> {
        self.b.comment(text).map_err(xml)
    }
    fn processing_instruction(
        &mut self,
        target: &str,
        data: &str,
        _: Option<NodeKey>,
    ) -> Result<(), UpdateError> {
        self.b.processing_instruction(target, data).map_err(xml)
    }
    fn namespace(&mut self, prefix: &str, uri: &str) -> Result<(), UpdateError> {
        self.b.namespace(prefix, uri).map_err(xml)
    }
    fn end(&mut self) -> Result<(), UpdateError> {
        self.b.end().map_err(xml)
    }
    fn open_key(&self) -> Option<NodeKey> {
        self.b.open_key()
    }
    fn copy_of(&mut self, node: &NodeHandle, element: bool) {
        let new = if element {
            self.b.open_key()
        } else {
            self.b.last_key()
        };
        if let Some(new) = new {
            self.origins.push((new, Origin::Copy(node.clone())));
        }
    }
}

/// Events of a document, with the origin of each node.
#[derive(Default)]
struct EventOut {
    events: Vec<Event>,
    origins: Vec<Option<NodeKey>>,
    /// Text not yet written, and its origin: that of the first piece that
    /// has one.
    text: String,
    text_origin: Option<NodeKey>,
    /// Open elements: the index of their start event, and whether they
    /// have content yet.
    open: Vec<(usize, bool)>,
}

impl EventOut {
    fn flush(&mut self) {
        if self.text.is_empty() {
            self.text_origin = None;
            return;
        }
        self.content();
        self.events
            .push(Event::Text(std::mem::take(&mut self.text)));
        self.origins.push(self.text_origin.take());
    }

    fn content(&mut self) {
        if let Some((_, has)) = self.open.last_mut() {
            *has = true;
        }
    }

    fn node(&mut self, event: Event, origin: Option<NodeKey>) {
        self.flush();
        self.content();
        self.events.push(event);
        self.origins.push(origin);
    }
}

fn parser_name(q: &QName) -> urdr_xml_parse::QName {
    urdr_xml_parse::QName {
        prefix: q.prefix().filter(|p| !p.is_empty()).map(str::to_owned),
        local: q.local_name().to_owned(),
        uri: q.namespace().filter(|u| !u.is_empty()).map(str::to_owned),
    }
}

fn not_a_document() -> UpdateError {
    UpdateError::new("XUDY0021", "only a document can be written as events")
}

impl Out for EventOut {
    fn start_document(&mut self) -> Result<(), UpdateError> {
        Ok(())
    }
    fn start_element(
        &mut self,
        name: QName,
        decls: Vec<Binding>,
        origin: Option<NodeKey>,
    ) -> Result<(), UpdateError> {
        let start = urdr_xml_parse::StartElement {
            name: parser_name(&name),
            attributes: Vec::new(),
            namespaces: decls
                .into_iter()
                .map(|(p, u)| NamespaceDecl {
                    prefix: (!p.is_empty()).then(|| p.to_string()),
                    uri: u.to_string(),
                })
                .collect(),
            empty: false,
        };
        self.node(Event::StartElement(start), origin);
        self.open.push((self.events.len() - 1, false));
        Ok(())
    }
    fn attribute(
        &mut self,
        name: QName,
        value: &str,
        declared: AttributeType,
        origin: Option<NodeKey>,
    ) -> Result<(), UpdateError> {
        let Some(&(at, _)) = self.open.last() else {
            return Err(not_a_document());
        };
        if let Some(Event::StartElement(start)) = self.events.get_mut(at) {
            start.attributes.push(urdr_xml_parse::Attribute {
                name: parser_name(&name),
                value: value.to_owned(),
                raw: None,
                specified: true,
                declared,
            });
        }
        self.origins.push(origin);
        Ok(())
    }
    fn text(&mut self, text: &str, origin: Option<NodeKey>) {
        if self.text_origin.is_none() {
            self.text_origin = origin;
        }
        self.text.push_str(text);
    }
    fn text_root(&mut self, _: &str) -> Result<(), UpdateError> {
        Err(not_a_document())
    }
    fn comment(&mut self, text: &str, origin: Option<NodeKey>) -> Result<(), UpdateError> {
        self.node(Event::Comment(text.to_owned()), origin);
        Ok(())
    }
    fn processing_instruction(
        &mut self,
        target: &str,
        data: &str,
        origin: Option<NodeKey>,
    ) -> Result<(), UpdateError> {
        let event = Event::ProcessingInstruction {
            target: target.to_owned(),
            data: data.to_owned(),
        };
        self.node(event, origin);
        Ok(())
    }
    fn namespace(&mut self, _: &str, _: &str) -> Result<(), UpdateError> {
        Err(not_a_document())
    }
    fn end(&mut self) -> Result<(), UpdateError> {
        self.flush();
        // The document node's end has no event of its own.
        let Some((at, has)) = self.open.pop() else {
            return Ok(());
        };
        if let Some(Event::StartElement(start)) = self.events.get_mut(at) {
            start.empty = !has;
            let name = start.name.clone();
            self.events.push(Event::EndElement(name));
        }
        Ok(())
    }
    fn open_key(&self) -> Option<NodeKey> {
        None
    }
}

fn xml(e: XmlError) -> UpdateError {
    UpdateError::new("XUDY0021", e.to_string())
}

/// In-scope namespaces by prefix; the default namespace under `""`, absent
/// when there is none.
#[derive(Debug, Clone, Default)]
struct Scope(HashMap<Arc<str>, Arc<str>>);

impl Scope {
    fn of(bindings: Vec<Binding>) -> Self {
        let mut map = HashMap::new();
        for (p, u) in bindings {
            if u.is_empty() {
                map.remove(&p);
            } else {
                map.insert(p, u);
            }
        }
        map.remove("xml");
        Scope(map)
    }

    fn bind(&mut self, name: &QName) {
        match name.namespace().filter(|u| !u.is_empty()) {
            Some(uri) => {
                let prefix = name.prefix().unwrap_or("");
                if prefix != "xml" {
                    self.0.insert(Arc::from(prefix), Arc::from(uri));
                }
            }
            // An element in no namespace needs no default namespace.
            None if name.prefix().is_none_or(str::is_empty) => {
                self.0.remove("");
            }
            None => {}
        }
    }

    /// The declarations that turn `parent` into `self`, and the scope that
    /// results. Without `exact`, prefixes other than the default are not
    /// undeclared, so the result keeps them (inheritance). With `exact`, the prefixes of `parent` that `self` lacks are
    /// undeclared too, so the result is `self`.
    fn declarations_with(&self, parent: &Scope, exact: bool) -> (Vec<Binding>, Scope) {
        let mut decls: Vec<Binding> = self
            .0
            .iter()
            .filter(|(p, u)| parent.0.get(*p) != Some(*u))
            .map(|(p, u)| (p.clone(), u.clone()))
            .collect();
        let mut next = parent.clone();
        for (p, u) in &decls {
            next.0.insert(p.clone(), u.clone());
        }
        for p in parent.0.keys() {
            if (exact || p.is_empty()) && !self.0.contains_key(p) {
                decls.push((p.clone(), Arc::from("")));
                next.0.remove(p);
            }
        }
        decls.sort();
        (decls, next)
    }
}

struct Rebuild<'a, O> {
    src: &'a dyn TreeSource,
    edits: &'a HashMap<NodeKey, NodeEdits>,
    b: O,
    scopes: Vec<Scope>,
    /// Elements whose new key is wanted, and the keys found.
    wanted: &'a HashSet<NodeKey>,
    moved: Moved,
    /// `copy-namespaces …, inherit`: an element also has the bindings of
    /// its new parent. Otherwise it has only its own, and the parent's
    /// others are undeclared.
    inherit: bool,
    /// The nodes whose type the updates remove ([`untyped_by`]).
    untyped: &'a HashSet<NodeKey>,
    /// Whether nodes inserted here keep their types: not when the old
    /// version of their new parent is `xs:untyped` (`upd:setToUntyped`).
    keep_copy_types: bool,
}

impl<O: Out> Rebuild<'_, O> {
    fn edits(&self, key: NodeKey) -> Option<&NodeEdits> {
        self.edits.get(&key)
    }

    /// An element the updates detach (by deleting or replacing it, or an
    /// ancestor) still exists, so its attributes are checked too.
    fn check_detached(&self) -> Result<(), UpdateError> {
        let src = self.src;
        let mut elements: Vec<NodeKey> = Vec::new();
        for (k, e) in self.edits {
            match src.kind(*k) {
                NodeKind::Element if !e.attributes.is_empty() => elements.push(*k),
                NodeKind::Attribute => elements.extend(src.parent(*k)),
                _ => {}
            }
        }
        for k in elements {
            self.final_attributes(k)?;
        }
        Ok(())
    }

    fn root(&mut self, key: NodeKey) -> Result<(), UpdateError> {
        let src = self.src;
        match src.kind(key) {
            NodeKind::Document => {
                self.b.start_document()?;
                self.children(key)?;
                self.b.end()
            }
            NodeKind::Element => self.element(key),
            NodeKind::Attribute => {
                let (name, value) = self.attribute_parts(key);
                self.b
                    .attribute(name, &value, AttributeType::Cdata, Some(key))
            }
            NodeKind::Text => {
                let value = self.value(key);
                self.b.text_root(&value)
            }
            NodeKind::Comment => {
                let value = self.value(key);
                self.b.comment(&value, Some(key))
            }
            NodeKind::ProcessingInstruction => {
                let (target, value) = self.pi_parts(key);
                self.b.processing_instruction(&target, &value, Some(key))
            }
            NodeKind::Namespace => {
                let prefix = src.name(key).map(|n| n.local_name().to_owned());
                self.b
                    .namespace(prefix.as_deref().unwrap_or(""), &src.string_value(key))
            }
        }
    }

    fn value(&self, key: NodeKey) -> String {
        match self.edits(key).and_then(|e| e.value.clone()) {
            Some(v) => v,
            None => self.src.string_value(key),
        }
    }

    fn name(&self, key: NodeKey) -> Option<QName> {
        self.edits(key)
            .and_then(|e| e.rename.clone())
            .or_else(|| self.src.name(key))
    }

    fn attribute_parts(&self, key: NodeKey) -> (QName, String) {
        let name = self.name(key).unwrap_or_else(|| QName::local("_"));
        (name, self.value(key))
    }

    fn pi_parts(&self, key: NodeKey) -> (String, String) {
        let target = self
            .name(key)
            .map(|n| n.local_name().to_owned())
            .unwrap_or_default();
        (target, self.value(key))
    }

    /// A node among its parent's children: what is inserted before it,
    /// itself (or its replacement), what is inserted after it.
    fn child(&mut self, key: NodeKey) -> Result<(), UpdateError> {
        let e = self.edits(key).cloned().unwrap_or_default();
        self.copies(&e.before)?;
        match &e.replace {
            Some(r) => self.copies(r)?,
            None if e.delete => {}
            None => self.kept(key)?,
        }
        self.copies(&e.after)
    }

    fn kept(&mut self, key: NodeKey) -> Result<(), UpdateError> {
        match self.src.kind(key) {
            NodeKind::Element => self.element(key),
            NodeKind::Text => {
                let v = self.value(key);
                self.b.text(&v, Some(key));
                Ok(())
            }
            NodeKind::Comment => {
                let v = self.value(key);
                self.b.comment(&v, Some(key))
            }
            NodeKind::ProcessingInstruction => {
                let (t, v) = self.pi_parts(key);
                self.b.processing_instruction(&t, &v, Some(key))
            }
            // Not children.
            NodeKind::Document | NodeKind::Attribute | NodeKind::Namespace => Ok(()),
        }
    }

    fn children(&mut self, key: NodeKey) -> Result<(), UpdateError> {
        let e = self.edits(key).cloned().unwrap_or_default();
        if let Some(text) = &e.content {
            self.b.text(text, None);
            return Ok(());
        }
        self.copies(&e.first)?;
        let mut child = self.src.first_child(key);
        while let Some(c) = child {
            self.child(c)?;
            child = self.src.next_sibling(c);
        }
        self.copies(&e.into)?;
        self.copies(&e.last)
    }

    /// The attributes an element ends up with, as `(name, value, is ID,
    /// origin)`: `XUDY0021` if two have one name.
    fn final_attributes(&self, key: NodeKey) -> Result<Vec<FinalAttribute>, UpdateError> {
        let src = self.src;
        let e = self.edits(key).cloned().unwrap_or_default();
        let mut attributes: Vec<FinalAttribute> = Vec::new();
        let copied = |node: &NodeHandle| {
            let (n, v, id) = copied_attribute(node);
            (n, v, id, Err(node.clone()))
        };
        let mut attr = src.first_attribute(key);
        while let Some(a) = attr {
            let ae = self.edits(a).cloned().unwrap_or_default();
            match &ae.replace {
                Some(r) => attributes.extend(r.iter().map(copied)),
                None if ae.delete => {}
                None => {
                    let (n, v) = self.attribute_parts(a);
                    // An attribute whose type is removed is an ID only
                    // as `xml:id`.
                    let id = if self.untyped.contains(&a) {
                        n.local_name() == "id" && n.namespace() == Some(XML_NS)
                    } else {
                        src.is_id(a)
                    };
                    attributes.push((n, v, id, Ok(a)));
                }
            }
            attr = src.next_attribute(a);
        }
        attributes.extend(e.attributes.iter().map(copied));
        let mut seen = HashSet::new();
        for (n, ..) in &attributes {
            let k = (
                n.namespace().unwrap_or("").to_owned(),
                n.local_name().to_owned(),
            );
            if !seen.insert(k) {
                return Err(UpdateError::new(
                    "XUDY0021",
                    format!(
                        "an element would have two attributes named {}",
                        n.local_name()
                    ),
                ));
            }
        }
        Ok(attributes)
    }

    fn element(&mut self, key: NodeKey) -> Result<(), UpdateError> {
        let src = self.src;
        let e = self.edits(key).cloned().unwrap_or_default();
        let name = self.name(key).unwrap_or_else(|| QName::local("_"));
        // The attributes the element ends up with, and the bindings their
        // names and the element's need.
        let attributes = self.final_attributes(key)?;
        let mut wanted = Scope::of(src.in_scope_namespaces(key));
        if e.rename.is_some() {
            if let Some(old) = src.name(key) {
                // The old name's binding goes unless something else uses it.
                if let Some(p) = old.prefix().filter(|p| !p.is_empty())
                    && !attributes.iter().any(|(n, ..)| n.prefix() == Some(p))
                    && name.prefix() != Some(p)
                    && !self.parent_scope().0.contains_key(p)
                {
                    wanted.0.remove(p);
                }
            }
        }
        wanted.bind(&name);
        for (n, ..) in &attributes {
            if n.namespace().is_some_and(|u| !u.is_empty()) {
                wanted.bind(n);
            }
        }
        let (decls, scope) = wanted.declarations_with(self.parent_scope(), !self.inherit);
        self.b.start_element(name, decls, Some(key))?;
        let keep = !matches!(src.type_annotation(key), Some(TypeAnnotation::Untyped));
        if self.wanted.contains(&key)
            && let Some(new) = self.b.open_key()
        {
            self.moved.push((key, new));
        }
        for (n, v, id, origin) in attributes {
            let declared = if id {
                AttributeType::Id
            } else {
                AttributeType::Cdata
            };
            match origin {
                Ok(old) => self.b.attribute(n, &v, declared, Some(old))?,
                Err(copy) => {
                    self.b.attribute(n, &v, declared, None)?;
                    if keep {
                        self.b.copy_of(&copy, false);
                    }
                }
            }
        }
        self.scopes.push(scope);
        let outer = std::mem::replace(&mut self.keep_copy_types, keep);
        let r = self.children(key);
        self.keep_copy_types = outer;
        self.scopes.pop();
        r?;
        self.b.end()
    }

    fn parent_scope(&self) -> &Scope {
        static EMPTY: std::sync::OnceLock<Scope> = std::sync::OnceLock::new();
        self.scopes
            .last()
            .unwrap_or_else(|| EMPTY.get_or_init(Scope::default))
    }

    fn copies(&mut self, nodes: &[NodeHandle]) -> Result<(), UpdateError> {
        for n in nodes {
            self.copy(n)?;
        }
        Ok(())
    }

    /// Copies a node from any tree, with its in-scope namespaces and,
    /// when inheriting, those of its new parent.
    fn copy(&mut self, node: &NodeHandle) -> Result<(), UpdateError> {
        match node.kind() {
            NodeKind::Document => {
                for c in node.children() {
                    self.copy(&c)?;
                }
                Ok(())
            }
            NodeKind::Element => {
                let name = node.name().unwrap_or_else(|| QName::local("_"));
                let mut wanted = if self.inherit {
                    self.parent_scope().clone()
                } else {
                    Scope::default()
                };
                for (p, u) in Scope::of(node.tree().in_scope_namespaces(node.key())).0 {
                    wanted.0.insert(p, u);
                }
                wanted.bind(&name);
                let (decls, scope) = wanted.declarations_with(self.parent_scope(), !self.inherit);
                self.b.start_element(name, decls, None)?;
                if self.keep_copy_types {
                    self.b.copy_of(node, true);
                }
                for a in node.attributes() {
                    let (n, v, id) = copied_attribute(&a);
                    let declared = if id {
                        AttributeType::Id
                    } else {
                        AttributeType::Cdata
                    };
                    self.b.attribute(n, &v, declared, None)?;
                    if self.keep_copy_types {
                        self.b.copy_of(&a, false);
                    }
                }
                self.scopes.push(scope);
                let r = node.children().try_for_each(|c| self.copy(&c));
                self.scopes.pop();
                r?;
                self.b.end()
            }
            NodeKind::Text => {
                self.b.text(&node.string_value(), None);
                Ok(())
            }
            NodeKind::Comment => self.b.comment(&node.string_value(), None),
            NodeKind::ProcessingInstruction => {
                let target = node.name().map(|n| n.local_name().to_owned());
                self.b.processing_instruction(
                    target.as_deref().unwrap_or(""),
                    &node.string_value(),
                    None,
                )
            }
            // The evaluator turns attributes into their own primitives, and
            // namespace nodes cannot be inserted.
            NodeKind::Attribute | NodeKind::Namespace => Ok(()),
        }
    }
}

fn copied_attribute(node: &NodeHandle) -> (QName, String, bool) {
    let name = node.name().unwrap_or_else(|| QName::local("_"));
    let id = node.is_id() || (name.local_name() == "id" && name.namespace() == Some(XML_NS));
    (name, node.string_value(), id)
}
