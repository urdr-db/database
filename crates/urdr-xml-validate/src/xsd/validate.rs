//! Validating documents against a schema (SA-03).
//!
//! This first part validates elements and attributes against the
//! declarations [`load`](super::load) reads, content models of sequences,
//! choices, all groups and wildcards, simple values, `xsi:nil`, ID and
//! IDREF, identity constraints, `xsi:type`, substitution groups and
//! assertions (through the schema's compiled XPath, SA-09). A
//! construct an instance uses that this version cannot check (schema
//! location hints, for one) is reported as
//! [`ValidationErrorKind::Unsupported`], never silently skipped, except
//! inside content that already failed its model: after such an error the
//! validator goes on through the element's children to report every
//! other error in one pass, and what it cannot check there changes
//! nothing, as the document is invalid either way.
//!
//! The result is a new tree over the same nodes that carries what
//! validation found: a type annotation, a typed value, `nilled`, `is-id`
//! and `is-idrefs` per node (decision `type-annotations`). Its nodes are
//! new nodes, with a tree identifier of their own, as `validate` in
//! XQuery requires.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use urdr_xdm::{
    AtomicType, AtomicValue, Item, NodeHandle, NodeKey, NodeKind, QName, Sequence, TreeId,
    TreeMark, TreeSource, TypeAnnotation,
};

use super::components::{
    AttributeUse, Category, ComplexType, ConstraintId, Content, Derivation, ElementDecl, ElementId,
    IdentityConstraint, Name, Particle, Process, Schema, Term, TypeId, TypeKind, TypeRef,
    ValueConstraint, Wildcard, WildcardId,
};
use super::content::{Matched, Nfa, all_group};
use super::error::{ValidationError, ValidationErrorKind};
use super::identity::{self, Selected};
use super::read::XSI_NAMESPACE;
use super::read::same_values;
use super::simple::{self, Scope};

/// Validates a document or element node against `schema`, strictly, from
/// the global declaration of its (document) element.
///
/// Returns the root of the validated tree: the node itself, as a new node
/// whose descendants carry their types.
///
/// # Errors
/// Every validation error found, each with the constraint it breaks
/// (`cvc-...`) and the path of the node; or
/// [`ValidationErrorKind::Unsupported`] errors for what this version cannot
/// validate yet.
pub fn validate(schema: &Schema, node: &NodeHandle) -> Result<NodeHandle, Vec<ValidationError>> {
    validate_with(schema, node, ValidationMode::Strict)
}

/// Validates a document or element node against `schema` as [`validate`]
/// does, starting as `mode` says. An attribute node is validated on its
/// own, as XSLT validates the attributes it constructs: against the type
/// `mode` names, or its global declaration (`Strict`, required; `Lax`, if
/// there is one); ID and IDREF values are not checked across nodes.
///
/// # Errors
/// As [`validate`].
pub fn validate_with(
    schema: &Schema,
    node: &NodeHandle,
    mode: ValidationMode,
) -> Result<NodeHandle, Vec<ValidationError>> {
    run(schema, node, mode, true)
}

/// Validates a node as XSLT validates the nodes its instructions
/// construct (XSLT 3.0, section 25.4) and as XQuery's `validate` and
/// update revalidation validate (decision `validate-idrefs`): as
/// [`validate_with`] does, except that IDs and IDREFs are checked against
/// each other (cvc-id) only when `node` is a document node. An element
/// validated on its own may refer to IDs outside it.
///
/// # Errors
/// As [`validate`].
pub fn validate_constructed(
    schema: &Schema,
    node: &NodeHandle,
    mode: ValidationMode,
) -> Result<NodeHandle, Vec<ValidationError>> {
    run(schema, node, mode, node.kind() == NodeKind::Document)
}

fn run(
    schema: &Schema,
    node: &NodeHandle,
    mode: ValidationMode,
    check_ids: bool,
) -> Result<NodeHandle, Vec<ValidationError>> {
    let mut v = Validator {
        check_ids,
        schema,
        info: HashMap::new(),
        errors: Vec::new(),
        ids: HashMap::new(),
        idrefs: Vec::new(),
        hints: has_hints_below(node, schema),
        defaulted: Vec::new(),
        element_kinds: HashMap::new(),
        skipped_nodes: HashSet::new(),
        recovering: 0,
        tables: Vec::new(),
        asserted: Vec::new(),
        inherited: Vec::new(),
        root_type: match mode {
            ValidationMode::Type(t) => Some(t),
            ValidationMode::Strict | ValidationMode::Lax => None,
        },
        element_only: HashSet::new(),
        referenced: schema
            .identity_constraints
            .iter()
            .filter_map(|c| match c.category {
                Category::KeyRef(t) => Some(t),
                _ => None,
            })
            .collect(),
    };
    let element = match node.kind() {
        NodeKind::Document => {
            let mut elements = node.children().filter(|c| c.kind() == NodeKind::Element);
            match (elements.next(), elements.next()) {
                (Some(e), None) => e,
                _ => {
                    v.error(node, "cvc-elt.1", "the document has no single element");
                    return Err(v.errors);
                }
            }
        }
        NodeKind::Element => node.clone(),
        // An attribute on its own (XSLT 3.0, section 25.4.2): against
        // its type, or its global declaration (strict), or that if
        // there is one (lax).
        NodeKind::Attribute => {
            v.lone_attribute(node, mode);
            if !v.errors.is_empty() {
                return Err(v.errors);
            }
            let inner = Arc::clone(node.tree());
            let added = Added::new(&inner, Vec::new());
            let tree: Arc<dyn TreeSource> = Arc::new(ValidatedTree {
                mark: TreeMark::fresh(),
                inner,
                info: std::mem::take(&mut v.info),
                added,
                element_only: HashSet::new(),
            });
            return Ok(NodeHandle::new(tree, node.key()));
        }
        _ => {
            v.error(
                node,
                "cvc-elt.1",
                "only documents, elements and attributes are validated",
            );
            return Err(v.errors);
        }
    };
    let name = expanded(&element);
    match schema.element(&name.0, &name.1) {
        _ if v.root_type.is_some() => v.element_as(&element, None),
        Some(decl) => v.element(&element, decl),
        // The root may be validated by its xsi:type alone.
        None if has_xsi_type(&element) => v.element_as(&element, None),
        // Or by a schema its location hints name.
        None if v.hints && has_location_hints(&element) => {
            v.unsupported(&element, "schema location hints are not followed yet");
        }
        None if mode == ValidationMode::Lax => v.any_content_unknown(&element),
        None => v.error(
            &element,
            "cvc-elt.1",
            format!("no global element declaration for {}", show(&element)),
        ),
    }
    for (node, id) in std::mem::take(&mut v.idrefs) {
        if v.check_ids && !v.ids.contains_key(&id) {
            v.error(
                &node,
                "cvc-id.1",
                format!("no element or attribute has the ID '{id}'"),
            );
        }
    }
    if !v.errors.is_empty() {
        return Err(v.errors);
    }
    let inner = Arc::clone(node.tree());
    let added = Added::new(&inner, std::mem::take(&mut v.defaulted));
    let tree: Arc<dyn TreeSource> = Arc::new(ValidatedTree {
        mark: TreeMark::fresh(),
        inner,
        info: std::mem::take(&mut v.info),
        added,
        element_only: std::mem::take(&mut v.element_only),
    });
    v.assertions(&tree);
    if !v.errors.is_empty() {
        return Err(v.errors);
    }
    Ok(NodeHandle::new(tree, node.key()))
}

/// The tree an assertion sees (§3.13.4.1): an element of a validated
/// tree with its attributes and descendants, as a tree of its own whose
/// root is the element. It has no parent, no siblings and no document.
/// The element itself, whose validation the assertion is part of, has the
/// type `xs:anyType` and an untyped value; its attributes and descendants
/// keep their types. Comments and processing instructions are left out, as
/// by default (bug 13935).
struct Subtree {
    mark: TreeMark,
    inner: Arc<dyn TreeSource>,
    root: NodeKey,
    /// For the tree a type alternative's test sees (§3.12.4): the
    /// element's attributes, its own and those it inherits, untyped; the
    /// element has no children then.
    childless: Option<Vec<NodeKey>>,
}

impl fmt::Debug for Subtree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Subtree({:?})", self.mark.id())
    }
}

impl Subtree {
    /// `node` or its first following sibling that is neither a comment
    /// nor a processing instruction.
    fn visible(&self, mut node: Option<NodeKey>) -> Option<NodeKey> {
        while let Some(n) = node {
            if !matches!(
                self.inner.kind(n),
                NodeKind::Comment | NodeKind::ProcessingInstruction
            ) {
                return Some(n);
            }
            node = self.inner.next_sibling(n);
        }
        None
    }
}

impl TreeSource for Subtree {
    fn tree_id(&self) -> TreeId {
        self.mark.id()
    }

    fn place(&self) -> Option<&urdr_xdm::Place> {
        self.mark.place()
    }

    fn root(&self) -> NodeKey {
        self.root
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        self.inner.kind(node)
    }

    fn name(&self, node: NodeKey) -> Option<QName> {
        self.inner.name(node)
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        if node == self.root {
            return None;
        }
        if self.childless.is_some() {
            return Some(self.root);
        }
        self.inner.parent(node)
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        if self.childless.is_some() && node == self.root {
            return None;
        }
        self.visible(self.inner.first_child(node))
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        if node == self.root {
            return None;
        }
        self.visible(self.inner.next_sibling(node))
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        match &self.childless {
            Some(list) if node == self.root => list.first().copied(),
            Some(_) => None,
            None => self.inner.first_attribute(node),
        }
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        match &self.childless {
            Some(list) => {
                let i = list.iter().position(|k| *k == node)?;
                list.get(i + 1).copied()
            }
            None => self.inner.next_attribute(node),
        }
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        self.inner.in_scope_namespaces(node)
    }

