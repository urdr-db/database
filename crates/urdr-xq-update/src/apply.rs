//! Applying a pending update list to in-memory trees (`upd:applyUpdates`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use urdr_xdm::{NodeHandle, NodeKey, NodeKind, QName, TreeSource};
use urdr_xml_parse::{AttributeType, Tree, TreeBuilder, XmlError};

use crate::error::UpdateError;
use crate::pul::{NodeEdits, PendingUpdates, TreeEdits};

/// A namespace binding, `(prefix, uri)`.
type Binding = (Arc<str>, Arc<str>);

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

/// The outcome of [`apply`]: the next version of every changed tree.
#[derive(Debug, Clone, Default)]
pub struct Applied {
    /// `(old root, new root)` for each changed tree, in the order the list
    /// first touched them.
    pub trees: Vec<(NodeHandle, NodeHandle)>,
}

impl Applied {
    /// The new root that replaces `old`, a root of a changed tree.
    #[must_use]
    pub fn new_root(&self, old: &NodeHandle) -> Option<&NodeHandle> {
        self.trees.iter().find(|(o, _)| o == old).map(|(_, n)| n)
    }
}

/// Checks `pul` ([`PendingUpdates::check`]) and builds the changed version
/// of every tree it touches. `fn:put` primitives are left to the caller.
///
/// # Errors
/// The first conflict, or `XUDY0021` if a change would give an element two
/// attributes of one name.
pub fn apply(pul: &PendingUpdates) -> Result<Applied, UpdateError> {
    pul.check()?;
    let mut out = Applied::default();
    for edits in pul.edits() {
        let tree = rebuild(&edits)?;
        let root = tree.root_handle();
        out.trees.push((edits.root, root));
    }
    Ok(out)
}

/// Builds the changed version of one tree.
///
/// # Errors
/// `XUDY0021` for two attributes of one name on an element, or `XUDY0021`
/// if the tree grows past the in-memory limit.
pub fn rebuild(edits: &TreeEdits) -> Result<Arc<Tree>, UpdateError> {
    let src: &dyn TreeSource = &**edits.root.tree();
    let root = edits.root.key();
    let builder = match src.document_uri(root) {
        Some(uri) => TreeBuilder::fragment().with_document_uri(Some(&uri)),
        None => TreeBuilder::fragment().with_base_uri(src.base_uri(root).as_deref()),
    };
    let mut r = Rebuild {
        src,
        edits: &edits.nodes,
        b: builder,
        scopes: vec![Scope::default()],
    };
    r.root(root)?;
    r.b.finish().map_err(xml)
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
    /// results (prefixes other than the default cannot be undeclared, so
    /// the result keeps them).
    fn declarations(&self, parent: &Scope) -> (Vec<Binding>, Scope) {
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
        if parent.0.contains_key("") && !self.0.contains_key("") {
            decls.push((Arc::from(""), Arc::from("")));
            next.0.remove("");
        }
        decls.sort();
        (decls, next)
    }
}

struct Rebuild<'a> {
    src: &'a dyn TreeSource,
    edits: &'a HashMap<NodeKey, NodeEdits>,
    b: TreeBuilder,
    scopes: Vec<Scope>,
}

