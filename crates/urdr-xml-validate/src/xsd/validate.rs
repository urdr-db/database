//! Validating documents against a schema (SA-03).
//!
//! This first part validates what the schema slice needs: elements and
//! attributes against the declarations [`load`](super::load) reads, content
//! models of sequences, choices and all groups, simple content of built-in
//! atomic and list types, `xsi:nil`, and ID and IDREF. Every other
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
use urdr_xsd_types::PrefixResolver;

use super::components::{
    AttributeUse, ComplexType, Content, ElementId, Name, Particle, Schema, SimpleType, Term,
    TypeKind, TypeRef,
};
use super::error::{ValidationError, ValidationErrorKind};
use super::read::XSI_NAMESPACE;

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

/// Resolves prefixes in QName values with an element's in-scope namespaces.
struct Scope(Vec<(Arc<str>, Arc<str>)>);

impl Scope {
    fn of(element: &NodeHandle) -> Self {
        Self(element.tree().in_scope_namespaces(element.key()))
    }
}

impl PrefixResolver for Scope {
    fn resolve(&self, prefix: &str) -> Option<String> {
        match self.0.iter().find(|(p, _)| &**p == prefix) {
            Some((_, uri)) => Some(uri.to_string()),
            None if prefix.is_empty() => Some(String::new()),
            None => None,
        }
    }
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
                self.attributes(node, None);
                self.simple_element(node, t, nil, &scope)
            }
            TypeRef::Defined(id) => match &self.schema.type_def(id).kind {
                TypeKind::Simple(_) => {
                    self.attributes(node, None);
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
        if is_id && let Some(values) = &typed {
            for value in values {
                self.id(node, value);
            }
        }
        if is_idrefs && let Some(values) = &typed {
            for value in values {
                self.idrefs
                    .push((node.clone(), urdr_xsd_types::to_string(value)));
            }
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

    /// Records an ID. In XSD 1.1 an ID belongs to the element whose
    /// attributes or children hold it, the parent of `node`; an element
    /// may have the same ID more than once, two elements may not
    /// (cvc-id.2).
    fn id(&mut self, node: &NodeHandle, value: &AtomicValue) {
        let id = urdr_xsd_types::to_string(value);
        let owner = node.parent().map(|p| p.key());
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
        match t {
            TypeRef::AnySimpleType | TypeRef::AnyType => vec![AtomicValue::untyped(text)],
            // Any string is in the lexical space of xs:anyAtomicType, the
            // union of the primitive types' lexical spaces.
            TypeRef::Builtin(AtomicType::AnyAtomicType) => vec![AtomicValue::untyped(text)],
            TypeRef::Builtin(a) => self.atomic(node, a, text, scope).into_iter().collect(),
            TypeRef::Defined(id) => match &self.schema.type_def(id).kind {
                TypeKind::Simple(SimpleType::List { item }) => {
                    let item = *item;
                    text.split_ascii_whitespace()
                        .flat_map(|part| self.simple_value(node, item, part, scope))
                        .collect()
                }
                TypeKind::Complex(_) => Vec::new(),
            },
        }
    }

    fn atomic(
        &mut self,
        node: &NodeHandle,
        a: AtomicType,
        text: &str,
        scope: &Scope,
    ) -> Option<AtomicValue> {
        match urdr_xsd_types::parse(a, text, scope) {
            Ok(v) => Some(v),
            Err(e) => {
                self.error(node, "cvc-datatype-valid.1", e.to_string());
                None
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
        self.attributes(node, Some(&ct.attributes));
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
        if let Err(at) = matched {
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
            return;
        }
        // Element Declarations Consistent: every declaration of a name in a
        // content model has the same type, so a child's declaration is the
        // first one with its name.
        let mut decls = HashMap::new();
        declarations(self.schema, particle, &mut decls);
        for (kid, name) in kids.iter().zip(&names) {
            if let Some(d) = decls.get(name) {
                self.element(kid, *d);
            }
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
    fn attributes(&mut self, node: &NodeHandle, uses: Option<&[AttributeUse]>) {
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
        if is_id {
            for value in &typed {
                self.id(a, value);
            }
        }
        if is_idrefs {
            for value in &typed {
                self.idrefs
                    .push((a.clone(), urdr_xsd_types::to_string(value)));
            }
        }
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
    match simple {
        TypeRef::Builtin(AtomicType::Id) => (true, false),
        TypeRef::Builtin(AtomicType::IdRef) => (false, true),
        TypeRef::Defined(id) => match &schema.type_def(id).kind {
            TypeKind::Simple(SimpleType::List {
                item: TypeRef::Builtin(AtomicType::IdRef),
            }) => (false, true),
            _ => (false, false),
        },
        _ => (false, false),
    }
}

/// The element declarations of a content model, by name.
fn declarations(schema: &Schema, p: &Particle, out: &mut HashMap<Name, ElementId>) {
    match &p.term {
        Term::Element(id) => {
            out.entry(schema.element_decl(*id).name.clone())
                .or_insert(*id);
        }
        Term::Sequence(ps) | Term::Choice(ps) | Term::All(ps) => {
            for p in ps {
                declarations(schema, p, out);
            }
        }
    }
}

/// The most states a content model may expand to. `minOccurs` and
/// `maxOccurs` are expanded into copies of their term; a model that would
/// need more is reported unsupported until SA-01 compiles models into
/// automata with counters.
const MAX_STATES: usize = 100_000;

/// A content model as a nondeterministic automaton (Thompson's
/// construction): matching keeps the set of states it can be in, so it
/// takes time in proportion to the children times the states, whatever
/// the model.
struct Nfa {
    /// Moves that read nothing.
    empty: Vec<Vec<usize>>,
    /// Moves that read one child with the declaration's name.
    moves: Vec<Vec<(ElementId, usize)>>,
    start: usize,
    accept: usize,
}

impl Nfa {
    fn build(schema: &Schema, p: &Particle) -> Option<Nfa> {
        let mut nfa = Nfa {
            empty: Vec::new(),
            moves: Vec::new(),
            start: 0,
            accept: 0,
        };
        let (start, accept) = nfa.particle(schema, p)?;
        nfa.start = start;
        nfa.accept = accept;
        Some(nfa)
    }

    fn state(&mut self) -> Option<usize> {
        if self.empty.len() >= MAX_STATES {
            return None;
        }
        self.empty.push(Vec::new());
        self.moves.push(Vec::new());
        Some(self.empty.len() - 1)
    }

    /// A fragment for a particle: its entry and exit states.
    fn particle(&mut self, schema: &Schema, p: &Particle) -> Option<(usize, usize)> {
        let start = self.state()?;
        let mut end = start;
        // The required copies, in a row.
        for _ in 0..p.min {
            let (s, e) = self.term(schema, &p.term)?;
            self.empty[end].push(s);
            end = e;
        }
        match p.max {
            // Then one copy that repeats or is skipped.
            None => {
                let (s, e) = self.term(schema, &p.term)?;
                let exit = self.state()?;
                self.empty[end].push(s);
                self.empty[end].push(exit);
                self.empty[e].push(s);
                self.empty[e].push(exit);
                end = exit;
            }
            // Then the optional copies, each of which may end the run.
            Some(max) => {
                let exit = self.state()?;
                for _ in p.min..max {
                    let (s, e) = self.term(schema, &p.term)?;
                    self.empty[end].push(s);
                    self.empty[end].push(exit);
                    end = e;
                }
                self.empty[end].push(exit);
                end = exit;
            }
        }
        Some((start, end))
    }

    fn term(&mut self, schema: &Schema, t: &Term) -> Option<(usize, usize)> {
        match t {
            Term::Element(id) => {
                let (s, e) = (self.state()?, self.state()?);
                self.moves[s].push((*id, e));
                let _ = schema;
                Some((s, e))
            }
            Term::Sequence(ps) => {
                let start = self.state()?;
                let mut end = start;
                for p in ps {
                    let (s, e) = self.particle(schema, p)?;
                    self.empty[end].push(s);
                    end = e;
                }
                Some((start, end))
            }
            Term::Choice(ps) => {
                let (start, end) = (self.state()?, self.state()?);
                for p in ps {
                    let (s, e) = self.particle(schema, p)?;
                    self.empty[start].push(s);
                    self.empty[e].push(end);
                }
                Some((start, end))
            }
            // The reader allows an all group only as a whole content model.
            Term::All(_) => None,
        }
    }

    /// The states reachable from `states` without reading.
    fn closure(&self, states: Vec<usize>) -> Vec<bool> {
        let mut seen = vec![false; self.empty.len()];
        let mut stack = states;
        while let Some(s) = stack.pop() {
            if !std::mem::replace(&mut seen[s], true) {
                stack.extend(self.empty[s].iter().copied());
            }
        }
        seen
    }

    /// Matches the children's names; `Err` with the index of the first
    /// child out of place (the number of children when more are needed).
    fn run(&self, schema: &Schema, names: &[Name]) -> Result<(), usize> {
        let mut current = self.closure(vec![self.start]);
        for (i, name) in names.iter().enumerate() {
            let next: Vec<usize> = current
                .iter()
                .enumerate()
                .filter(|(_, on)| **on)
                .flat_map(|(s, _)| self.moves[s].iter())
                .filter(|(id, _)| schema.element_decl(*id).name == *name)
                .map(|(_, t)| *t)
                .collect();
            if next.is_empty() {
                return Err(i);
            }
            current = self.closure(next);
        }
        if current[self.accept] {
            Ok(())
        } else {
            Err(names.len())
        }
    }
}

/// Matches the children against an all group: each particle's element in
/// any order, as often as its occurrence range allows.
fn all_group(
    schema: &Schema,
    group: &Particle,
    ps: &[Particle],
    names: &[Name],
) -> Result<(), usize> {
    if names.is_empty() && group.min == 0 {
        return Ok(());
    }
    let mut counts = vec![0u32; ps.len()];
    for (i, name) in names.iter().enumerate() {
        let k = ps.iter().enumerate().position(|(k, p)| {
            matches!(p.term, Term::Element(id) if schema.element_decl(id).name == *name)
                && p.max.is_none_or(|m| counts[k] < m)
        });
        match k {
            Some(k) => counts[k] += 1,
            None => return Err(i),
        }
    }
    if ps.iter().zip(&counts).all(|(p, c)| *c >= p.min) {
        Ok(())
    } else {
        Err(names.len())
    }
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
