//! The schema component model: what a set of XSD documents describes,
//! with every name resolved.
//!
//! Components refer to each other by index into the [`Schema`]'s tables,
//! so recursive content models (an element whose type contains the same
//! element) need no reference cycles. Each user-defined or built-in list
//! type also has a [`TypeAnnotation`] object, which validated nodes link to
//! (decision `type-annotations`).

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::{
    AtomicType, AtomicValue, ContentVariety, QName, SchemaType, SchemaTypeId, TypeAnnotation,
};
use urdr_xsd_types::restriction::Facets;

use super::identity::Paths;
use crate::xpath::{CompiledXPath, XPathStaticContext};

/// An expanded name: namespace URI (empty for none) and local name.
pub type Name = (Arc<str>, Arc<str>);

/// Index of a type definition in [`Schema::types`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(pub(crate) usize);

/// Index of an element declaration in [`Schema::elements`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ElementId(pub(crate) usize);

/// Index of an element wildcard in [`Schema::wildcards`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WildcardId(pub(crate) usize);

/// Index of an identity constraint in [`Schema::identity_constraints`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConstraintId(pub(crate) usize);

/// Index of an attribute declaration in [`Schema::attributes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AttributeId(pub(crate) usize);

/// A reference to a type definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeRef {
    /// `xs:anyType`.
    AnyType,
    /// `xs:anySimpleType`.
    AnySimpleType,
    /// A built-in atomic type.
    Builtin(AtomicType),
    /// A type in the schema's table: user-defined, or a built-in list type.
    Defined(TypeId),
}

/// A type definition in the schema's table.
#[derive(Debug)]
pub struct TypeDef {
    /// The object validated nodes link to.
    pub annotation: TypeAnnotation,
    /// The same object, with the fields reading the schema fills in.
    pub(crate) info: Arc<TypeInfo>,
    /// What the type allows.
    pub kind: TypeKind,
}

/// Simple or complex.
#[derive(Debug)]
pub enum TypeKind {
    /// A simple type.
    Simple(SimpleType),
    /// A complex type.
    Complex(ComplexType),
}

/// A simple type definition in the schema's table: user-defined, or a
/// built-in list type.
#[derive(Debug)]
pub struct SimpleType {
    /// Atomic, list or union.
    pub variety: Variety,
    /// The facets in effect: the type's own and those of its base types.
    pub facets: Box<Facets>,
    /// The facets marked `fixed`, which types derived from this one may not
    /// change, by facet name.
    pub fixed: Vec<&'static str>,
    /// The derivations `final` forbids: any of `restriction`, `list`,
    /// `union` and `extension`.
    pub final_derivations: Vec<&'static str>,
    /// For an atomic type, the number its values link to (decision
    /// `user-type-values`).
    pub value_type: Option<SchemaTypeId>,
    /// Its assertion facets (`xs:assertion`), its base's included: XPath
    /// tests every value must pass, with the value bound to `$value`.
    pub assertions: Vec<Assertion>,
}

/// An assertion: an `xs:assert` on a complex type or an `xs:assertion`
/// facet on a simple type, compiled through the caller's
/// [`XPathCompiler`](crate::xpath::XPathCompiler) (SA-09).
#[derive(Debug, Clone)]
pub struct Assertion {
    /// The XPath expression, as written.
    pub test: Arc<str>,
    /// The static context it was compiled in, for comparing type tables.
    pub(crate) context: Arc<XPathStaticContext>,
    pub(crate) compiled: Arc<dyn CompiledXPath>,
}

impl TypeAlternative {
    /// Whether two type alternatives are equivalent (§3.12.6, Type
    /// Alternatives Equivalent): the same type, and tests written the same
    /// in the same static context, or both defaults.
    pub(crate) fn equivalent(&self, other: &Self) -> bool {
        self.type_def == other.type_def
            && match (&self.test, &other.test) {
                (None, None) => true,
                (Some(a), Some(b)) => a.test == b.test && a.context == b.context,
                _ => false,
            }
    }
}

/// Whether two type tables are equivalent: both empty, or alternative by
/// alternative.
pub(crate) fn same_type_tables(a: &[TypeAlternative], b: &[TypeAlternative]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.equivalent(y))
}

/// The variety of a simple type.
#[derive(Debug, Clone)]
pub enum Variety {
    /// Values of one atomic type; the built-in type is the nearest
    /// built-in ancestor, which gives values their representation.
    Atomic(AtomicType),
    /// A list of values of the item type, separated by whitespace.
    List(TypeRef),
    /// A value of the first member type that accepts it.
    Union(Vec<TypeRef>),
}

