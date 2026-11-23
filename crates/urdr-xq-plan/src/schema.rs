//! Types and declarations of the in-scope schema definitions, as plans
//! name them (SA-06): a reference into the schema that defines them,
//! which the evaluator uses to test nodes and values and to cast.

use std::fmt;
use std::sync::Arc;

use urdr_xdm::{AtomicType, AtomicValue, TypeAnnotation};
use urdr_xml_validate::xsd::{self, TypeKind, TypeRef, Variety};
use urdr_xsd_types::PrefixResolver;

/// A type of the in-scope schema definitions.
#[derive(Clone)]
pub struct SchemaTypeRef {
    /// The schema that defines it.
    pub schema: Arc<xsd::Schema>,
    /// The type.
    pub ty: TypeRef,
}

impl SchemaTypeRef {
    /// The type's annotation object, which validated nodes and values
    /// link to.
    #[must_use]
    pub fn annotation(&self) -> TypeAnnotation {
        self.schema.annotation(self.ty)
    }

    /// Whether `a`, a node's or a value's type, is this type or derived
    /// from it. Types are the same object when the node was validated
    /// against this schema; a named type also matches a type of the same
    /// name along `a`'s base types, as when the node was validated against
    /// another copy of the same schema.
    #[must_use]
    pub fn admits(&self, a: &TypeAnnotation) -> bool {
        admits(&self.annotation(), a)
    }

    /// Whether `v` is a value of this simple type: its type is this type,
    /// derived from it, or (for a union) from one of its members.
    #[must_use]
    pub fn matches_value(&self, v: &AtomicValue) -> bool {
        self.admits_atomic(&v.annotation())
    }

    /// Whether the atomic type `a` is this simple type, derived from it,
    /// or (for a union) from one of its members.
    #[must_use]
    pub fn admits_atomic(&self, a: &TypeAnnotation) -> bool {
        self.schema
            .atomic_members(self.ty)
            .into_iter()
            .any(|m| admits(&self.schema.annotation(m), a))
    }

    /// Whether this is a list type.
    #[must_use]
    pub fn is_list(&self) -> bool {
        matches!(self.simple(), Some(Variety::List(_)))
    }

    fn simple(&self) -> Option<&Variety> {
        match self.ty {
            TypeRef::Defined(id) => match &self.schema.type_def(id).kind {
                TypeKind::Simple(st) => Some(&st.variety),
                TypeKind::Complex(_) => None,
            },
            _ => None,
        }
    }

    /// The nearest built-in atomic type of the values of this type:
    /// `xs:anyAtomicType` for a union or a list.
    #[must_use]
    pub fn builtin(&self) -> AtomicType {
        match self.ty {
            TypeRef::Builtin(a) => a,
            _ => match self.simple() {
                Some(Variety::Atomic(a)) => *a,
                _ => AtomicType::AnyAtomicType,
            },
        }
    }

    /// `v` cast to this simple type (XPath 3.1 Functions, section 19.3):
    /// a string or untyped value is validated against the type as its
    /// lexical form; any other value is cast to each atomic member's
    /// built-in type in turn and its canonical form validated. A list type
    /// gives a value per item.
    ///
    /// # Errors
    /// `XPTY0004` when no cast is possible from `v`'s type, `FORG0001`
    /// when the value is not valid for the type, as `(code, message)`.
    pub fn cast(
        &self,
        v: &AtomicValue,
        prefixes: &dyn PrefixResolver,
    ) -> Result<Vec<AtomicValue>, (&'static str, String)> {
        let from = v.type_annotation();
        if from == AtomicType::UntypedAtomic || from.is_subtype_of(AtomicType::String) {
            let text = v.as_str().unwrap_or_default();
            return self
                .schema
                .simple_value(self.ty, text, prefixes)
                .map_err(|e| ("FORG0001", e));
        }
        if self.is_list() {
            return Err((
                "XPTY0004",
                format!("a value of type xs:{from} cannot be cast to a list type"),
            ));
        }
        let mut error = (
            "XPTY0004",
            format!("a value of type xs:{from} cannot be cast to {self}"),
        );
        for m in self.schema.atomic_members(self.ty) {
            let builtin = SchemaTypeRef {
                schema: Arc::clone(&self.schema),
                ty: m,
            }
            .builtin();
            let lexical = match urdr_xsd_types::cast(v, builtin, prefixes)
                .and_then(|c| urdr_xsd_types::cast(&c, AtomicType::String, prefixes))
            {
                Ok(s) => s,
                Err(e) => {
                    if e.code() != "XPTY0004" {
                        error = (e.code(), e.message().to_owned());
                    }
                    continue;
                }
            };
            match self
                .schema
                .simple_value(m, lexical.as_str().unwrap_or_default(), prefixes)
            {
                Ok(values) => return Ok(values),
                Err(e) => error = ("FORG0001", e),
            }
        }
        Err(error)
    }
}

