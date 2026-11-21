//! Validating documents against a schema (SA-03).
//!
//! This first part validates elements and attributes against the
//! declarations [`load`](super::load) reads, content models of sequences,
//! choices, all groups and wildcards, simple values, `xsi:nil`, and ID
//! and IDREF. Every other
//! construct an instance uses (`xsi:type` for now) is reported as
//! [`ValidationErrorKind::Unsupported`], never silently skipped.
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
    AtomicType, AtomicValue, NodeHandle, NodeKey, NodeKind, QName, TreeId, TreeSource,
    TypeAnnotation,
};

use super::components::{
    AttributeUse, ComplexType, Content, ElementId, Name, Particle, Process, Schema, SimpleType,
    Term, TypeKind, TypeRef, Variety, Wildcard, WildcardId,
};
use super::content::{Matched, Nfa, all_group};
use super::error::{ValidationError, ValidationErrorKind};
use super::read::XSI_NAMESPACE;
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
    let mut v = Validator {
        schema,
        info: HashMap::new(),
        errors: Vec::new(),
        ids: HashMap::new(),
        idrefs: Vec::new(),
        hints: has_hints_below(node),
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
        _ => {
            v.error(
                node,
                "cvc-elt.1",
                "only documents and elements are validated",
            );
            return Err(v.errors);
        }
    };
    let name = expanded(&element);
    match schema.element(&name.0, &name.1) {
        Some(decl) => v.element(&element, decl),
        // The root may be validated by its xsi:type alone.
        None if has_xsi_type(&element) => {
            v.unsupported(&element, "xsi:type is not supported yet");
        }
        // Or by a schema its location hints name.
        None if has_location_hints(&element) => {
            v.unsupported(&element, "schema location hints are not followed yet");
        }
        None => v.error(
            &element,
            "cvc-elt.1",
            format!("no global element declaration for {}", show(&element)),
        ),
    }
    for (node, id) in std::mem::take(&mut v.idrefs) {
        if !v.ids.contains_key(&id) {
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
    let tree = Arc::new(ValidatedTree {
        id: TreeId::fresh(),
        inner: Arc::clone(node.tree()),
        info: v.info,
    });
    Ok(NodeHandle::new(tree, node.key()))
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
    /// IDs and the element each belongs to.
    ids: HashMap<String, Option<NodeKey>>,
    /// IDREF values and where they occur, checked once every ID is known.
    idrefs: Vec<(NodeHandle, String)>,
    /// Whether the document has schema location hints, which could
    /// declare what a wildcard matches.
    hints: bool,
}

/// Whether an element at or below `node` has schema location hints.
fn has_hints_below(node: &NodeHandle) -> bool {
    let mut stack = vec![node.clone()];
    while let Some(n) = stack.pop() {
        if n.kind() == NodeKind::Element && has_location_hints(&n) {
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

fn show(node: &NodeHandle) -> String {
    node.name().map(|n| n.to_string()).unwrap_or_default()
}

/// The path of a node, for error messages: `/a/b/@c`.
fn path(node: &NodeHandle) -> String {
    let mut steps = Vec::new();
    let mut n = Some(node.clone());
    while let Some(cur) = n {
        match cur.kind() {
            NodeKind::Element => steps.push(show(&cur)),
            NodeKind::Attribute => steps.push(format!("@{}", show(&cur))),
            _ => {}
        }
        n = cur.parent();
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

impl Validator<'_> {
    fn error(&mut self, node: &NodeHandle, constraint: &'static str, message: impl Into<String>) {
        self.errors.push(ValidationError {
            kind: ValidationErrorKind::Invalid(constraint),
            path: path(node),
            message: message.into(),
        });
    }

    fn unsupported(&mut self, node: &NodeHandle, message: impl Into<String>) {
        self.errors.push(ValidationError {
            kind: ValidationErrorKind::Unsupported,
            path: path(node),
            message: message.into(),
        });
    }

    /// Validates an element against a declaration.
    fn element(&mut self, node: &NodeHandle, decl: ElementId) {
        let decl = self.schema.element_decl(decl);
        let t = decl.type_def;
        let nillable = decl.nillable;
        let scope = Scope::of(node);

        let mut nil = false;
        let mut nil_attribute = false;
        for a in node.attributes() {
            let name = expanded(&a);
            if &*name.0 != XSI_NAMESPACE {
                continue;
            }
            match &*name.1 {
                "type" => {
                    self.unsupported(&a, "xsi:type is not supported yet");
                    return;
                }
                "nil" => {
                    nil_attribute = true;
                    match a.string_value().trim() {
                        "true" | "1" => nil = true,
                        "false" | "0" => {}
                        v => self.error(&a, "cvc-elt.3.1", format!("'{v}' is not a boolean")),
                    }
                }
                _ => {}
            }
        }
        // Without nillable, xsi:nil may not appear at all (cvc-elt.3.1).
        if nil_attribute && !nillable {
            self.error(
                node,
                "cvc-elt.3.1",
                "xsi:nil is used on an element that is not nillable",
            );
            nil = false;
        }

        let annotation = self.schema.annotation(t);
        let typed = match t {
            TypeRef::AnyType if nil => {
                self.any_attributes(node);
                self.nil_content(node);
                Some(Vec::new())
            }
            TypeRef::AnyType => {
                self.any_content(node);
                Some(vec![AtomicValue::untyped(node.string_value())])
            }
            TypeRef::AnySimpleType | TypeRef::Builtin(_) => {
                self.attributes(node, None, None);
                self.simple_element(node, t, nil, &scope)
            }
            TypeRef::Defined(id) => match &self.schema.type_def(id).kind {
                TypeKind::Simple(_) => {
                    self.attributes(node, None, None);
                    self.simple_element(node, t, nil, &scope)
                }
                TypeKind::Complex(ct) if ct.is_abstract => {
                    self.error(
                        node,
                        "cvc-type.2",
                        format!("the type of {} is abstract", show(node)),
                    );
                    None
                }
                TypeKind::Complex(ct) => self.complex_element(node, ct, nil, &scope),
            },
        };
        let (is_id, is_idrefs) = id_kinds(self.schema, t, &typed);
        if !nil && let Some(values) = &typed {
            self.ids_and_refs(node, values);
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
        let owner = Some(owner.key());
        if let Some(previous) = self.ids.insert(id.clone(), owner)
            && previous != owner
        {
            self.error(
                node,
                "cvc-id.2",
                format!("the ID '{id}' is used by two elements"),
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
    ) -> Option<Vec<AtomicValue>> {
        if !self.no_child_elements(node, "cvc-type.3.1.2") {
            return Some(Vec::new());
        }
        if nil {
            self.nil_content(node);
            return Some(Vec::new());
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
                Some(self.simple_value(node, *t, &node.string_value(), scope))
            }
            Content::Elements { particle, mixed } => {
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
                self.children(node, particle);
                mixed.then(|| vec![AtomicValue::untyped(node.string_value())])
            }
            Content::Any => {
                self.any_content(node);
                Some(vec![AtomicValue::untyped(node.string_value())])
            }
        }
    }

    /// The children of an element against its content model
    /// (cvc-complex-type.2.4).
    fn children(&mut self, node: &NodeHandle, particle: &Particle) {
        let kids: Vec<NodeHandle> = node
            .children()
            .filter(|c| c.kind() == NodeKind::Element)
            .collect();
        let names: Vec<Name> = kids.iter().map(expanded).collect();
        let matched = match &particle.term {
            // An all group is always a whole content model.
            Term::All(ps) => all_group(self.schema, particle, ps, &names),
            _ => match Nfa::build(self.schema, particle) {
                Some(nfa) => nfa.run(self.schema, &names),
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
            Err(at) => {
                self.content_error(node, &kids, at);
                return;
            }
        };
        // The types of the model's element particles, by name, for the
        // dynamic Element Declarations Consistent check.
        let mut local_types: HashMap<Name, TypeRef> = HashMap::new();
        if matched.iter().any(|m| matches!(m, Matched::Any(_))) {
            element_types(self.schema, particle, &mut local_types);
        }
        for ((kid, name), m) in kids.iter().zip(&names).zip(matched) {
            match m {
                Matched::Element(d) => self.element(kid, d),
                Matched::Any(w) => {
                    if self.schema.wildcard(w).process != Process::Skip
                        && let Some(local) = local_types.get(name)
                        && let Some(d) = self.schema.element(&name.0, &name.1)
                        && !derived(self.schema, self.schema.element_decl(d).type_def, *local)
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
            (Process::Lax, None) => self.any_content_unknown(node),
            (Process::Strict, None) if has_xsi_type(node) => {
                self.unsupported(node, "xsi:type is not supported yet");
            }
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
        self.info.insert(
            node.key(),
            NodeInfo {
                annotation: TypeAnnotation::AnyType,
                typed: Some(vec![AtomicValue::untyped(node.string_value())]),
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
        if node
            .attributes()
            .any(|a| expanded(&a) == (Arc::from(XSI_NAMESPACE), Arc::from("type")))
        {
            self.unsupported(node, "xsi:type is not supported yet");
            return;
        }
        self.any_content(node);
        self.info.insert(
            node.key(),
            NodeInfo {
                annotation: TypeAnnotation::AnyType,
                typed: Some(vec![AtomicValue::untyped(node.string_value())]),
                nilled: false,
                is_id: false,
                is_idrefs: false,
            },
        );
    }

    /// Attributes in lax content: by their global declaration when there
    /// is one.
    fn lax_attribute(&mut self, a: &NodeHandle) {
        let name = expanded(a);
        if let Some(id) = self.schema.global_attributes.get(&name).copied() {
            let t = self.schema.attribute_decl(id).type_def;
            self.attribute(a, t);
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
                self.attribute(&a, t);
            } else if &*name.0 == XSI_NAMESPACE
                && let Some(id) = self.schema.global_attributes.get(&name).copied()
            {
                let t = self.schema.attribute_decl(id).type_def;
                self.attribute(&a, t);
            } else if let Some(w) = wildcard
                && self.schema.wildcard_allows(w, &name, false)
            {
                let decl = self.schema.global_attributes.get(&name).copied();
                match (w.process, decl) {
                    (Process::Skip, _) => {}
                    (_, Some(id)) => {
                        let t = self.schema.attribute_decl(id).type_def;
                        self.attribute(&a, t);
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

    fn attribute(&mut self, a: &NodeHandle, t: TypeRef) {
        let scope = match a.parent() {
            Some(p) => Scope::of(&p),
            None => Scope(Vec::new()),
        };
        let typed = self.simple_value(a, t, &a.string_value(), &scope);
        let (is_id, is_idrefs) = id_kinds(self.schema, t, &Some(Vec::new()));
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

/// Whether a node of type `t` is an ID or holds IDREFs. Only nodes with a
/// typed value count.
fn id_kinds(schema: &Schema, t: TypeRef, typed: &Option<Vec<AtomicValue>>) -> (bool, bool) {
    if typed.is_none() {
        return (false, false);
    }
    let simple = match t {
        TypeRef::Defined(id) => match &schema.type_def(id).kind {
            TypeKind::Complex(ct) => match ct.content {
                Content::Simple(s) => s,
                _ => return (false, false),
            },
            TypeKind::Simple(_) => t,
        },
        other => other,
    };
    let is =
        |t: TypeRef, a: AtomicType| simple::builtin(schema, t).is_some_and(|b| b.is_subtype_of(a));
    if is(simple, AtomicType::Id) {
        return (true, false);
    }
    if is(simple, AtomicType::IdRef) {
        return (false, true);
    }
    if let TypeRef::Defined(id) = simple
        && let TypeKind::Simple(SimpleType {
            variety: Variety::List(item),
            ..
        }) = &schema.type_def(id).kind
    {
        return (false, is(*item, AtomicType::IdRef));
    }
    (false, false)
}

/// A tree that validation produced: the input's nodes with what
/// validation found about each.
struct ValidatedTree {
    id: TreeId,
    inner: Arc<dyn TreeSource>,
    info: HashMap<NodeKey, NodeInfo>,
}

impl fmt::Debug for ValidatedTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedTree")
            .field("id", &self.id)
            .field("nodes", &self.info.len())
            .finish_non_exhaustive()
    }
}

impl TreeSource for ValidatedTree {
    fn tree_id(&self) -> TreeId {
        self.id
    }

    fn root(&self) -> NodeKey {
        self.inner.root()
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        self.inner.kind(node)
    }

    fn name(&self, node: NodeKey) -> Option<QName> {
        self.inner.name(node)
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.parent(node)
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.first_child(node)
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.next_sibling(node)
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.first_attribute(node)
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.inner.next_attribute(node)
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        self.inner.in_scope_namespaces(node)
    }

    fn string_value(&self, node: NodeKey) -> String {
        self.inner.string_value(node)
    }

    fn base_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.inner.base_uri(node)
    }

    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.inner.document_uri(node)
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        self.inner.compare(a, b)
    }

    fn type_annotation(&self, node: NodeKey) -> Option<TypeAnnotation> {
        match self.info.get(&node) {
            Some(i) => Some(i.annotation.clone()),
            None => self.inner.type_annotation(node),
        }
    }

    fn typed_value(&self, node: NodeKey) -> Option<Vec<AtomicValue>> {
        match self.info.get(&node) {
            Some(i) => i.typed.clone(),
            None => self.inner.typed_value(node),
        }
    }

    fn nilled(&self, node: NodeKey) -> Option<bool> {
        match self.info.get(&node) {
            Some(i) if self.kind(node) == NodeKind::Element => Some(i.nilled),
            _ => self.inner.nilled(node),
        }
    }

    fn is_id(&self, node: NodeKey) -> bool {
        self.info
            .get(&node)
            .map_or_else(|| self.inner.is_id(node), |i| i.is_id)
    }

    fn is_idrefs(&self, node: NodeKey) -> bool {
        self.info
            .get(&node)
            .map_or_else(|| self.inner.is_idrefs(node), |i| i.is_idrefs)
    }
}

/// The types of a content model's element particles, by name.
fn element_types(schema: &Schema, p: &Particle, out: &mut HashMap<Name, TypeRef>) {
    match &p.term {
        Term::Element(id) => {
            let d = schema.element_decl(*id);
            out.entry(d.name.clone()).or_insert(d.type_def);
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
    if schema.annotation(t).derives_from(&schema.annotation(base)) {
        return true;
    }
    match base {
        TypeRef::Defined(id) => match &schema.type_def(id).kind {
            TypeKind::Simple(SimpleType {
                variety: Variety::Union(members),
                ..
            }) => members.iter().any(|m| derived(schema, t, *m)),
            _ => false,
        },
        _ => false,
    }
}