/// A complex type definition.
#[derive(Debug)]
pub struct ComplexType {
    /// The type it is derived from: `xs:anyType` for a type that names
    /// none.
    pub base: TypeRef,
    /// How it is derived from its base.
    pub derivation: Derivation,
    /// The derivations `final` forbids: `extension`, `restriction` or
    /// both.
    pub final_derivations: Vec<&'static str>,
    /// Whether the type is abstract: no element may have it as its type
    /// (only types derived from it, through `xsi:type`).
    pub is_abstract: bool,
    /// The substitutions it prohibits (`block`, else `blockDefault`):
    /// `extension`, `restriction` or both. A type derived from it by a
    /// prohibited method cannot replace it through `xsi:type` or a
    /// substitution group.
    pub block: Vec<&'static str>,
    /// What the element's children may be.
    pub content: Content,
    /// The attributes the type declares.
    pub attributes: Vec<AttributeUse>,
    /// The attributes it allows besides those, if any (`xs:anyAttribute`).
    pub attribute_wildcard: Option<Wildcard>,
    /// Elements it allows besides those of its content model
    /// (`xs:openContent`, `xs:defaultOpenContent`).
    pub open_content: Option<OpenContent>,
    /// Its assertions (`xs:assert`), its base's included: XPath tests an
    /// element of the type must pass, run on the element's validated
    /// subtree.
    pub assertions: Vec<Assertion>,
}

/// Open content: a wildcard whose elements may appear among the children
/// a content model allows (`interleave`), or after them (`suffix`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenContent {
    /// Anywhere, rather than only at the end.
    pub interleave: bool,
    /// What it allows.
    pub wildcard: WildcardId,
}

/// How a complex type is derived from its base type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Derivation {
    /// By adding to its content and attributes.
    Extension,
    /// By allowing less than it.
    Restriction,
}

/// A complex type's content type.
#[derive(Debug, Clone)]
pub enum Content {
    /// No children.
    Empty,
    /// Text only, of a simple type.
    Simple(TypeRef),
    /// Child elements, as the particle allows; text between them only when
    /// `mixed`.
    Elements {
        /// The content model.
        particle: Particle,
        /// Whether text may appear between the child elements.
        mixed: bool,
    },
    /// Anything: the content of `xs:anyType`.
    Any,
}

impl Content {
    /// The variety of the content type (XSD 1.1 §3.4.1): an element-only
    /// content model that allows nothing is empty.
    pub fn variety(&self) -> ContentVariety {
        match self {
            Content::Empty => ContentVariety::Empty,
            Content::Simple(_) => ContentVariety::Simple,
            Content::Elements { mixed: true, .. } | Content::Any => ContentVariety::Mixed,
            Content::Elements { particle, .. } if particle.allows_nothing() => {
                ContentVariety::Empty
            }
            Content::Elements { .. } => ContentVariety::ElementOnly,
        }
    }
}

impl Particle {
    /// Whether the particle matches only the empty sequence: a group with
    /// no particles, or nothing but such groups.
    fn allows_nothing(&self) -> bool {
        self.max == Some(0)
            || match &self.term {
                Term::Sequence(ps) | Term::Choice(ps) | Term::All(ps) => {
                    ps.iter().all(Particle::allows_nothing)
                }
                _ => false,
            }
    }
}

/// A term with its occurrence range.
///
/// Two particles are equal when their trees are: the constraints on
/// content models depend only on that, so a schema that uses one model
/// in many places checks it once.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Particle {
    /// `minOccurs`.
    pub min: u32,
    /// `maxOccurs`, or `None` for `unbounded`.
    pub max: Option<u32>,
    /// What occurs.
    pub term: Term,
}

/// What a particle holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Term {
    /// An element.
    Element(ElementId),
    /// Each in order.
    Sequence(Vec<Particle>),
    /// One of them.
    Choice(Vec<Particle>),
    /// Each, in any order.
    All(Vec<Particle>),
    /// Any element the wildcard allows (`xs:any`).
    Any(WildcardId),
}