    fn each_in_scope_namespace(&self, node: NodeKey, visit: &mut dyn FnMut(&str, &str) -> bool) {
        self.inner.each_in_scope_namespace(node, visit);
    }

    fn string_value(&self, node: NodeKey) -> String {
        if self.childless.is_some() && node == self.root {
            return String::new();
        }
        self.inner.string_value(node)
    }

    fn base_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.inner.base_uri(node)
    }

    fn document_uri(&self, _node: NodeKey) -> Option<Arc<str>> {
        None
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        self.inner.compare(a, b)
    }

    fn type_annotation(&self, node: NodeKey) -> Option<TypeAnnotation> {
        if self.childless.is_some() {
            return Some(match self.inner.kind(node) {
                NodeKind::Attribute => TypeAnnotation::Atomic(AtomicType::UntypedAtomic),
                _ => TypeAnnotation::Untyped,
            });
        }
        if node == self.root {
            return Some(TypeAnnotation::AnyType);
        }
        self.inner.type_annotation(node)
    }

    fn typed_value(&self, node: NodeKey) -> Option<Vec<AtomicValue>> {
        if self.childless.is_some() || node == self.root {
            return Some(vec![AtomicValue::untyped(self.string_value(node))]);
        }
        self.inner.typed_value(node)
    }

    fn nilled(&self, node: NodeKey) -> Option<bool> {
        if self.childless.is_some() {
            return Some(false);
        }
        self.inner.nilled(node)
    }

    fn is_id(&self, node: NodeKey) -> bool {
        self.childless.is_none() && node != self.root && self.inner.is_id(node)
    }

    fn is_idrefs(&self, node: NodeKey) -> bool {
        self.childless.is_none() && node != self.root && self.inner.is_idrefs(node)
    }

    fn escaping_disabled(&self, node: NodeKey) -> bool {
        self.inner.escaping_disabled(node)
    }
}

/// What validation found about one node.
#[derive(Debug, Clone)]
struct NodeInfo {
    annotation: TypeAnnotation,
    /// `None`: the node has no typed value (element-only content).
    typed: Option<Vec<AtomicValue>>,
    nilled: bool,
    is_id: bool,
    is_idrefs: bool,
}

struct Validator<'s> {
    schema: &'s Schema,
    info: HashMap<NodeKey, NodeInfo>,
    errors: Vec<ValidationError>,
    /// Whether IDs and IDREFs are checked against each other (cvc-id).
    check_ids: bool,
    /// IDs and the element each belongs to.
    ids: HashMap<String, Option<NodeKey>>,
    /// IDREF values and where they occur, checked once every ID is known.
    idrefs: Vec<(NodeHandle, String)>,
    /// Whether the document has schema location hints, which could
    /// declare what a wildcard matches.
    hints: bool,
    /// Attributes validation adds from defaults: for each, its element.
    defaulted: Vec<(NodeKey, Defaulted)>,
    /// For each element validated against a declaration: whether its
    /// type is simple (or has simple content), and whether the
    /// declaration is nillable, for identity constraints' fields.
    element_kinds: HashMap<NodeKey, (bool, bool)>,
    /// Elements a `skip` wildcard matched, and those in them: no identity
    /// constraint applies to them.
    skipped_nodes: HashSet<NodeKey>,
    /// Above zero while the children of an element whose content did not
    /// fit its model are checked for more errors ([`Self::recover`]).
    recovering: usize,
    /// The key and unique constraint tables gathered below each element
    /// being validated, innermost last.
    tables: Vec<Tables>,
    /// The constraints some keyref refers to, whose tables go up the tree.
    referenced: HashSet<ConstraintId>,
    /// Elements whose type has assertions, with the type and `$value`
    /// (§3.13.4.1): checked on the validated tree once it is built.
    asserted: Vec<(NodeHandle, TypeId, Sequence)>,
    /// The inheritable attributes of the elements being validated,
    /// outermost first, for type alternatives below them (§3.3.5.6).
    inherited: Vec<(Name, NodeKey)>,
    /// The type the root element is validated against
    /// ([`ValidationMode::Type`]), until it is used.
    root_type: Option<TypeRef>,
    /// Elements validated against a type with element-only content: the
    /// validated tree leaves out their text children, which can only be
    /// whitespace.
    element_only: HashSet<NodeKey>,
}

/// How [`validate_with`] starts: the validation modes of XQuery's
/// `validate` expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationMode {
    /// The element must have a global declaration (or an `xsi:type`).
    Strict,
    /// An element without a declaration is `xs:anyType`, its content
    /// validated laxly.
    Lax,
    /// The element is validated against this type, as if it had it as
    /// its `xsi:type`.
    Type(TypeRef),
}

/// Key and unique constraint tables, by constraint.
type Tables = HashMap<ConstraintId, Table>;

/// The key-sequences of a constraint's elements (§3.11.5): each with the
/// element it belongs to, found by a fingerprint of its values.
#[derive(Debug, Default)]
struct Table {
    entries: Vec<Entry>,
    index: HashMap<String, Vec<usize>>,
}

#[derive(Debug, Clone)]
struct Entry {
    key: Vec<Vec<AtomicValue>>,
    fingerprint: String,
    node: NodeKey,
    /// Two elements below have this key-sequence, so neither counts.
    conflict: bool,
}

impl Table {
    /// The entry whose key-sequence equals this one's.
    fn find(&self, e: &Entry) -> Option<usize> {
        self.index.get(&e.fingerprint)?.iter().copied().find(|i| {
            let other = &self.entries[*i];
            other.key.len() == e.key.len()
                && other.key.iter().zip(&e.key).all(|(a, b)| same_values(a, b))
        })
    }

    fn push(&mut self, e: Entry) {
        self.index
            .entry(e.fingerprint.clone())
            .or_default()
            .push(self.entries.len());
        self.entries.push(e);
    }
}

/// An attribute that validation adds to an element from a default or
/// fixed value.
#[derive(Debug, Clone)]
struct Defaulted {
    name: QName,
    value: String,
    info: NodeInfo,
    /// The namespace binding the attribute's element gets with it, when
    /// the element had no prefix for the attribute's namespace.
    declares: Option<Binding>,
}

/// Whether an element at or below `node` has a schema location hint for
/// a namespace `schema` has no component of. A hint for a namespace the
/// schema has names a schema the validator has already, so not following
/// it loses nothing.
fn has_hints_below(node: &NodeHandle, schema: &Schema) -> bool {
    let mut stack = vec![node.clone()];
    while let Some(n) = stack.pop() {
        if n.kind() == NodeKind::Element
            && hinted_namespaces(&n)
                .iter()
                .any(|ns| !schema.has_namespace(ns))
        {
            return true;
        }
        stack.extend(
            n.children()
                .filter(|c| matches!(c.kind(), NodeKind::Element | NodeKind::Document)),
        );
    }
    false
}

fn expanded(node: &NodeHandle) -> Name {
    let n = node.name();
    let ns = n.as_ref().and_then(QName::namespace).unwrap_or("");
    let local = n.as_ref().map_or("", QName::local_name);
    (Arc::from(ns), Arc::from(local))
}

/// The namespaces the schema location hints on `node` name: the first of
/// each pair in `xsi:schemaLocation`, and no namespace for
/// `xsi:noNamespaceSchemaLocation`.
fn hinted_namespaces(node: &NodeHandle) -> Vec<String> {
    let mut out = Vec::new();
    for a in node.attributes() {
        let (ns, local) = expanded(&a);
        if &*ns != XSI_NAMESPACE {
            continue;
        }
        match &*local {
            "schemaLocation" => out.extend(
                a.string_value()
                    .split_ascii_whitespace()
                    .step_by(2)
                    .map(str::to_owned),
            ),
            "noNamespaceSchemaLocation" => out.push(String::new()),
            _ => {}
        }
    }
    out
}

fn has_location_hints(node: &NodeHandle) -> bool {
    node.attributes().any(|a| {
        let (ns, local) = expanded(&a);
        &*ns == XSI_NAMESPACE && matches!(&*local, "schemaLocation" | "noNamespaceSchemaLocation")
    })
}

fn has_xsi_type(node: &NodeHandle) -> bool {
    node.attributes()
        .any(|a| expanded(&a) == (Arc::from(XSI_NAMESPACE), Arc::from("type")))
}

fn show_name(n: &Name) -> String {
    if n.0.is_empty() {
        n.1.to_string()
    } else {
        format!("Q{{{}}}{}", n.0, n.1)
    }
}

fn show(node: &NodeHandle) -> String {
    node.name().map(|n| n.to_string()).unwrap_or_default()
}