/// Whether the type `a` is `target` or derived from it, by identity or,
/// for a named `target`, by name.
fn admits(target: &TypeAnnotation, a: &TypeAnnotation) -> bool {
    if a.derives_from(target) {
        return true;
    }
    let Some(name) = target.name() else {
        return false;
    };
    let mut t = Some(a.clone());
    while let Some(x) = t {
        if x.name().is_some_and(|n| {
            n.local_name() == name.local_name() && n.namespace() == name.namespace()
        }) {
            return true;
        }
        t = x.base();
    }
    false
}

impl PartialEq for SchemaTypeRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.schema, &other.schema) && self.ty == other.ty
    }
}

impl Eq for SchemaTypeRef {}

impl fmt::Display for SchemaTypeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.annotation().name() {
            Some(n) => match n.namespace() {
                Some(ns) if !ns.is_empty() => write!(f, "Q{{{ns}}}{}", n.local_name()),
                _ => write!(f, "{}", n.local_name()),
            },
            None => write!(f, "an anonymous type"),
        }
    }
}

impl fmt::Debug for SchemaTypeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SchemaTypeRef({self})")
    }
}

/// One declaration `schema-element(N)` or `schema-attribute(N)` accepts:
/// `N` itself, or (for an element) a member of its substitution group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaDecl {
    /// The declared name's namespace URI, empty for none.
    pub namespace: Arc<str>,
    /// The declared name's local part.
    pub local: Arc<str>,
    /// The declared type, which the node's type must be or derive from.
    pub ty: SchemaTypeRef,
    /// Whether the declaration is nillable, so a nilled element matches.
    pub nillable: bool,
}

/// The declarations `schema-element(N)` accepts, from the first schema
/// that declares `N`; `None` if none does.
#[must_use]
pub fn element_decls(
    schemas: &[Arc<xsd::Schema>],
    ns: &str,
    local: &str,
) -> Option<Vec<SchemaDecl>> {
    schemas.iter().find_map(|s| {
        let head = s.element(ns, local)?;
        Some(
            s.whole_group(head)
                .into_iter()
                .map(|id| {
                    let d = s.element_decl(id);
                    SchemaDecl {
                        namespace: Arc::clone(&d.name.0),
                        local: Arc::clone(&d.name.1),
                        ty: SchemaTypeRef {
                            schema: Arc::clone(s),
                            ty: d.type_def,
                        },
                        nillable: d.nillable,
                    }
                })
                .collect(),
        )
    })
}

/// The declaration `schema-attribute(N)` accepts; `None` if no schema
/// declares `N`.
#[must_use]
pub fn attribute_decl(schemas: &[Arc<xsd::Schema>], ns: &str, local: &str) -> Option<SchemaDecl> {
    schemas.iter().find_map(|s| {
        let d = s.attribute_decl(s.attribute(ns, local)?);
        Some(SchemaDecl {
            namespace: Arc::clone(&d.name.0),
            local: Arc::clone(&d.name.1),
            ty: SchemaTypeRef {
                schema: Arc::clone(s),
                ty: d.type_def,
            },
            nillable: false,
        })
    })
}

/// The type named `{ns}local` in the first schema that defines it.
#[must_use]
pub fn type_named(schemas: &[Arc<xsd::Schema>], ns: &str, local: &str) -> Option<SchemaTypeRef> {
    schemas.iter().find_map(|s| {
        Some(SchemaTypeRef {
            schema: Arc::clone(s),
            ty: s.type_named(ns, local)?,
        })
    })
}