/// A wildcard: which names it allows and how what it allows is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wildcard {
    /// The namespaces it allows.
    pub namespaces: Namespaces,
    /// Names it does not allow (`notQName`).
    pub not_names: Vec<Name>,
    /// `##defined` in `notQName`: no name with a global declaration.
    pub not_defined: bool,
    /// `##definedSibling` in `notQName`: no name an element particle of
    /// the same content model has.
    pub not_sibling: bool,
    /// `processContents`.
    pub process: Process,
}

/// The namespaces a wildcard allows; the empty string stands for no
/// namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Namespaces {
    /// Every namespace, and none.
    Any,
    /// Only these.
    Only(Vec<Arc<str>>),
    /// All but these.
    Not(Vec<Arc<str>>),
}

impl Namespaces {
    /// Whether the namespace `ns` is allowed.
    pub fn allows(&self, ns: &str) -> bool {
        match self {
            Namespaces::Any => true,
            Namespaces::Only(l) => l.iter().any(|n| **n == *ns),
            Namespaces::Not(l) => !l.iter().any(|n| **n == *ns),
        }
    }
}

/// How the elements or attributes a wildcard allows are checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Process {
    /// Each must have a global declaration and is validated against it.
    Strict,
    /// Each is validated against its global declaration if there is one.
    Lax,
    /// Not checked at all.
    Skip,
}

/// An attribute a complex type allows.
#[derive(Debug, Clone)]
pub struct AttributeUse {
    /// Whether the attribute must be present.
    pub required: bool,
    /// The declaration.
    pub declaration: AttributeId,
    /// The use's default or fixed value: its own, else the declaration's.
    pub value: Option<ValueConstraint>,
    /// Whether the attribute is inherited (`inheritable`): its own, else
    /// the declaration's. Type alternatives of descendants see it.
    pub inheritable: bool,
}

/// A default or fixed value (`@default`, `@fixed`).
#[derive(Debug, Clone)]
pub struct ValueConstraint {
    /// Fixed: an instance may only have this value. Otherwise a default.
    pub fixed: bool,
    /// The value as written, whitespace normalized by the type.
    pub lexical: String,
    /// The typed value, checked against the type when the schema was read.
    pub values: Vec<AtomicValue>,
}

/// An element declaration, global or local.
#[derive(Debug)]
pub struct ElementDecl {
    /// The element's expanded name.
    pub name: Name,
    /// Its type.
    pub type_def: TypeRef,
    /// Whether `xsi:nil` may be used.
    pub nillable: bool,
    /// Its default or fixed value.
    pub value: Option<ValueConstraint>,
    /// The substitutions it blocks (`block`): any of `extension`,
    /// `restriction` and `substitution`.
    pub block: Vec<&'static str>,
    /// Its identity constraints (`xs:unique`, `xs:key`, `xs:keyref`).
    pub identity_constraints: Vec<ConstraintId>,
    /// Whether it is abstract: an element must use a member of its
    /// substitution group instead.
    pub is_abstract: bool,
    /// The derivations its substitution group's members may not use
    /// (`final`, else `finalDefault`): `extension`, `restriction` or both.
    pub final_derivations: Vec<&'static str>,
    /// The heads of the substitution groups it belongs to
    /// (`substitutionGroup`).
    pub heads: Vec<ElementId>,
    /// Its type table (`xs:alternative`, §3.12): the first alternative
    /// whose test holds gives an element its type; one without a test
    /// (the last) is the default. Empty for none: the element has
    /// `type_def`.
    pub alternatives: Vec<TypeAlternative>,
}

/// A type alternative (`xs:alternative`): a type and the XPath test, run
/// on the element and its attributes, that selects it. A default
/// alternative has no test.
#[derive(Debug, Clone)]
pub struct TypeAlternative {
    /// The test; `None` for the default alternative.
    pub test: Option<Assertion>,
    /// The type it selects.
    pub type_def: TypeRef,
}

/// An identity constraint: the elements its selector selects, below an
/// element of the declaration that has it, must have distinct values of
/// its fields (`unique`), all fields and distinct values (`key`), or
/// values that a key or unique constraint has (`keyref`).
#[derive(Debug)]
pub struct IdentityConstraint {
    /// Its expanded name.
    pub name: Name,
    /// Which kind.
    pub category: Category,
    /// `xs:selector`: the elements it applies to.
    pub selector: Paths,
    /// `xs:field`s: what makes up each element's value.
    pub fields: Vec<Paths>,
}

/// The kind of an identity constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    /// `xs:unique`.
    Unique,
    /// `xs:key`.
    Key,
    /// `xs:keyref`, and the key or unique constraint it refers to.
    KeyRef(ConstraintId),
}