/// The path of a node, for error messages: `/a[1]/b[2]/@c`. Each element
/// step has its position among the siblings of the same name, so that an
/// editor can find the node in the text.
fn path(node: &NodeHandle) -> String {
    let mut steps = Vec::new();
    let mut n = Some(node.clone());
    while let Some(cur) = n {
        match cur.kind() {
            NodeKind::Element => {
                let name = cur.name();
                let position = cur.parent().map_or(1, |p| {
                    p.children()
                        .take_while(|c| *c != cur)
                        .filter(|c| c.kind() == NodeKind::Element && c.name() == name)
                        .count()
                        + 1
                });
                steps.push(format!("{}[{position}]", show(&cur)));
            }
            NodeKind::Attribute => steps.push(format!("@{}", show(&cur))),
            _ => {}
        }
        n = cur.parent();
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

impl Validator<'_> {
    /// Runs the assertions of complex types (cvc-assertion): each on a
    /// tree of the element's validated subtree alone, so it sees the
    /// element's typed descendants and nothing outside them.
    fn assertions(&mut self, tree: &Arc<dyn TreeSource>) {
        for (node, t, value) in std::mem::take(&mut self.asserted) {
            let TypeKind::Complex(ct) = &self.schema.type_def(t).kind else {
                continue;
            };
            let root: Arc<dyn TreeSource> = Arc::new(Subtree {
                mark: TreeMark::fresh(),
                inner: Arc::clone(tree),
                root: node.key(),
                childless: None,
            });
            let item = Item::Node(NodeHandle::new(root, node.key()));
            for a in &ct.assertions {
                if !simple::assertion_holds(a, Some(&item), value.clone()) {
                    self.error(
                        &node,
                        "cvc-assertion",
                        format!("{} fails the assertion {}", show(&node), a.test),
                    );
                }
            }
        }
    }

    /// The string value `node` has in the validated tree, which leaves
    /// out the whitespace between the children of element-only content
    /// already validated below it.
    fn content_string(&self, node: &NodeHandle) -> String {
        stripped_string_value(node.tree().as_ref(), node.key(), &self.element_only)
    }

    fn error(&mut self, node: &NodeHandle, constraint: &'static str, message: impl Into<String>) {
        self.errors.push(ValidationError {
            kind: ValidationErrorKind::Invalid(constraint),
            path: path(node),
            message: message.into(),
        });
    }

    fn unsupported(&mut self, node: &NodeHandle, message: impl Into<String>) {
        // Content that already failed its model is checked only to find
        // more errors; what the validator cannot check there changes
        // nothing, as the document is invalid either way.
        if self.recovering > 0 {
            return;
        }
        self.errors.push(ValidationError {
            kind: ValidationErrorKind::Unsupported,
            path: path(node),
            message: message.into(),
        });
    }

    /// Validates an element against a declaration.
    fn element(&mut self, node: &NodeHandle, decl: ElementId) {
        self.element_as(node, Some(decl));
    }

    /// The type an element's `xsi:type` names (cvc-elt.4), checked against
    /// the declared type `declared` and the substitutions `blocked`: `Ok`
    /// with the type, or `Err` once the error is reported.
    /// Adds the attributes of `node` that are inheritable under its type
    /// `t` (by their attribute use, or their global declaration when a
    /// wildcard takes them) to those its descendants inherit.
    fn inherit(&mut self, node: &NodeHandle, t: TypeRef) {
        let TypeRef::Defined(id) = t else { return };
        let TypeKind::Complex(ct) = &self.schema.type_def(id).kind else {
            return;
        };
        for a in node.attributes() {
            let name = expanded(&a);
            let inheritable = match ct
                .attributes
                .iter()
                .find(|u| self.schema.attribute_decl(u.declaration).name == name)
            {
                Some(u) => u.inheritable,
                None => ct.attribute_wildcard.as_ref().is_some_and(|w| {
                    w.process != Process::Skip
                        && self
                            .schema
                            .lax_attribute_decl(&name)
                            .is_some_and(|d| self.schema.attribute_decl(d).inheritable)
                }),
            };
            if inheritable {
                self.inherited.push((name, a.key()));
            }
        }
    }

    /// The type an element's type table selects (§3.12.4): that of the
    /// first alternative whose test holds on the element and its
    /// attributes alone, else the default alternative's, else the declared
    /// type. A test that raises an error does not hold.
    fn selected_type(&self, node: &NodeHandle, decl: &ElementDecl) -> TypeRef {
        if decl.alternatives.is_empty() {
            return decl.type_def;
        }
        // The element's own attributes, then those it inherits that it
        // does not have itself, the nearest ancestor's first.
        let mut attributes: Vec<NodeKey> = Vec::new();
        let mut names: HashSet<Name> = HashSet::new();
        for a in node.attributes() {
            names.insert(expanded(&a));
            attributes.push(a.key());
        }
        for (name, key) in self.inherited.iter().rev() {
            if names.insert(name.clone()) {
                attributes.push(*key);
            }
        }
        let tree: Arc<dyn TreeSource> = Arc::new(Subtree {
            mark: TreeMark::fresh(),
            inner: Arc::clone(node.tree()),
            root: node.key(),
            childless: Some(attributes),
        });
        let item = Item::Node(NodeHandle::new(tree, node.key()));
        decl.alternatives
            .iter()
            .find(|a| match &a.test {
                Some(test) => simple::assertion_holds(test, Some(&item), Sequence::empty()),
                None => true,
            })
            .map_or(decl.type_def, |a| a.type_def)
    }

    fn local_type(
        &mut self,
        node: &NodeHandle,
        declared: Option<TypeRef>,
        blocked: &[&'static str],
    ) -> Result<Option<TypeRef>, ()> {
        let Some(a) = node.attributes().find(|a| {
            let n = expanded(a);
            &*n.0 == XSI_NAMESPACE && &*n.1 == "type"
        }) else {
            return Ok(None);
        };
        let value = a.string_value();
        let value = value.trim_matches([' ', '\t', '\n', '\r']);
        let (prefix, local) = value.split_once(':').unwrap_or(("", value));
        let scope = Scope::of(node);
        let ns = scope
            .0
            .iter()
            .find(|(p, _)| &**p == prefix)
            .map(|(_, u)| u.clone());
        let ns = match ns {
            Some(ns) => ns,
            None if prefix.is_empty() => Arc::from(""),
            None => {
                self.error(
                    &a,
                    "cvc-elt.4.1",
                    format!("the prefix of xsi:type '{value}' is not declared"),
                );
                return Err(());
            }
        };
        if !is_ncname(local) || (!prefix.is_empty() && !is_ncname(prefix)) {
            self.error(&a, "cvc-elt.4.1", format!("'{value}' is not a QName"));
            return Err(());
        }
        let Some(t) = self.schema.type_named(&ns, local) else {
            if self.hints {
                self.unsupported(&a, "schema location hints are not followed yet");
            } else {
                self.error(
                    &a,
                    "cvc-elt.4.2",
                    format!("xsi:type names {value}, which is not a type of the schema"),
                );
            }
            return Err(());
        };
        if let Some(declared) = declared {
            let mut blocked: Vec<&'static str> = blocked
                .iter()
                .copied()
                .filter(|b| matches!(*b, "extension" | "restriction"))
                .collect();
            if let TypeRef::Defined(id) = declared
                && let TypeKind::Complex(ct) = &self.schema.type_def(id).kind
            {
                blocked.extend(ct.block.iter().copied());
            }
            if !self.schema.derives_avoiding(t, declared, &blocked) {
                self.error(
                    &a,
                    "cvc-elt.4.3",
                    format!(
                        "xsi:type {value} is not a type derived from the declared type that may replace it"
                    ),
                );
                return Err(());
            }
        }
        Ok(Some(t))
    }

    /// The type an element's `xsi:type` names, if it names one of the
    /// schema; errors are reported when the element is validated.
    fn quiet_xsi_type(&self, node: &NodeHandle) -> Option<TypeRef> {
        let a = node.attributes().find(|a| {
            let n = expanded(a);
            &*n.0 == XSI_NAMESPACE && &*n.1 == "type"
        })?;
        let value = a.string_value();
        let value = value.trim_matches([' ', '\t', '\n', '\r']);
        let (prefix, local) = value.split_once(':').unwrap_or(("", value));
        let scope = Scope::of(node);
        let ns = match scope.0.iter().find(|(p, _)| &**p == prefix) {
            Some((_, u)) => u.clone(),
            None if prefix.is_empty() => Arc::from(""),
            None => return None,
        };
        self.schema.type_named(&ns, local)
    }

    /// The type of an element's values: `Some(Some(simple type))` for
    /// simple content, `Some(None)` for mixed content (strings), `None` for
    /// content that cannot hold a value.
    fn value_type(&self, t: TypeRef) -> Option<Option<TypeRef>> {
        match t {
            TypeRef::AnyType => Some(None),
            TypeRef::Defined(id) => match &self.schema.type_def(id).kind {
                TypeKind::Simple(_) => Some(Some(t)),
                TypeKind::Complex(ct) => match &ct.content {
                    Content::Simple(st) => Some(Some(*st)),
                    Content::Elements { mixed: true, .. } | Content::Any => Some(None),
                    _ => None,
                },
            },
            _ => Some(Some(t)),
        }
    }

    /// Validates an element against a declaration, or against its
    /// `xsi:type` alone when there is none.
    fn element_as(&mut self, node: &NodeHandle, decl_id: Option<ElementId>) {
        let decl = decl_id.map(|d| self.schema.element_decl(d));
        if let Some(d) = decl
            && d.is_abstract
        {
            self.error(
                node,
                "cvc-elt.2",
                format!("{} is declared abstract", show(node)),
            );
            return;
        }
        // The type its type table selects, if any, else the declared one
        // (§3.12.4); or the type the caller gives the root.
        let declared = decl
            .map(|d| self.selected_type(node, d))
            .or_else(|| self.root_type.take());
        let blocked: &[&'static str] = decl.map_or(&[], |d| d.block.as_slice());
        let mut local_constraint: Option<ValueConstraint> = None;
        let t = match self.local_type(node, declared, blocked) {
            Ok(t) => t.or(declared),
            Err(()) => return,
        };
        let t = match t {
            Some(t) => {
                // The declaration's value must be a value of the local
                // type too (cvc-elt.5.1.1), and is typed by it.
                if let Some(c) = decl.and_then(|d| d.value.as_ref())
                    && Some(t) != decl.map(|d| d.type_def)
                {
                    let values = match self.value_type(t) {
                        Some(Some(st)) => {
                            simple::value(self.schema, st, &c.lexical, &Scope::of(node))
                        }
                        Some(None) => Ok(vec![AtomicValue::untyped(c.lexical.clone())]),
                        None => Err(("cvc-elt.5.1.1", String::new())),
                    };
                    match values {
                        Ok(values) => {
                            local_constraint = Some(ValueConstraint {
                                fixed: c.fixed,
                                lexical: c.lexical.clone(),
                                values,
                            });
                        }
                        Err(_) => {
                            self.error(
                                node,
                                "cvc-elt.5.1.1",
                                format!(
                                    "the declaration's value '{}' is not valid for the xsi:type",
                                    c.lexical
                                ),
                            );
                            return;
                        }
                    }
                }
                t
            }
            None => {
                self.any_content_unknown(node);
                return;
            }
        };
        if Some(t) == self.schema.type_named(urdr_xdm::XS_NAMESPACE, "error") {
            self.error(
                node,
                "cvc-type.1",
                format!("the type of {} is xs:error", show(node)),
            );
            return;
        }
        let nillable = decl.is_some_and(|d| d.nillable);
        let scope = Scope::of(node);

        let mut nil = false;
        let mut nil_attribute = false;
        for a in node.attributes() {
            let name = expanded(&a);
            if &*name.0 != XSI_NAMESPACE || &*name.1 != "nil" {
                continue;
            }
            nil_attribute = true;
            match a.string_value().trim() {
                "true" | "1" => nil = true,
                "false" | "0" => {}
                v => self.error(&a, "cvc-elt.3.1", format!("'{v}' is not a boolean")),
            }
        }
        self.tables.push(Tables::new());
        self.element_kinds
            .insert(node.key(), (simple_content(self.schema, t), nillable));
        // Without nillable, xsi:nil may not appear at all (cvc-elt.3.1).
        if nil_attribute && !nillable {
            self.error(
                node,
                "cvc-elt.3.1",
                "xsi:nil is used on an element that is not nillable",
            );
            nil = false;
        }

        let constraint = local_constraint
            .as_ref()
            .or_else(|| decl.and_then(|d| d.value.as_ref()));
        if nil && constraint.is_some_and(|c| c.fixed) {
            self.error(
                node,
                "cvc-elt.3.2.2",
                "an element with a fixed value cannot be nilled",
            );
        }
        let empty = !node
            .children()
            .any(|c| matches!(c.kind(), NodeKind::Element | NodeKind::Text));
        // An empty element takes its declaration's default or fixed value.
        let default = constraint.filter(|_| empty && !nil);

        let errors = self.errors.len();

        let annotation = self.schema.annotation(t);
        let inherited = self.inherited.len();
        self.inherit(node, t);
        let typed = match t {
            TypeRef::AnyType if nil => {
                self.any_attributes(node);
                self.nil_content(node);
                Some(Vec::new())
            }
            TypeRef::AnyType => {
                self.any_content(node);
                Some(match default {
                    Some(d) => d.values.clone(),
                    None => vec![AtomicValue::untyped(self.content_string(node))],
                })
            }
            TypeRef::AnySimpleType | TypeRef::Builtin(_) => {
                self.attributes(node, None, None);
                self.simple_element(node, t, nil, &scope, default)
            }
            TypeRef::Defined(id) => match &self.schema.type_def(id).kind {
                TypeKind::Simple(_) => {
                    self.attributes(node, None, None);
                    self.simple_element(node, t, nil, &scope, default)
                }
                TypeKind::Complex(ct) if ct.is_abstract => {
                    self.error(
                        node,
                        "cvc-type.2",
                        format!("the type of {} is abstract", show(node)),
                    );
                    None
                }
                TypeKind::Complex(ct) => self.complex_element(node, ct, nil, &scope, default),
            },
        };
        self.inherited.truncate(inherited);
        if let Some(c) = constraint.filter(|c| c.fixed && !empty && !nil)
            && self.errors.len() == errors
        {
            self.fixed_content(node, t, c, typed.as_deref());
        }
        let (is_id, is_idrefs) = if nil {
            (false, false)
        } else {
            id_kinds(typed.as_deref())
        };
        if !nil && let Some(values) = &typed {
            self.entities(node, values);
            self.ids_and_refs(node, values);
        }
        if let TypeRef::Defined(id) = t
            && let TypeKind::Complex(ct) = &self.schema.type_def(id).kind
            && !ct.assertions.is_empty()
        {
            let value = match (&ct.content, &typed) {
                (Content::Simple(_), Some(values)) if !nil => simple::values_sequence(values),
                _ => Sequence::empty(),
            };
            self.asserted.push((node.clone(), id, value));
        }
        self.info.insert(
            node.key(),
            NodeInfo {
                annotation,
                typed: if nil { Some(Vec::new()) } else { typed },
                nilled: nil,
                is_id,
                is_idrefs,
            },
        );
        let below = self.tables.pop().unwrap_or_default();
        let constraints: &[ConstraintId] = decl.map_or(&[], |d| d.identity_constraints.as_slice());
        let tables = self.identity(node, constraints, below);
        if let Some(parent) = self.tables.last_mut() {
            for (c, table) in tables {
                let into = parent.entry(c).or_default();
                for e in table.entries.into_iter().filter(|e| !e.conflict) {
                    match into.find(&e) {
                        Some(i) if into.entries[i].node != e.node => {
                            into.entries[i].conflict = true;
                        }
                        Some(_) => {}
                        None => into.push(e),
                    }
                }
            }
        }
    }

    /// Checks an element's identity constraints (cvc-identity-constraint)
    /// and gives the tables it passes up: its own key and unique
    /// constraints' and those from below that do not clash with them.
    fn identity(
        &mut self,
        node: &NodeHandle,
        constraints: &[ConstraintId],
        mut below: Tables,
    ) -> Tables {
        if constraints.is_empty() {
            return below;
        }
        let schema = self.schema;
        let mut own = Tables::new();
        // Key and unique constraints first, so that a keyref of the same
        // element sees them.
        for &c in constraints {
            let ic = schema.identity_constraint(c);
            let key = match ic.category {
                Category::Unique => false,
                Category::Key => true,
                Category::KeyRef(_) => continue,
            };
            let mut table = Table::default();
            for (target, e) in self.qualified(node, ic, key) {
                if table.find(&e).is_some() {
                    let (constraint, what) = if key {
                        ("cvc-identity-constraint.4.2.2", "key")
                    } else {
                        ("cvc-identity-constraint.4.1", "unique constraint")
                    };
                    self.error(
                        &target,
                        constraint,
                        format!(
                            "{} has the same value as another element for the {what} {}",
                            show(&target),
                            show_name(&ic.name)
                        ),
                    );
                    continue;
                }
                table.push(e);
            }
            own.insert(c, table);
        }
        for &c in constraints {
            let ic = schema.identity_constraint(c);
            let Category::KeyRef(refer) = ic.category else {
                continue;
            };
            for (target, e) in self.qualified(node, ic, false) {
                let found = |t: Option<&Table>| {
                    t.and_then(|t| t.find(&e))
                        .is_some_and(|i| t.is_some_and(|t| !t.entries[i].conflict))
                };
                if !found(own.get(&refer)) && !found(below.get(&refer)) {
                    self.error(
                        &target,
                        "cvc-identity-constraint.4.3",
                        format!(
                            "the value of {} for the keyref {} matches no {}",
                            show(&target),
                            show_name(&ic.name),
                            show_name(&schema.identity_constraint(refer).name)
                        ),
                    );
                }
            }
        }
        for (c, mut table) in own {
            if !self.referenced.contains(&c) {
                continue;
            }
            if let Some(from_below) = below.remove(&c) {
                for e in from_below.entries.into_iter().filter(|e| !e.conflict) {
                    if table.find(&e).is_none() {
                        table.push(e);
                    }
                }
            }
            below.insert(c, table);
        }
        below
    }

    /// The elements an identity constraint's selector selects below
    /// `node` that have a value for every field, each with its
    /// key-sequence. Reports fields that select more than one node or one
    /// without a simple type, and for a key elements without a value for
    /// every field.
    fn qualified(
        &mut self,
        node: &NodeHandle,
        ic: &IdentityConstraint,
        key: bool,
    ) -> Vec<(NodeHandle, Entry)> {
        let defaulted: Vec<(NodeKey, Name, usize)> = self
            .defaulted
            .iter()
            .enumerate()
            .map(|(i, (e, d))| {
                let ns = d.name.namespace().unwrap_or("");
                (*e, (Arc::from(ns), Arc::from(d.name.local_name())), i)
            })
            .collect();
        let added = |n: &NodeHandle| -> Vec<(Name, Selected)> {
            defaulted
                .iter()
                .filter(|(e, _, _)| *e == n.key())
                .map(|(_, name, i)| (name.clone(), Selected::Defaulted(n.clone(), *i)))
                .collect()
        };
        let mut out = Vec::new();
        for target in identity::select(&ic.selector, node, &added) {
            let Selected::Node(target) = target else {
                continue;
            };
            if target.kind() != NodeKind::Element || self.skipped_nodes.contains(&target.key()) {
                continue;
            }
            let mut values = Vec::with_capacity(ic.fields.len());
            for field in &ic.fields {
                let mut found = identity::select(field, &target, &added);
                found.retain(|s| match s {
                    Selected::Node(n) if n.kind() == NodeKind::Element => {
                        !self.skipped_nodes.contains(&n.key())
                    }
                    Selected::Node(n) => n
                        .parent()
                        .is_none_or(|p| !self.skipped_nodes.contains(&p.key())),
                    Selected::Defaulted(..) => true,
                });
                match found.as_slice() {
                    [] => break,
                    [one] => match self.field_value(one, key) {
                        Ok(Some(v)) => values.push(v),
                        Ok(None) => break,
                        Err((constraint, m)) => {
                            self.error(&target, constraint, m);
                            break;
                        }
                    },
                    _ => {
                        self.error(
                            &target,
                            "cvc-identity-constraint.3",
                            format!(
                                "a field of {} selects more than one node below {}",
                                show_name(&ic.name),
                                show(&target)
                            ),
                        );
                        break;
                    }
                }
            }
            if values.len() < ic.fields.len() {
                if key {
                    self.error(
                        &target,
                        "cvc-identity-constraint.4.2.1",
                        format!(
                            "{} has no value for every field of the key {}",
                            show(&target),
                            show_name(&ic.name)
                        ),
                    );
                }
                continue;
            }
            let fingerprint = values
                .iter()
                .map(|v| identity::fingerprint(v))
                .collect::<Vec<_>>()
                .join("\u{4}");
            out.push((
                target.clone(),
                Entry {
                    key: values,
                    fingerprint,
                    node: target.key(),
                    conflict: false,
                },
            ));
        }
        out
    }

    /// The value a field selects: `None` for a nilled element; an error
    /// for an element without a simple type, or for a key, one whose
    /// declaration is nillable.
    fn field_value(
        &self,
        s: &Selected,
        key: bool,
    ) -> Result<Option<Vec<AtomicValue>>, (&'static str, String)> {
        match s {
            Selected::Defaulted(_, i) => Ok(self.defaulted[*i].1.info.typed.clone()),
            Selected::Node(n) if n.kind() == NodeKind::Attribute => {
                match self.info.get(&n.key()).and_then(|i| i.typed.clone()) {
                    Some(v) => Ok(Some(v)),
                    None => Err((
                        "cvc-identity-constraint.3",
                        format!("a field selects {}, which was not validated", show(n)),
                    )),
                }
            }
            Selected::Node(n) => {
                let (simple, nillable) = self
                    .element_kinds
                    .get(&n.key())
                    .copied()
                    .unwrap_or_default();
                if !simple {
                    return Err((
                        "cvc-identity-constraint.3",
                        format!("a field selects {}, which has no simple type", show(n)),
                    ));
                }
                if key && nillable {
                    return Err((
                        "cvc-identity-constraint.4.2.3",
                        format!(
                            "a key field selects {}, whose declaration is nillable",
                            show(n)
                        ),
                    ));
                }
                let info = self.info.get(&n.key());
                if info.is_some_and(|i| i.nilled) {
                    return Ok(None);
                }
                Ok(info.and_then(|i| i.typed.clone()))
            }
        }
    }

    /// Records the IDs and IDREFs among a node's typed value: values of
    /// types derived from `xs:ID` or `xs:IDREF`, alone or in lists and
    /// unions.
    fn ids_and_refs(&mut self, node: &NodeHandle, values: &[AtomicValue]) {
        for value in values {
            let t = value.type_annotation();
            if t.is_subtype_of(AtomicType::Id) {
                self.id(node, value);
            } else if t.is_subtype_of(AtomicType::IdRef) {
                self.idrefs
                    .push((node.clone(), urdr_xsd_types::to_string(value)));
            }
        }
    }

    /// Checks values of types derived from `xs:ENTITY`: each must name an
    /// unparsed entity the document of `node` declares (XSD Part 2, the
    /// validation rule of ENTITY). Whether one does not.
    fn entities(&mut self, node: &NodeHandle, values: &[AtomicValue]) -> bool {
        let mut unknown = false;
        for v in values {
            if !v.type_annotation().is_subtype_of(AtomicType::Entity) {
                continue;
            }
            let name = urdr_xsd_types::to_string(v);
            // The document node keeps the unparsed entities.
            if node.root().unparsed_entity(&name).is_none() {
                self.error(
                    node,
                    "cvc-datatype-valid.1",
                    format!("'{name}' is not the name of an unparsed entity of the document"),
                );
                unknown = true;
            }
        }
        unknown
    }

    /// Records an ID. In XSD 1.1 an ID belongs to the element whose
    /// attributes or children hold it, the parent of `node`; an element
    /// may have the same ID more than once, two elements may not
    /// (cvc-id.2).
    fn id(&mut self, node: &NodeHandle, value: &AtomicValue) {
        let id = urdr_xsd_types::to_string(value);
        // An ID in the content of the document element belongs to no
        // element.
        let Some(owner) = node.parent().filter(|p| p.kind() == NodeKind::Element) else {
            return;
        };
        self.register_id(Some(owner.key()), node, id);
    }

    /// Records the ID `id` of the element `owner`; `node` is where it
    /// occurs, for errors.
    fn register_id(&mut self, owner: Option<NodeKey>, node: &NodeHandle, id: String) {
        if let Some(previous) = self.ids.insert(id.clone(), owner)
            && previous != owner
            && self.check_ids
        {
            self.error(
                node,
                "cvc-id.2",
                format!("the ID '{id}' is used by two elements"),
            );
        }
    }

    /// Checks a non-empty element against its declaration's fixed value:
    /// equal values for simple content (cvc-elt.5.2.2.2.2), the same
    /// string and no child elements for mixed content (cvc-elt.5.2.2.1,
    /// cvc-elt.5.2.2.2.1).
    fn fixed_content(
        &mut self,
        node: &NodeHandle,
        t: TypeRef,
        fixed: &ValueConstraint,
        typed: Option<&[AtomicValue]>,
    ) {
        if simple_content(self.schema, t) {
            if !typed.is_some_and(|v| same_values(v, &fixed.values)) {
                self.error(
                    node,
                    "cvc-elt.5.2.2.2.2",
                    format!(
                        "{} must have the fixed value '{}'",
                        show(node),
                        fixed.lexical
                    ),
                );
            }
        } else if node.children().any(|c| c.kind() == NodeKind::Element) {
            self.error(
                node,
                "cvc-elt.5.2.2.1",
                format!(
                    "{} has a fixed value, so it cannot contain elements",
                    show(node)
                ),
            );
        } else if self.content_string(node) != fixed.lexical {
            self.error(
                node,
                "cvc-elt.5.2.2.2.1",
                format!(
                    "{} must have the fixed value '{}'",
                    show(node),
                    fixed.lexical
                ),
            );
        }
    }

    /// An element of a simple type: text only, no attributes but `xsi:`.
    fn simple_element(
        &mut self,
        node: &NodeHandle,
        t: TypeRef,
        nil: bool,
        scope: &Scope,
        default: Option<&ValueConstraint>,
    ) -> Option<Vec<AtomicValue>> {
        if !self.no_child_elements(node, "cvc-type.3.1.2") {
            return Some(Vec::new());
        }
        if nil {
            self.nil_content(node);
            return Some(Vec::new());
        }
        if let Some(d) = default {
            return Some(d.values.clone());
        }
        Some(self.simple_value(node, t, &node.string_value(), scope))
    }

    fn no_child_elements(&mut self, node: &NodeHandle, constraint: &'static str) -> bool {
        if let Some(c) = node.children().find(|c| c.kind() == NodeKind::Element) {
            self.error(
                &c,
                constraint,
                format!("{} may not contain elements", show(node)),
            );
            return false;
        }
        true
    }

    /// A nilled element must be empty (cvc-elt.3.2.1).
    fn nil_content(&mut self, node: &NodeHandle) {
        if node
            .children()
            .any(|c| matches!(c.kind(), NodeKind::Element | NodeKind::Text))
        {
            self.error(
                node,
                "cvc-elt.3.2.1",
                "an element with xsi:nil=\"true\" must be empty",
            );
        }
    }

    /// Checks `text` against a simple type and gives its typed value.
    fn simple_value(
        &mut self,
        node: &NodeHandle,
        t: TypeRef,
        text: &str,
        scope: &Scope,
    ) -> Vec<AtomicValue> {
        match simple::value(self.schema, t, text, scope) {
            Ok(values) => values,
            Err((rule, message)) => {
                self.error(node, rule, message);
                Vec::new()
            }
        }
    }

    /// An element of a complex type.
    fn complex_element(
        &mut self,
        node: &NodeHandle,
        ct: &ComplexType,
        nil: bool,
        scope: &Scope,
        default: Option<&ValueConstraint>,
    ) -> Option<Vec<AtomicValue>> {
        self.attributes(node, Some(&ct.attributes), ct.attribute_wildcard.as_ref());
        if nil {
            self.nil_content(node);
            return Some(Vec::new());
        }
        match &ct.content {
            Content::Empty => {
                if node
                    .children()
                    .any(|c| matches!(c.kind(), NodeKind::Element | NodeKind::Text))
                {
                    self.error(
                        node,
                        "cvc-complex-type.2.1",
                        format!("{} must be empty", show(node)),
                    );
                }
                Some(Vec::new())
            }
            Content::Simple(t) => {
                if !self.no_child_elements(node, "cvc-complex-type.2.2") {
                    return Some(Vec::new());
                }
                if let Some(d) = default {
                    return Some(d.values.clone());
                }
                Some(self.simple_value(node, *t, &node.string_value(), scope))
            }
            Content::Elements { particle, mixed } => {
                if !mixed {
                    self.element_only.insert(node.key());
                }
                if !mixed
                    && let Some(t) = node.children().find(|c| {
                        c.kind() == NodeKind::Text
                            && !c
                                .string_value()
                                .chars()
                                .all(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r'))
                    })
                {
                    self.error(
                        &t,
                        "cvc-complex-type.2.3",
                        format!("{} may not contain text", show(node)),
                    );
                }
                self.children(node, particle, ct);
                match default {
                    Some(d) if *mixed => Some(d.values.clone()),
                    _ => mixed.then(|| vec![AtomicValue::untyped(self.content_string(node))]),
                }
            }
            Content::Any => {
                self.any_content(node);
                Some(match default {
                    Some(d) => d.values.clone(),
                    None => vec![AtomicValue::untyped(self.content_string(node))],
                })
            }
        }
    }

    /// The children of an element against its content model
    /// (cvc-complex-type.2.4).
    fn children(&mut self, node: &NodeHandle, particle: &Particle, ct: &ComplexType) {
        let kids: Vec<NodeHandle> = node
            .children()
            .filter(|c| c.kind() == NodeKind::Element)
            .collect();
        let names: Vec<Name> = kids.iter().map(expanded).collect();
        let matched = match &particle.term {
            // An all group is always a whole content model.
            Term::All(ps) => all_group(self.schema, particle, ps, &names, ct.open_content),
            _ => match Nfa::build(self.schema, particle) {
                Some(nfa) => nfa.run(self.schema, &names, ct.open_content),
                None => {
                    self.unsupported(
                        node,
                        "the content model is too large to expand (maxOccurs); counters come later",
                    );
                    return;
                }
            },
        };
        let matched = match matched {
            Ok(m) => m,
            Err(m) => {
                self.content_error(node, &kids, m.at);
                self.recover(&kids, &m.matched);
                return;
            }
        };
        // The types of the element particles of the model and of the
        // models it restricts, by name, for the dynamic Element
        // Declarations Consistent check.
        let mut local_types: HashMap<Name, TypeRef> = HashMap::new();
        if matched.iter().any(|m| matches!(m, Matched::Any(_))) {
            element_types(self.schema, particle, &mut local_types);
            let mut t = ct;
            while t.derivation == Derivation::Restriction
                && let TypeRef::Defined(b) = t.base
                && let TypeKind::Complex(base) = &self.schema.type_def(b).kind
            {
                if let Content::Elements { particle, .. } = &base.content {
                    element_types(self.schema, particle, &mut local_types);
                }
                t = base;
            }
        }
        for ((kid, name), m) in kids.iter().zip(&names).zip(matched) {
            match m {
                Matched::Element(d) => self.element(kid, d),
                Matched::Any(w) => {
                    // The type the element is validated with: its
                    // xsi:type, else its global declaration's.
                    let governing = self.quiet_xsi_type(kid).or_else(|| {
                        self.schema
                            .element(&name.0, &name.1)
                            .map(|d| self.schema.element_decl(d).type_def)
                    });
                    if self.schema.wildcard(w).process != Process::Skip
                        && let Some(local) = local_types.get(name)
                        && let Some(g) = governing
                        && !derived(self.schema, g, *local)
                    {
                        self.error(
                            kid,
                            "cvc-complex-type.5",
                            format!(
                                "{} matches a wildcard, and its global declaration's type is not derived from the content model's",
                                show(kid)
                            ),
                        );
                        continue;
                    }
                    self.wildcard_element(kid, w);
                }
            }
        }
    }

    /// The children of an element whose content did not fit its model are
    /// still checked, so that one check reports every problem: those
    /// before the misfit by what they matched, the misfit itself laxly
    /// (it is reported already, but what is inside it is checked), and
    /// those after it by their global declaration when there is one and
    /// laxly otherwise. The element is invalid already; this only finds
    /// more of what is wrong inside it.
    fn recover(&mut self, kids: &[NodeHandle], matched: &[Matched]) {
        self.recovering += 1;
        for (i, kid) in kids.iter().enumerate() {
            match matched.get(i) {
                Some(Matched::Element(d)) => self.element(kid, *d),
                Some(Matched::Any(w)) => self.wildcard_element(kid, *w),
                None if i == matched.len() => self.any_content_unknown(kid),
                None => {
                    let name = expanded(kid);
                    match self.schema.element(&name.0, &name.1) {
                        Some(d) => self.element(kid, d),
                        None => self.any_content_unknown(kid),
                    }
                }
            }
        }
        self.recovering -= 1;
    }

    fn content_error(&mut self, node: &NodeHandle, kids: &[NodeHandle], at: usize) {
        {
            match kids.get(at) {
                Some(k) => self.error(
                    k,
                    "cvc-complex-type.2.4",
                    format!("{} is not expected here", show(k)),
                ),
                None => self.error(
                    node,
                    "cvc-complex-type.2.4",
                    format!("the content of {} is incomplete", show(node)),
                ),
            }
        }
    }

    /// An element a wildcard matched, checked as the wildcard says.
    fn wildcard_element(&mut self, node: &NodeHandle, w: WildcardId) {
        let name = expanded(node);
        let decl = self.schema.element(&name.0, &name.1);
        match (self.schema.wildcard(w).process, decl) {
            (Process::Skip, _) => self.skipped(node),
            (_, Some(d)) => self.element(node, d),
            (_, None) if self.hints => {
                self.unsupported(node, "schema location hints are not followed yet");
            }
            (_, None) if has_xsi_type(node) => self.element_as(node, None),
            (Process::Lax, None) => self.any_content_unknown(node),
            (Process::Strict, None) => self.error(
                node,
                "cvc-complex-type.2.4",
                format!(
                    "{} matches a strict wildcard but has no global declaration",
                    show(node)
                ),
            ),
        }
    }

    /// An element a `skip` wildcard matched: neither it nor anything in it
    /// is validated, so its elements are of type `xs:anyType` and its
    /// attributes untyped.
    fn skipped(&mut self, node: &NodeHandle) {
        self.skipped_nodes.insert(node.key());
        self.info.insert(
            node.key(),
            NodeInfo {
                annotation: TypeAnnotation::AnyType,
                typed: Some(vec![AtomicValue::untyped(self.content_string(node))]),
                nilled: false,
                is_id: false,
                is_idrefs: false,
            },
        );
        for c in node.children().filter(|c| c.kind() == NodeKind::Element) {
            self.skipped(&c);
        }
    }

    /// The content of `xs:anyType`: anything, validated laxly.
    fn any_content(&mut self, node: &NodeHandle) {
        self.any_attributes(node);
        for c in node.children().filter(|c| c.kind() == NodeKind::Element) {
            let name = expanded(&c);
            match self.schema.element(&name.0, &name.1) {
                Some(d) => self.element(&c, d),
                None => self.any_content_unknown(&c),
            }
        }
    }

    fn any_attributes(&mut self, node: &NodeHandle) {
        for a in node.attributes() {
            self.lax_attribute(&a);
        }
    }

    /// An element no declaration covers, under lax processing: `xs:anyType`,
    /// its content again validated laxly.
    fn any_content_unknown(&mut self, node: &NodeHandle) {
        if has_xsi_type(node) {
            self.element_as(node, None);
            return;
        }
        self.any_content(node);
        self.info.insert(
            node.key(),
            NodeInfo {
                annotation: TypeAnnotation::AnyType,
                typed: Some(vec![AtomicValue::untyped(self.content_string(node))]),
                nilled: false,
                is_id: false,
                is_idrefs: false,
            },
        );
    }

    /// Attributes in lax content: by their global declaration when there
    /// is one.
    /// Validates an attribute that is not on an element (see
    /// [`validate_with`]). Its ID is not checked against other IDs.
    fn lone_attribute(&mut self, a: &NodeHandle, mode: ValidationMode) {
        let name = expanded(a);
        // A parentless attribute has no namespaces in scope, so its value
        // cannot be a QName or NOTATION (XSLT 3.0, XTTE1545).
        let governing = match mode {
            ValidationMode::Type(t) => Some(t),
            ValidationMode::Strict | ValidationMode::Lax => self
                .schema
                .lax_attribute_decl(&name)
                .map(|id| self.schema.attribute_decl(id).type_def),
        };
        if let Some(t) = governing
            && self.schema.is_namespace_sensitive(t)
        {
            self.error(
                a,
                "lone-attribute-qname",
                format!(
                    "{} is validated on its own, without namespaces, against a QName or NOTATION type",
                    show(a)
                ),
            );
            return;
        }
        match mode {
            ValidationMode::Type(t) => {
                if matches!(self.value_type(t), Some(Some(_)))
                    && !matches!(t, TypeRef::Defined(id) if matches!(self.schema.type_def(id).kind, TypeKind::Complex(_)))
                {
                    self.attribute(a, t, None);
                } else {
                    self.error(
                        a,
                        "cvc-type.3.1.1",
                        format!("{} cannot have a complex type", show(a)),
                    );
                }
            }
            ValidationMode::Strict => match self.schema.lax_attribute_decl(&name) {
                Some(id) => {
                    let decl = self.schema.attribute_decl(id);
                    self.attribute(a, decl.type_def, decl.value.as_ref());
                }
                None => self.error(
                    a,
                    "cvc-assess-attr.1",
                    format!("no global attribute declaration for {}", show(a)),
                ),
            },
            ValidationMode::Lax => self.lax_attribute(a),
        }
        self.idrefs.clear();
    }

    fn lax_attribute(&mut self, a: &NodeHandle) {
        let name = expanded(a);
        if let Some(id) = self.schema.lax_attribute_decl(&name) {
            let decl = self.schema.attribute_decl(id);
            self.attribute(a, decl.type_def, decl.value.as_ref());
        }
    }

    /// The attributes of an element against the attribute uses of its type;
    /// `None` for a simple type, which allows only `xsi:` attributes.
    fn attributes(
        &mut self,
        node: &NodeHandle,
        uses: Option<&[AttributeUse]>,
        wildcard: Option<&Wildcard>,
    ) {
        let uses = uses.unwrap_or(&[]);
        let mut seen = HashSet::new();
        for a in node.attributes() {
            let name = expanded(&a);
            let declared = uses
                .iter()
                .find(|u| self.schema.attribute_decl(u.declaration).name == name);
            if let Some(u) = declared {
                seen.insert(u.declaration);
                let t = self.schema.attribute_decl(u.declaration).type_def;
                self.attribute(&a, t, u.value.as_ref());
            } else if &*name.0 == XSI_NAMESPACE
                && let Some(id) = self.schema.global_attributes.get(&name).copied()
            {
                let t = self.schema.attribute_decl(id).type_def;
                self.attribute(&a, t, None);
            } else if let Some(w) = wildcard
                && self.schema.wildcard_allows(w, &name, false)
            {
                let decl = self.schema.lax_attribute_decl(&name);
                match (w.process, decl) {
                    (Process::Skip, _) => {}
                    (_, Some(id)) => {
                        let decl = self.schema.attribute_decl(id);
                        self.attribute(&a, decl.type_def, decl.value.as_ref());
                    }
                    (Process::Lax | Process::Strict, None) if self.hints => {
                        self.unsupported(&a, "schema location hints are not followed yet")
                    }
                    (Process::Lax, None) => {}
                    (Process::Strict, None) => self.error(
                        &a,
                        "cvc-complex-type.3.2.2",
                        format!(
                            "{} matches a strict wildcard but has no global declaration",
                            show(&a)
                        ),
                    ),
                }
            } else {
                self.error(
                    &a,
                    "cvc-complex-type.3.2.2",
                    format!("{} has no attribute {}", show(node), show(&a)),
                );
            }
        }
        for u in uses {
            if !u.required
                && !seen.contains(&u.declaration)
                && let Some(c) = &u.value
            {
                self.default_attribute(node, u, c);
            }
            if u.required && !seen.contains(&u.declaration) {
                let decl = self.schema.attribute_decl(u.declaration);
                let n = if decl.name.0.is_empty() {
                    decl.name.1.to_string()
                } else {
                    format!("Q{{{}}}{}", decl.name.0, decl.name.1)
                };
                self.error(
                    node,
                    "cvc-complex-type.4",
                    format!("{} needs the attribute {n}", show(node)),
                );
            }
        }
    }

    /// Adds an absent attribute from its use's default or fixed value
    /// (cvc-complex-type.3, the attribute's [schema default]).
    fn default_attribute(&mut self, element: &NodeHandle, u: &AttributeUse, c: &ValueConstraint) {
        let decl = self.schema.attribute_decl(u.declaration);
        let (ns, local) = &decl.name;
        let mut declares = None;
        let prefix = if ns.is_empty() {
            None
        } else {
            let scope = Scope::of(element);
            let found = scope
                .0
                .iter()
                .find(|(p, uri)| !p.is_empty() && **uri == **ns)
                .map(|(p, _)| Arc::clone(p));
            // Namespace fixup (XSD 1.1 part 1, section 3.4.5.1): without
            // a prefix for the namespace, the element gets a binding of
            // one it does not use, which any earlier default on it for
            // the same namespace has made already.
            found.or_else(|| {
                let key = element.key();
                let earlier: Vec<Binding> = self
                    .defaulted
                    .iter()
                    .filter(|(k, _)| *k == key)
                    .filter_map(|(_, d)| d.declares.clone())
                    .collect();
                if let Some((p, _)) = earlier.iter().find(|(_, uri)| **uri == **ns) {
                    return Some(Arc::clone(p));
                }
                let taken = |p: &str| {
                    scope.0.iter().any(|(q, _)| &**q == p) || earlier.iter().any(|(q, _)| &**q == p)
                };
                let p: Arc<str> = (0u32..)
                    .map(|i| format!("ns{i}"))
                    .find(|p| !taken(p))?
                    .into();
                declares = Some((Arc::clone(&p), Arc::<str>::from(&**ns)));
                Some(p)
            })
        };
        if self.entities(element, &c.values) {
            return;
        }
        let name = QName::new((!ns.is_empty()).then_some(&**ns), prefix.as_deref(), local);
        let t = decl.type_def;
        let (is_id, is_idrefs) = id_kinds(Some(&c.values));
        for value in &c.values {
            let vt = value.type_annotation();
            let text = urdr_xsd_types::to_string(value);
            if vt.is_subtype_of(AtomicType::Id) {
                self.register_id(Some(element.key()), element, text);
            } else if vt.is_subtype_of(AtomicType::IdRef) {
                self.idrefs.push((element.clone(), text));
            }
        }
        self.defaulted.push((
            element.key(),
            Defaulted {
                name,
                value: c.lexical.clone(),
                info: NodeInfo {
                    annotation: self.schema.annotation(t),
                    typed: Some(c.values.clone()),
                    nilled: false,
                    is_id,
                    is_idrefs,
                },
                declares,
            },
        ));
    }

    /// Validates an attribute against its type, and its fixed value if it
    /// has one (cvc-au.1).
    fn attribute(&mut self, a: &NodeHandle, t: TypeRef, constraint: Option<&ValueConstraint>) {
        let scope = match a.parent() {
            Some(p) => Scope::of(&p),
            None => Scope(Vec::new()),
        };
        let errors = self.errors.len();
        let typed = self.simple_value(a, t, &a.string_value(), &scope);
        if let Some(c) = constraint.filter(|c| c.fixed)
            && self.errors.len() == errors
            && !same_values(&typed, &c.values)
        {
            self.error(
                a,
                "cvc-au.1",
                format!("{} must have the fixed value '{}'", show(a), c.lexical),
            );
        }
        let (is_id, is_idrefs) = id_kinds(Some(&typed));
        self.entities(a, &typed);
        self.ids_and_refs(a, &typed);
        self.info.insert(
            a.key(),
            NodeInfo {
                annotation: self.schema.annotation(t),
                typed: Some(typed),
                nilled: false,
                is_id,
                is_idrefs,
            },
        );
    }
}

/// The `is-id` and `is-idrefs` properties of a node with the typed value
/// `typed` (XDM 3.1, sections 6.2.4 and 6.3.4): `is-id` when the typed
/// value is a single `xs:ID` (so not a list of two, nor a union value of
/// another member type), `is-idrefs` when any of its values is an
/// `xs:IDREF`. A node without a typed value is neither.
fn id_kinds(typed: Option<&[AtomicValue]>) -> (bool, bool) {
    let Some(values) = typed else {
        return (false, false);
    };
    let is_id = matches!(values, [v] if v.type_annotation().is_subtype_of(AtomicType::Id));
    let is_idrefs = values
        .iter()
        .any(|v| v.type_annotation().is_subtype_of(AtomicType::IdRef));
    (is_id, is_idrefs)
}

/// The string value of `node` in `tree` with the text children of the
/// elements in `element_only` left out. Construction from a PSVI ignores
/// the whitespace in element-only content (XDM 3.1, section 6.2.4), so
/// such text is not part of the validated tree.
fn stripped_string_value(
    tree: &dyn TreeSource,
    node: NodeKey,
    element_only: &HashSet<NodeKey>,
) -> String {
    if element_only.is_empty() || !matches!(tree.kind(node), NodeKind::Element | NodeKind::Document)
    {
        return tree.string_value(node);
    }
    let mut out = String::new();
    // Depth-first over the descendants, without recursion.
    let mut stack: Vec<NodeKey> = Vec::new();
    let mut next = tree.first_child(node);
    loop {
        let Some(n) = next else {
            match stack.pop() {
                Some(parent) => {
                    next = tree.next_sibling(parent);
                    continue;
                }
                None => break,
            }
        };
        match tree.kind(n) {
            NodeKind::Text => {
                if !tree.parent(n).is_some_and(|p| element_only.contains(&p)) {
                    out.push_str(&tree.string_value(n));
                }
                next = tree.next_sibling(n);
            }
            NodeKind::Element => {
                stack.push(n);
                next = tree.first_child(n);
            }
            _ => next = tree.next_sibling(n),
        }
    }
    out
}

/// A tree that validation produced: the input's nodes with what
/// validation found about each.
struct ValidatedTree {
    mark: TreeMark,
    inner: Arc<dyn TreeSource>,
    info: HashMap<NodeKey, NodeInfo>,
    added: Added,
    /// Elements of element-only content, whose text children (whitespace)
    /// the tree leaves out.
    element_only: HashSet<NodeKey>,
}

/// A namespace binding: `(prefix, uri)`.
type Binding = (Arc<str>, Arc<str>);

/// The attribute nodes validation adds from defaults. They come after an
/// element's own attributes. Their keys are ones no node of the input
/// tree has, counted down from the largest.
#[derive(Debug, Default)]
struct Added {
    /// Each added attribute, by key: its element and what it holds.
    nodes: HashMap<NodeKey, (NodeKey, Defaulted)>,
    /// The keys of each element's added attributes, in order.
    by_element: HashMap<NodeKey, Vec<NodeKey>>,
    /// The namespace bindings elements get with their added attributes.
    declared: HashMap<NodeKey, Vec<Binding>>,
}

impl Added {
    fn new(inner: &Arc<dyn TreeSource>, defaulted: Vec<(NodeKey, Defaulted)>) -> Added {
        let mut added = Added::default();
        if defaulted.is_empty() {
            return added;
        }
        // Every key the input tree uses, so that no added key repeats one.
        let mut used = HashSet::new();
        let mut stack = vec![inner.root()];
        while let Some(k) = stack.pop() {
            used.insert(k);
            let mut a = inner.first_attribute(k);
            while let Some(ak) = a {
                used.insert(ak);
                a = inner.next_attribute(ak);
            }
            let mut c = inner.first_child(k);
            while let Some(ck) = c {
                stack.push(ck);
                c = inner.next_sibling(ck);
            }
        }
        let mut next = u64::MAX;
        for (element, d) in defaulted {
            while used.contains(&NodeKey(next)) {
                next -= 1;
            }
            let key = NodeKey(next);
            next -= 1;
            if let Some(binding) = &d.declares {
                added
                    .declared
                    .entry(element)
                    .or_default()
                    .push(binding.clone());
            }
            added.nodes.insert(key, (element, d));
            added.by_element.entry(element).or_default().push(key);
        }
        added
    }

    fn first_of(&self, element: NodeKey) -> Option<NodeKey> {
        self.by_element
            .get(&element)
            .and_then(|v| v.first().copied())
    }

    /// The added attribute after `key`, of the same element.
    fn after(&self, key: NodeKey) -> Option<NodeKey> {
        let (element, _) = self.nodes.get(&key)?;
        let list = &self.by_element[element];
        let i = list.iter().position(|k| *k == key)?;
        list.get(i + 1).copied()
    }
}

impl ValidatedTree {
    /// `node` or, when it is a text child of element-only content, the
    /// first following sibling that is not.
    fn kept(&self, mut node: Option<NodeKey>) -> Option<NodeKey> {
        if self.element_only.is_empty() {
            return node;
        }
        while let Some(n) = node {
            let hidden = self.inner.kind(n) == NodeKind::Text
                && self
                    .inner
                    .parent(n)
                    .is_some_and(|p| self.element_only.contains(&p));
            if !hidden {
                return Some(n);
            }
            node = self.inner.next_sibling(n);
        }
        None
    }

    /// Document order between an added attribute (`element`'s, at
    /// `index`) and a node of the input tree: after the element and its
    /// own attributes, before its children.
    fn compare_added(&self, element: NodeKey, node: NodeKey) -> Ordering {
        if node == element {
            return Ordering::Greater;
        }
        if self.inner.kind(node) == NodeKind::Attribute && self.inner.parent(node) == Some(element)
        {
            return Ordering::Greater;
        }
        let mut up = self.inner.parent(node);
        while let Some(p) = up {
            if p == element {
                return Ordering::Less;
            }
            up = self.inner.parent(p);
        }
        self.inner.compare(element, node)
    }
}

impl fmt::Debug for ValidatedTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedTree")
            .field("id", &self.mark.id())
            .field("nodes", &self.info.len())
            .finish_non_exhaustive()
    }
}

impl TreeSource for ValidatedTree {
    fn tree_id(&self) -> TreeId {
        self.mark.id()
    }

    fn place(&self) -> Option<&urdr_xdm::Place> {
        self.mark.place()
    }

    fn root(&self) -> NodeKey {
        self.inner.root()
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        if self.added.nodes.contains_key(&node) {
            return NodeKind::Attribute;
        }
        self.inner.kind(node)
    }

    fn name(&self, node: NodeKey) -> Option<QName> {
        if let Some((_, d)) = self.added.nodes.get(&node) {
            return Some(d.name.clone());
        }
        self.inner.name(node)
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        if let Some((element, _)) = self.added.nodes.get(&node) {
            return Some(*element);
        }
        self.inner.parent(node)
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        if self.added.nodes.contains_key(&node) {
            return None;
        }
        self.kept(self.inner.first_child(node))
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        if self.added.nodes.contains_key(&node) {
            return None;
        }
        self.kept(self.inner.next_sibling(node))
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        if self.added.nodes.contains_key(&node) {
            return None;
        }
        self.inner
            .first_attribute(node)
            .or_else(|| self.added.first_of(node))
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        if self.added.nodes.contains_key(&node) {
            return self.added.after(node);
        }
        self.inner.next_attribute(node).or_else(|| {
            self.inner
                .parent(node)
                .and_then(|element| self.added.first_of(element))
        })
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        if self.added.nodes.contains_key(&node) {
            return Vec::new();
        }
        let mut bindings = self.inner.in_scope_namespaces(node);
        // The bindings added attributes brought are in scope on their
        // element and below it, where the prefix is not bound again.
        if !self.added.declared.is_empty() {
            let mut at = Some(node);
            while let Some(n) = at {
                for (prefix, uri) in self.added.declared.get(&n).into_iter().flatten() {
                    if !bindings.iter().any(|(p, _)| p == prefix) {
                        bindings.push((Arc::clone(prefix), Arc::clone(uri)));
                    }
                }
                at = self.inner.parent(n);
            }
        }
        bindings
    }

    fn string_value(&self, node: NodeKey) -> String {
        if let Some((_, d)) = self.added.nodes.get(&node) {
            return d.value.clone();
        }
        stripped_string_value(self.inner.as_ref(), node, &self.element_only)
    }

    fn base_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        if let Some((element, _)) = self.added.nodes.get(&node) {
            return self.inner.base_uri(*element);
        }
        self.inner.base_uri(node)
    }

    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        if self.added.nodes.contains_key(&node) {
            return None;
        }
        self.inner.document_uri(node)
    }

    fn unparsed_entity(&self, node: NodeKey, name: &str) -> Option<urdr_xdm::UnparsedEntity> {
        self.inner.unparsed_entity(node, name)
    }

    fn unparsed_entities(&self, node: NodeKey) -> Vec<(Arc<str>, urdr_xdm::UnparsedEntity)> {
        self.inner.unparsed_entities(node)
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        match (self.added.nodes.get(&a), self.added.nodes.get(&b)) {
            (None, None) => self.inner.compare(a, b),
            (Some((ea, _)), Some((eb, _))) if ea == eb => {
                let list = &self.added.by_element[ea];
                let pos = |k| list.iter().position(|x| *x == k);
                pos(a).cmp(&pos(b))
            }
            (Some((ea, _)), Some((eb, _))) => self.inner.compare(*ea, *eb),
            (Some((ea, _)), None) => self.compare_added(*ea, b),
            (None, Some((eb, _))) => self.compare_added(*eb, a).reverse(),
        }
    }

    fn type_annotation(&self, node: NodeKey) -> Option<TypeAnnotation> {
        if let Some((_, d)) = self.added.nodes.get(&node) {
            return Some(d.info.annotation.clone());
        }
        match self.info.get(&node) {
            Some(i) => Some(i.annotation.clone()),
            None => self.inner.type_annotation(node),
        }
    }

    fn typed_value(&self, node: NodeKey) -> Option<Vec<AtomicValue>> {
        if let Some((_, d)) = self.added.nodes.get(&node) {
            return d.info.typed.clone();
        }
        match self.info.get(&node) {
            Some(i) => i.typed.clone(),
            None => self.inner.typed_value(node),
        }
    }

    fn nilled(&self, node: NodeKey) -> Option<bool> {
        if self.added.nodes.contains_key(&node) {
            return None;
        }
        match self.info.get(&node) {
            Some(i) if self.kind(node) == NodeKind::Element => Some(i.nilled),
            _ => self.inner.nilled(node),
        }
    }

    fn is_id(&self, node: NodeKey) -> bool {
        if let Some((_, d)) = self.added.nodes.get(&node) {
            return d.info.is_id;
        }
        self.info
            .get(&node)
            .map_or_else(|| self.inner.is_id(node), |i| i.is_id)
    }

    fn is_idrefs(&self, node: NodeKey) -> bool {
        if let Some((_, d)) = self.added.nodes.get(&node) {
            return d.info.is_idrefs;
        }
        self.info
            .get(&node)
            .map_or_else(|| self.inner.is_idrefs(node), |i| i.is_idrefs)
    }

    fn escaping_disabled(&self, node: NodeKey) -> bool {
        self.inner.escaping_disabled(node)
    }
}