impl Rebuild<'_> {
    fn edits(&self, key: NodeKey) -> Option<&NodeEdits> {
        self.edits.get(&key)
    }

    fn root(&mut self, key: NodeKey) -> Result<(), UpdateError> {
        let src = self.src;
        match src.kind(key) {
            NodeKind::Document => {
                self.b.start_document().map_err(xml)?;
                self.children(key)?;
                self.b.end().map_err(xml)
            }
            NodeKind::Element => self.element(key),
            NodeKind::Attribute => {
                let (name, value) = self.attribute_parts(key);
                self.b.attribute(name, &value).map_err(xml)
            }
            NodeKind::Text => {
                let value = self.value(key);
                self.b.text_root(&value).map_err(xml)
            }
            NodeKind::Comment => {
                let value = self.value(key);
                self.b.comment(&value).map_err(xml)
            }
            NodeKind::ProcessingInstruction => {
                let (target, value) = self.pi_parts(key);
                self.b.processing_instruction(&target, &value).map_err(xml)
            }
            NodeKind::Namespace => {
                let prefix = src.name(key).map(|n| n.local_name().to_owned());
                self.b
                    .namespace(prefix.as_deref().unwrap_or(""), &src.string_value(key))
                    .map_err(xml)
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
                self.b.text(&v);
                Ok(())
            }
            NodeKind::Comment => {
                let v = self.value(key);
                self.b.comment(&v).map_err(xml)
            }
            NodeKind::ProcessingInstruction => {
                let (t, v) = self.pi_parts(key);
                self.b.processing_instruction(&t, &v).map_err(xml)
            }
            // Not children.
            NodeKind::Document | NodeKind::Attribute | NodeKind::Namespace => Ok(()),
        }
    }

    fn children(&mut self, key: NodeKey) -> Result<(), UpdateError> {
        let e = self.edits(key).cloned().unwrap_or_default();
        if let Some(text) = &e.content {
            self.b.text(text);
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

    fn element(&mut self, key: NodeKey) -> Result<(), UpdateError> {
        let src = self.src;
        let e = self.edits(key).cloned().unwrap_or_default();
        let name = self.name(key).unwrap_or_else(|| QName::local("_"));
        // The attributes the element ends up with, and the bindings their
        // names and the element's need.
        let mut attributes: Vec<(QName, String, bool)> = Vec::new();
        let mut attr = src.first_attribute(key);
        while let Some(a) = attr {
            let ae = self.edits(a).cloned().unwrap_or_default();
            match &ae.replace {
                Some(r) => {
                    for n in r {
                        attributes.push(copied_attribute(n));
                    }
                }
                None if ae.delete => {}
                None => {
                    let (n, v) = self.attribute_parts(a);
                    attributes.push((n, v, src.is_id(a)));
                }
            }
            attr = src.next_attribute(a);
        }
        for n in &e.attributes {
            attributes.push(copied_attribute(n));
        }
        let mut seen = HashSet::new();
        for (n, _, _) in &attributes {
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
        let mut wanted = Scope::of(src.in_scope_namespaces(key));
        if e.rename.is_some() {
            if let Some(old) = src.name(key) {
                // The old name's binding goes unless something else uses it.
                if let Some(p) = old.prefix().filter(|p| !p.is_empty())
                    && !attributes.iter().any(|(n, _, _)| n.prefix() == Some(p))
                    && name.prefix() != Some(p)
                    && !self.parent_scope().0.contains_key(p)
                {
                    wanted.0.remove(p);
                }
            }
        }
        wanted.bind(&name);
        for (n, _, _) in &attributes {
            if n.namespace().is_some_and(|u| !u.is_empty()) {
                wanted.bind(n);
            }
        }
        let (decls, scope) = wanted.declarations(self.parent_scope());
        self.b.start_element(name, decls).map_err(xml)?;
        for (n, v, id) in attributes {
            let declared = if id {
                AttributeType::Id
            } else {
                AttributeType::Cdata
            };
            self.b.typed_attribute(n, &v, declared).map_err(xml)?;
        }
        self.scopes.push(scope);
        let r = self.children(key);
        self.scopes.pop();
        r?;
        self.b.end().map_err(xml)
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

    /// Copies a node from any tree, with its in-scope namespaces
    /// (`copy-namespaces preserve, inherit`).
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
                let mut wanted = self.parent_scope().clone();
                for (p, u) in Scope::of(node.tree().in_scope_namespaces(node.key())).0 {
                    wanted.0.insert(p, u);
                }
                wanted.bind(&name);
                let (decls, scope) = wanted.declarations(self.parent_scope());
                self.b.start_element(name, decls).map_err(xml)?;
                for a in node.attributes() {
                    let (n, v, id) = copied_attribute(&a);
                    let declared = if id {
                        AttributeType::Id
                    } else {
                        AttributeType::Cdata
                    };
                    self.b.typed_attribute(n, &v, declared).map_err(xml)?;
                }
                self.scopes.push(scope);
                let r = node.children().try_for_each(|c| self.copy(&c));
                self.scopes.pop();
                r?;
                self.b.end().map_err(xml)
            }
            NodeKind::Text => {
                self.b.text(&node.string_value());
                Ok(())
            }
            NodeKind::Comment => self.b.comment(&node.string_value()).map_err(xml),
            NodeKind::ProcessingInstruction => {
                let target = node.name().map(|n| n.local_name().to_owned());
                self.b
                    .processing_instruction(target.as_deref().unwrap_or(""), &node.string_value())
                    .map_err(xml)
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