/// An attribute declaration, global or local.
#[derive(Debug)]
pub struct AttributeDecl {
    /// The attribute's expanded name.
    pub name: Name,
    /// Its simple type.
    pub type_def: TypeRef,
    /// Its default or fixed value.
    pub value: Option<ValueConstraint>,
    /// Whether it is inherited by default (`inheritable`).
    pub inheritable: bool,
}

/// A schema: the components built from one or more schema documents.
#[derive(Debug, Default)]
pub struct Schema {
    pub(crate) types: Vec<TypeDef>,
    pub(crate) elements: Vec<ElementDecl>,
    pub(crate) attributes: Vec<AttributeDecl>,
    pub(crate) wildcards: Vec<Wildcard>,
    pub(crate) identity_constraints: Vec<IdentityConstraint>,
    pub(crate) global_elements: HashMap<Name, ElementId>,
    pub(crate) global_attributes: HashMap<Name, AttributeId>,
    /// The attributes of the XML namespace (`xml:lang`, `xml:space`,
    /// `xml:base`, `xml:id`) that every schema knows for lax assessment and
    /// wildcards without importing that namespace, when its documents do
    /// not declare them (maintainer's choice, 23 Nov 2026). They are not
    /// global declarations of the schema: `schema-attribute(xml:id)` and
    /// a `ref` still need an import.
    pub(crate) builtin_xml_attributes: HashMap<Name, AttributeId>,
    pub(crate) global_types: HashMap<Name, TypeRef>,
    /// The notation declarations (`xs:notation`), by name: their public
    /// and system identifiers. Values of `xs:NOTATION` types name them.
    pub(crate) notations: HashMap<Name, (Option<String>, Option<String>)>,
    /// For each global element declaration that is abstract or the head
    /// of a substitution group: the declarations an element particle
    /// naming it matches (itself unless abstract, and the members of its
    /// group that it does not block), by name.
    pub(crate) substitutes: HashMap<ElementId, HashMap<Name, ElementId>>,
    /// For each head of a substitution group: every declaration in its
    /// group, itself included, abstract and blocked ones too, by name.
    /// Element Declarations Consistent and Unique Particle Attribution
    /// count them all (XSD 1.1, bug 4337).
    pub(crate) groups: HashMap<ElementId, HashMap<Name, ElementId>>,
}

impl Schema {
    /// Whether the schema has a global element or attribute declaration
    /// or a type definition in `namespace` (empty for no namespace).
    pub fn has_namespace(&self, namespace: &str) -> bool {
        self.global_elements
            .keys()
            .chain(self.global_attributes.keys())
            .chain(self.global_types.keys())
            .any(|n| &*n.0 == namespace)
    }

    /// The global element declaration named `name`.
    pub fn element(&self, namespace: &str, local: &str) -> Option<ElementId> {
        self.global_elements
            .get(&(Arc::from(namespace), Arc::from(local)))
            .copied()
    }

    /// The attribute declaration lax assessment and wildcards use for an
    /// attribute named `name`: the global declaration, or for the XML
    /// namespace the built-in one.
    pub(crate) fn lax_attribute_decl(&self, name: &Name) -> Option<AttributeId> {
        self.global_attributes
            .get(name)
            .or_else(|| self.builtin_xml_attributes.get(name))
            .copied()
    }

    /// The global attribute declaration named `name`.
    pub fn attribute(&self, namespace: &str, local: &str) -> Option<AttributeId> {
        self.global_attributes
            .get(&(Arc::from(namespace), Arc::from(local)))
            .copied()
    }

    /// The global type definition named `name`, built-in types included.
    pub fn type_named(&self, namespace: &str, local: &str) -> Option<TypeRef> {
        self.global_types
            .get(&(Arc::from(namespace), Arc::from(local)))
            .copied()
            .or_else(|| builtin(namespace, local))
    }

    /// The atomic types the union type named `{namespace}local` takes
    /// its values from: its member types, and those of members that are
    /// unions themselves, each as `Q{uri}local`, sorted and without
    /// repeats. `None` when the type is not a union, has facets of its
    /// own, or has a member that is neither a named atomic type nor such
    /// a union. Two unions with the same answer accept the same values,
    /// so each is a subtype of the other (XPath 3.1, section 2.5.6.2).
    #[must_use]
    pub fn union_members(&self, namespace: &str, local: &str) -> Option<Vec<String>> {
        let t = self.type_named(namespace, local)?;
        let mut names = Vec::new();
        self.members_of(t, true, &mut names)?;
        names.sort();
        names.dedup();
        Some(names)
    }