/// The types of a content model's element particles, by name.
fn element_types(schema: &Schema, p: &Particle, out: &mut HashMap<Name, TypeRef>) {
    match &p.term {
        Term::Element(id) => {
            for e in schema.substitution_group(*id) {
                let d = schema.element_decl(e);
                out.entry(d.name.clone()).or_insert(d.type_def);
            }
        }
        Term::Sequence(ps) | Term::Choice(ps) | Term::All(ps) => {
            for p in ps {
                element_types(schema, p, out);
            }
        }
        Term::Any(_) => {}
    }
}

/// Whether `t` is `base` or validly derived from it, counting a type
/// derived from a member of a union as derived from the union (Type
/// Derivation OK, §3.16.6.3).
fn derived(schema: &Schema, t: TypeRef, base: TypeRef) -> bool {
    schema.derives(t, base, true)
}

/// Whether values of type `t` are simple: a simple type, or a complex
/// type with simple content.
fn simple_content(schema: &Schema, t: TypeRef) -> bool {
    match t {
        TypeRef::AnyType => false,
        TypeRef::Defined(id) => match &schema.type_def(id).kind {
            TypeKind::Simple(_) => true,
            TypeKind::Complex(ct) => matches!(ct.content, Content::Simple(_)),
        },
        _ => true,
    }
}

/// Whether `s` is an NCName.
fn is_ncname(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c == '_' || c.is_alphabetic())
        && chars.all(|c| matches!(c, '_' | '-' | '.') || c.is_alphanumeric() || is_combining(c))
}

fn is_combining(c: char) -> bool {
    matches!(c as u32, 0xB7 | 0x300..=0x36F | 0x203F..=0x2040)
}
