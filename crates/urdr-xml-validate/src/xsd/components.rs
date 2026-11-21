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

use urdr_xdm::{AtomicType, AtomicValue, QName, SchemaType, SchemaTypeId, TypeAnnotation};
use urdr_xsd_types::restriction::Facets;

use super::identity::Paths;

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
    /// What the element's children may be.
    pub content: Content,
    /// The attributes the type declares.
    pub attributes: Vec<AttributeUse>,
    /// The attributes it allows besides those, if any (`xs:anyAttribute`).
    pub attribute_wildcard: Option<Wildcard>,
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

/// A term with its occurrence range.
#[derive(Debug, Clone)]
pub struct Particle {
    /// `minOccurs`.
    pub min: u32,
    /// `maxOccurs`, or `None` for `unbounded`.
    pub max: Option<u32>,
    /// What occurs.
    pub term: Term,
}

/// What a particle holds.
#[derive(Debug, Clone)]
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
    pub(crate) global_types: HashMap<Name, TypeRef>,
}

impl Schema {
    /// The global element declaration named `name`.
    pub fn element(&self, namespace: &str, local: &str) -> Option<ElementId> {
        self.global_elements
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
                TypeKind::Simple(SimpleType {
                    variety: Variety::Union(members),
                    ..
                }) => members.iter().any(|m| self.derives(t, *m, extension)),
                _ => false,
            },
            _ => false,
        }
    }

    pub(crate) fn add_type(&mut self, info: TypeInfo, kind: TypeKind) -> TypeId {
        self.types.push(TypeDef {
            annotation: TypeAnnotation::Schema(Arc::new(info)),
            kind,
        });
        TypeId(self.types.len() - 1)
    }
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