    fn members_of(&self, t: TypeRef, top: bool, names: &mut Vec<String>) -> Option<()> {
        match t {
            TypeRef::Builtin(a) if !top => {
                names.push(format!(
                    "Q{{http://www.w3.org/2001/XMLSchema}}{}",
                    a.local_name()
                ));
                Some(())
            }
            TypeRef::Defined(id) => match &self.types[id.0].kind {
                TypeKind::Simple(st) => match &st.variety {
                    Variety::Union(members) if no_facets(&st.facets) => members
                        .iter()
                        .try_for_each(|m| self.members_of(*m, false, names)),
                    Variety::Atomic(_) if !top => {
                        let name = self.types[id.0].info.name.as_ref()?;
                        names.push(format!(
                            "Q{{{}}}{}",
                            name.namespace().unwrap_or(""),
                            name.local_name()
                        ));
                        Some(())
                    }
                    _ => None,
                },
                TypeKind::Complex(_) => None,
            },
            _ => None,
        }
    }

    /// The declaration an element named `name` matches where a content
    /// model has the element particle `particle`: the particle's own, or a
    /// member of its substitution group (Substitution Group OK
    /// (Transitive), §3.3.6.3).
    pub fn substitute(&self, particle: ElementId, name: &Name) -> Option<ElementId> {
        match self.substitutes.get(&particle) {
            Some(members) => members.get(name).copied(),
            None => (self.elements[particle.0].name == *name).then_some(particle),
        }
    }

    /// The declaration named `name` in the substitution group of
    /// `particle`, whether or not it may appear in its place.
    pub(crate) fn in_group(&self, particle: ElementId, name: &Name) -> Option<ElementId> {
        match self.groups.get(&particle) {
            Some(members) => members.get(name).copied(),
            None => (self.elements[particle.0].name == *name).then_some(particle),
        }
    }

    /// Every declaration in the substitution group of `particle`, itself
    /// included.
    pub fn whole_group(&self, particle: ElementId) -> Vec<ElementId> {
        match self.groups.get(&particle) {
            Some(members) => {
                let mut v: Vec<ElementId> = members.values().copied().collect();
                v.sort_by_key(|e| e.0);
                v
            }
            None => vec![particle],
        }
    }

    /// The declarations an element particle naming `particle` matches.
    pub fn substitution_group(&self, particle: ElementId) -> Vec<ElementId> {
        match self.substitutes.get(&particle) {
            Some(members) => {
                let mut v: Vec<ElementId> = members.values().copied().collect();
                v.sort_by_key(|e| e.0);
                v
            }
            None => vec![particle],
        }
    }

    /// An element declaration.
    pub fn element_decl(&self, id: ElementId) -> &ElementDecl {
        &self.elements[id.0]
    }

    /// An attribute declaration.
    pub fn attribute_decl(&self, id: AttributeId) -> &AttributeDecl {
        &self.attributes[id.0]
    }

    /// An identity constraint.
    pub fn identity_constraint(&self, id: ConstraintId) -> &IdentityConstraint {
        &self.identity_constraints[id.0]
    }

    /// An element wildcard.
    pub fn wildcard(&self, id: WildcardId) -> &Wildcard {
        &self.wildcards[id.0]
    }

    /// Whether `wildcard` allows the element or attribute name `name`,
    /// apart from `##definedSibling`, which depends on the content model.
    pub(crate) fn wildcard_allows(&self, wildcard: &Wildcard, name: &Name, element: bool) -> bool {
        wildcard.namespaces.allows(&name.0)
            && !wildcard.not_names.contains(name)
            && !(wildcard.not_defined
                && if element {
                    self.global_elements.contains_key(name)
                } else {
                    self.global_attributes.contains_key(name)
                })
    }

    /// A type definition of the table.
    pub fn type_def(&self, id: TypeId) -> &TypeDef {
        &self.types[id.0]
    }

    /// Whether values of the simple type `t` (or of the simple content of
    /// the complex type `t`) depend on namespace bindings: `t` is derived
    /// from `xs:QName` or `xs:NOTATION`, or is a list or union with such
    /// an item or member type.
    #[must_use]
    pub fn is_namespace_sensitive(&self, t: TypeRef) -> bool {
        match t {
            TypeRef::Builtin(a) => matches!(a, AtomicType::QName | AtomicType::Notation),
            TypeRef::Defined(id) => match &self.type_def(id).kind {
                TypeKind::Simple(st) => match &st.variety {
                    Variety::Atomic(a) => matches!(a, AtomicType::QName | AtomicType::Notation),
                    Variety::List(item) => self.is_namespace_sensitive(*item),
                    Variety::Union(members) => {
                        members.iter().any(|m| self.is_namespace_sensitive(*m))
                    }
                },
                TypeKind::Complex(ct) => match ct.content {
                    Content::Simple(st) => self.is_namespace_sensitive(st),
                    _ => false,
                },
            },
            TypeRef::AnyType | TypeRef::AnySimpleType => false,
        }
    }

    /// The annotation object of a type reference.
    pub fn annotation(&self, t: TypeRef) -> TypeAnnotation {
        match t {
            TypeRef::AnyType => TypeAnnotation::AnyType,
            TypeRef::AnySimpleType => TypeAnnotation::AnySimpleType,
            TypeRef::Builtin(a) => TypeAnnotation::Atomic(a),
            TypeRef::Defined(id) => self.types[id.0].annotation.clone(),
        }
    }

    /// Whether `t` is `base` or derived from it (Type Derivation OK,
    /// §3.4.6.5 and §3.16.6.3): through restrictions only unless
    /// `extension`. A simple type derived from a member of a union counts
    /// as derived from the union.
    pub(crate) fn derives(&self, t: TypeRef, base: TypeRef, extension: bool) -> bool {
        if t == base {
            return true;
        }
        if let TypeRef::Defined(id) = t
            && let TypeKind::Complex(ct) = &self.types[id.0].kind
        {
            if !extension && ct.derivation == Derivation::Extension {
                return false;
            }
            return ct.base != t && self.derives(ct.base, base, extension);
        }
        if t == TypeRef::AnyType {
            return false;
        }
        // A simple type.
        if base == TypeRef::AnyType {
            return true;
        }
        if self.annotation(t).derives_from(&self.annotation(base)) {
            return true;
        }
        match base {
            TypeRef::Defined(id) => match &self.types[id.0].kind {
                // Only a union without facets of its own (§3.16.6.3,
                // 2.2.4.3): one restricted by facets may reject what its
                // members accept.
                TypeKind::Simple(SimpleType {
                    variety: Variety::Union(members),
                    facets,
                    ..
                }) if no_facets(facets) => members.iter().any(|m| self.derives(t, *m, extension)),
                _ => false,
            },
            _ => false,
        }
    }

    /// The derivation methods used on the way from `t` up to `base`;
    /// `None` if `t` is not derived from `base`. Derivations of simple
    /// types count as `restriction`.
    fn derivation_methods(&self, t: TypeRef, base: TypeRef) -> Option<Vec<&'static str>> {
        let mut methods = Vec::new();
        let mut cur = t;
        // Each step goes up one base; a chain is never longer than the
        // table (the reader rejects circular derivations).
        for _ in 0..=self.types.len() + 1 {
            if cur == base {
                return Some(methods);
            }
            if let TypeRef::Defined(id) = cur
                && let TypeKind::Complex(ct) = &self.types[id.0].kind
            {
                methods.push(match ct.derivation {
                    Derivation::Extension => "extension",
                    Derivation::Restriction => "restriction",
                });
                if ct.base == cur {
                    return None;
                }
                cur = ct.base;
                continue;
            }
            // A simple type: derived by restriction, list or union.
            return (cur != TypeRef::AnyType && self.derives(cur, base, false)).then(|| {
                methods.push("restriction");
                methods
            });
        }
        None
    }

    /// Whether `t` is derived from `base` without any of the methods in
    /// `blocked` (Type Derivation OK, §3.4.6.5 and §3.16.6.3).
    pub(crate) fn derives_avoiding(&self, t: TypeRef, base: TypeRef, blocked: &[&str]) -> bool {
        self.derivation_methods(t, base)
            .is_some_and(|methods| !methods.iter().any(|m| blocked.contains(m)))
    }

    /// Lets each type keep the types its values can come from
    /// ([`TypeInfo::uses`]), once every type is complete.
    pub(crate) fn link_value_types(&self) {
        for def in &self.types {
            let refs: Vec<TypeRef> = match &def.kind {
                TypeKind::Simple(st) => match &st.variety {
                    Variety::Atomic(_) => Vec::new(),
                    Variety::List(item) => vec![*item],
                    Variety::Union(members) => members.clone(),
                },
                TypeKind::Complex(ct) => match &ct.content {
                    Content::Simple(t) => vec![*t],
                    _ => Vec::new(),
                },
            };
            let uses = refs
                .into_iter()
                .filter_map(|r| match r {
                    TypeRef::Defined(id) => match &self.types[id.0].annotation {
                        TypeAnnotation::Schema(t) => Some(Arc::clone(t)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            let _ = def.info.uses.set(uses);
        }
    }

    pub(crate) fn add_type(&mut self, info: TypeInfo, kind: TypeKind) -> TypeId {
        let info = Arc::new(info);
        self.types.push(TypeDef {
            annotation: TypeAnnotation::Schema(Arc::clone(&info) as Arc<dyn SchemaType>),
            info,
            kind,
        });
        TypeId(self.types.len() - 1)
    }
}

impl SimpleType {
    /// Whether the type restricts its base by any facet or assertion, as
    /// a pure union type may not (XPath 3.1, section 2.5.4.2).
    pub fn has_facets(&self) -> bool {
        !no_facets(&self.facets) || !self.assertions.is_empty()
    }
}

/// Whether a simple type has no facets at all.
fn no_facets(f: &Facets) -> bool {
    f.length.is_none()
        && f.min_length.is_none()
        && f.max_length.is_none()
        && f.patterns.is_empty()
        && f.enumeration.is_none()
        && f.white_space.is_none()
        && f.max_inclusive.is_none()
        && f.max_exclusive.is_none()
        && f.min_inclusive.is_none()
        && f.min_exclusive.is_none()
        && f.total_digits.is_none()
        && f.fraction_digits.is_none()
        && f.explicit_timezone.is_none()
}

/// The built-in types an XSD document can name, other than the list types
/// (which a [`Schema`] defines in its table when it first needs them).
pub(crate) fn builtin(namespace: &str, local: &str) -> Option<TypeRef> {
    if namespace != urdr_xdm::XS_NAMESPACE {
        return None;
    }
    match local {
        "anyType" => Some(TypeRef::AnyType),
        "anySimpleType" => Some(TypeRef::AnySimpleType),
        // Not XSD types: the data model's own.
        "untypedAtomic" | "untyped" => None,
        _ => AtomicType::from_local_name(local).map(TypeRef::Builtin),
    }
}

/// The identity of a schema-defined type, for the data model.
#[derive(Debug)]
pub(crate) struct TypeInfo {
    pub(crate) name: Option<QName>,
    pub(crate) base: TypeAnnotation,
    pub(crate) simple: bool,
    /// The content type variety of a complex type, once it is known.
    pub(crate) content: std::sync::OnceLock<ContentVariety>,
    /// An atomic type's place in the process-wide list values link to
    /// (`urdr_xdm::SchemaTypeId`), freed when the type is dropped, so
    /// compiling schemas again and again does not grow the list (security
    /// review finding L7).
    pub(crate) registered: std::sync::OnceLock<urdr_xdm::RegisteredType>,
    /// The types its values can come from besides its base chain: a list's
    /// item type, a union's members, a complex type's simple content. Kept
    /// so that a validated node, which holds its type, keeps alive every
    /// type its values link to after the schema itself is dropped.
    pub(crate) uses: std::sync::OnceLock<Vec<Arc<dyn SchemaType>>>,
}

impl SchemaType for TypeInfo {
    fn name(&self) -> Option<QName> {
        self.name.clone()
    }

    fn base(&self) -> TypeAnnotation {
        self.base.clone()
    }

    fn is_simple(&self) -> bool {
        self.simple
    }

    fn content_variety(&self) -> ContentVariety {
        match self.content.get() {
            _ if self.simple => ContentVariety::Simple,
            Some(v) => *v,
            None => ContentVariety::Mixed,
        }
    }
}

impl Wildcard {
    /// The intersection of two attribute wildcards (§3.10.6.4), keeping
    /// this one's `processContents`.
    pub(crate) fn intersect(&self, other: &Wildcard) -> Wildcard {
        use Namespaces::{Any, Not, Only};
        let namespaces = match (&self.namespaces, &other.namespaces) {
            (Any, n) | (n, Any) => n.clone(),
            (Only(a), Only(b)) => Only(a.iter().filter(|n| b.contains(n)).cloned().collect()),
            (Not(a), Not(b)) => Not(union(a, b)),
            (Only(a), Not(b)) | (Not(b), Only(a)) => {
                Only(a.iter().filter(|n| !b.contains(n)).cloned().collect())
            }
        };
        // A name either one disallows, if the other would allow it.
        let mut not_names: Vec<Name> = Vec::new();
        for n in self.not_names.iter().chain(&other.not_names) {
            if namespaces.allows(&n.0) && !not_names.contains(n) {
                not_names.push(n.clone());
            }
        }
        Wildcard {
            namespaces,
            not_names,
            not_defined: self.not_defined || other.not_defined,
            not_sibling: self.not_sibling || other.not_sibling,
            process: self.process,
        }
    }

    /// The union of two attribute wildcards (§3.10.6.3), keeping this
    /// one's `processContents`.
    pub(crate) fn union(&self, other: &Wildcard) -> Wildcard {
        use Namespaces::{Any, Not, Only};
        let namespaces = match (&self.namespaces, &other.namespaces) {
            (Any, _) | (_, Any) => Any,
            (Only(a), Only(b)) => Only(union(a, b)),
            (Not(a), Not(b)) => {
                let both: Vec<Arc<str>> = a.iter().filter(|n| b.contains(n)).cloned().collect();
                if both.is_empty() { Any } else { Not(both) }
            }
            (Only(a), Not(b)) | (Not(b), Only(a)) => {
                let left: Vec<Arc<str>> = b.iter().filter(|n| !a.contains(n)).cloned().collect();
                if left.is_empty() { Any } else { Not(left) }
            }
        };
        // A name both disallow, or one disallows and the other's
        // namespaces do not include.
        let mut not_names: Vec<Name> = Vec::new();
        for (n, o) in self
            .not_names
            .iter()
            .map(|n| (n, other))
            .chain(other.not_names.iter().map(|n| (n, self)))
        {
            let excluded = o.not_names.contains(n) || !o.namespaces.allows(&n.0);
            if excluded && !not_names.contains(n) {
                not_names.push(n.clone());
            }
        }
        Wildcard {
            namespaces,
            not_names,
            not_defined: self.not_defined && other.not_defined,
            not_sibling: self.not_sibling && other.not_sibling,
            process: self.process,
        }
    }

    /// Whether every name this wildcard allows, the other allows too
    /// (§3.10.6.2), apart from `processContents`.
    pub(crate) fn subset_of(&self, other: &Wildcard) -> bool {
        use Namespaces::{Any, Not, Only};
        let namespaces = match (&self.namespaces, &other.namespaces) {
            (_, Any) => true,
            (Only(a), Only(b)) => a.iter().all(|n| b.contains(n)),
            (Only(a), Not(b)) => a.iter().all(|n| !b.contains(n)),
            (Not(a), Not(b)) => b.iter().all(|n| a.contains(n)),
            (Any | Not(_), Only(_)) | (Any, Not(_)) => false,
        };
        namespaces
            && other
                .not_names
                .iter()
                .all(|n| self.not_names.contains(n) || !self.namespaces.allows(&n.0))
            && (!other.not_defined || self.not_defined)
            && (!other.not_sibling || self.not_sibling)
    }

    /// Whether this wildcard checks what it matches at least as strictly
    /// as the other.
    pub(crate) fn as_strict_as(&self, other: &Wildcard) -> bool {
        match other.process {
            Process::Strict => self.process == Process::Strict,
            Process::Lax => self.process != Process::Skip,
            Process::Skip => true,
        }
    }

    /// Whether two element wildcards can allow one name.
    pub(crate) fn overlaps(&self, other: &Wildcard) -> bool {
        use Namespaces::{Any, Not, Only};
        match (&self.namespaces, &other.namespaces) {
            (Only(a), Only(b)) => a.iter().any(|n| b.contains(n)),
            (Only(a), Not(b)) | (Not(b), Only(a)) => a.iter().any(|n| !b.contains(n)),
            (Only(a), Any) | (Any, Only(a)) => !a.is_empty(),
            (Any | Not(_), Any | Not(_)) => true,
        }
    }
}

fn union(a: &[Arc<str>], b: &[Arc<str>]) -> Vec<Arc<str>> {
    let mut out = a.to_vec();
    for n in b {
        if !out.contains(n) {
            out.push(n.clone());
        }
    }
    out
}
