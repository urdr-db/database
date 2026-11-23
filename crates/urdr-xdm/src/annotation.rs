//! Type annotations: the type a node has after schema validation.
//!
//! Without validation, elements are `xs:untyped` and attributes and text
//! `xs:untypedAtomic`. Validation (`urdr-xml-validate`, decision
//! `schema-types-in-memory`) can give a node any built-in or schema-defined
//! type. A node links to its type itself rather than naming it (decision
//! `type-annotations`), so a validated node can be checked anywhere, also
//! outside the query that validated it. Schema-defined types implement
//! [`SchemaType`]; this crate knows nothing else about schemas.

use std::fmt;
use std::num::NonZeroU32;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use crate::atomic::{AtomicType, XS_NAMESPACE};
use crate::qname::QName;

/// A type defined by a schema: a user-defined simple or complex type, or a
/// built-in type the data model has no variant for, such as `xs:NMTOKENS`.
pub trait SchemaType: Send + Sync + fmt::Debug {
    /// The type's name, or `None` for an anonymous type.
    fn name(&self) -> Option<QName>;

    /// The type it is derived from.
    fn base(&self) -> TypeAnnotation;

    /// Whether it is a simple type (atomic, list or union).
    fn is_simple(&self) -> bool;

    /// The variety of its content type. The default is
    /// [`ContentVariety::Simple`] for a simple type and
    /// [`ContentVariety::Mixed`], the content of `xs:anyType`, otherwise.
    fn content_variety(&self) -> ContentVariety {
        if self.is_simple() {
            ContentVariety::Simple
        } else {
            ContentVariety::Mixed
        }
    }
}

/// What the content of an element of a type may be (XSD 1.1, section
/// 3.4.1): `fn:deep-equal` compares two elements only when their types
/// have the same variety.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentVariety {
    /// No children.
    Empty,
    /// Text of a simple type: a simple type, or a complex type with
    /// simple content.
    Simple,
    /// Child elements only.
    ElementOnly,
    /// Child elements and text, as for `xs:anyType` and `xs:untyped`.
    Mixed,
}

/// The type annotation of a node.
#[derive(Clone)]
pub enum TypeAnnotation {
    /// `xs:anyType`, the root of the type hierarchy.
    AnyType,
    /// `xs:untyped`, the type of an element that was not validated.
    Untyped,
    /// `xs:anySimpleType`.
    AnySimpleType,
    /// A built-in atomic type, including `xs:untypedAtomic`.
    Atomic(AtomicType),
    /// A type defined by a schema.
    Schema(Arc<dyn SchemaType>),
}

impl TypeAnnotation {
    /// The type's name, or `None` for an anonymous schema type.
    pub fn name(&self) -> Option<QName> {
        let xs = |local: &str| Some(QName::new(Some(XS_NAMESPACE), Some("xs"), local));
        match self {
            TypeAnnotation::AnyType => xs("anyType"),
            TypeAnnotation::Untyped => xs("untyped"),
            TypeAnnotation::AnySimpleType => xs("anySimpleType"),
            TypeAnnotation::Atomic(t) => Some(t.qname()),
            TypeAnnotation::Schema(t) => t.name(),
        }
    }

    /// The type this one is derived from, or `None` for `xs:anyType`.
    pub fn base(&self) -> Option<TypeAnnotation> {
        match self {
            TypeAnnotation::AnyType => None,
            TypeAnnotation::Untyped | TypeAnnotation::AnySimpleType => {
                Some(TypeAnnotation::AnyType)
            }
            TypeAnnotation::Atomic(AtomicType::AnyAtomicType) => {
                Some(TypeAnnotation::AnySimpleType)
            }
            TypeAnnotation::Atomic(t) => Some(TypeAnnotation::Atomic(t.base())),
            TypeAnnotation::Schema(t) => Some(t.base()),
        }
    }

    /// The variety of the type's content: simple for a simple type, mixed
    /// for `xs:anyType` and `xs:untyped`.
    pub fn content_variety(&self) -> ContentVariety {
        match self {
            TypeAnnotation::AnyType | TypeAnnotation::Untyped => ContentVariety::Mixed,
            TypeAnnotation::AnySimpleType | TypeAnnotation::Atomic(_) => ContentVariety::Simple,
            TypeAnnotation::Schema(t) => t.content_variety(),
        }
    }

    /// Whether this is a simple type.
    pub fn is_simple(&self) -> bool {
        match self {
            TypeAnnotation::AnyType | TypeAnnotation::Untyped => false,
            TypeAnnotation::AnySimpleType | TypeAnnotation::Atomic(_) => true,
            TypeAnnotation::Schema(t) => t.is_simple(),
        }
    }

    /// Whether this type is `other` or derived from it, directly or through
    /// other types.
    pub fn derives_from(&self, other: &TypeAnnotation) -> bool {
        let mut current = Some(self.clone());
        while let Some(t) = current {
            if t.same(other) {
                return true;
            }
            current = t.base();
        }
        false
    }

    /// Type identity: built-in types by variant, schema types by object.
    fn same(&self, other: &TypeAnnotation) -> bool {
        match (self, other) {
            (TypeAnnotation::AnyType, TypeAnnotation::AnyType)
            | (TypeAnnotation::Untyped, TypeAnnotation::Untyped)
            | (TypeAnnotation::AnySimpleType, TypeAnnotation::AnySimpleType) => true,
            (TypeAnnotation::Atomic(a), TypeAnnotation::Atomic(b)) => a == b,
            (TypeAnnotation::Schema(a), TypeAnnotation::Schema(b)) => {
                std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
            }
            _ => false,
        }
    }
}

/// A schema-defined atomic type an [`AtomicValue`](crate::AtomicValue)
/// belongs to (decision `user-type-values`): a small number into a
/// process-wide list of such types, so values stay as small as values of
/// built-in types.
///
/// Types are listed once, when a schema is compiled, and stay listed until
/// the process ends; schemas are compiled once and cached, so the list
/// grows with the number of distinct schemas, not with queries or values.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SchemaTypeId(NonZeroU32);

fn registry() -> &'static RwLock<Vec<Arc<dyn SchemaType>>> {
    static TYPES: OnceLock<RwLock<Vec<Arc<dyn SchemaType>>>> = OnceLock::new();
    TYPES.get_or_init(|| RwLock::new(Vec::new()))
}

impl SchemaTypeId {
    /// Lists a schema-defined atomic type and gives its number.
    ///
    /// # Panics
    /// Never in practice: only when more than four billion types have been
    /// listed.
    pub fn register(t: Arc<dyn SchemaType>) -> SchemaTypeId {
        let mut types = registry().write().unwrap_or_else(PoisonError::into_inner);
        types.push(t);
        let n = u32::try_from(types.len()).ok().and_then(NonZeroU32::new);
        #[allow(clippy::expect_used)] // Four billion schema types.
        SchemaTypeId(n.expect("too many schema types"))
    }

    /// The type.
    pub fn get(self) -> Arc<dyn SchemaType> {
        let types = registry().read().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&types[self.0.get() as usize - 1])
    }

    /// The type as an annotation.
    pub fn annotation(self) -> TypeAnnotation {
        TypeAnnotation::Schema(self.get())
    }
}

impl fmt::Debug for SchemaTypeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.annotation())
    }
}

impl PartialEq for TypeAnnotation {
    fn eq(&self, other: &Self) -> bool {
        self.same(other)
    }
}

impl fmt::Debug for TypeAnnotation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(n) => match n.namespace() {
                Some(ns) => write!(f, "Q{{{ns}}}{}", n.local_name()),
                None => write!(f, "{}", n.local_name()),
            },
            None => write!(f, "{:?}", self.base()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Price;

    impl SchemaType for Price {
        fn name(&self) -> Option<QName> {
            Some(QName::new(Some("urn:shop"), None, "price"))
        }
        fn base(&self) -> TypeAnnotation {
            TypeAnnotation::Atomic(AtomicType::Decimal)
        }
        fn is_simple(&self) -> bool {
            true
        }
    }

    #[test]
    fn built_in_hierarchy() {
        let int = TypeAnnotation::Atomic(AtomicType::Int);
        assert!(int.derives_from(&TypeAnnotation::Atomic(AtomicType::Decimal)));
        assert!(int.derives_from(&TypeAnnotation::AnySimpleType));
        assert!(int.derives_from(&TypeAnnotation::AnyType));
        assert!(!int.derives_from(&TypeAnnotation::Untyped));
        assert!(TypeAnnotation::Untyped.derives_from(&TypeAnnotation::AnyType));
        assert!(!TypeAnnotation::AnyType.derives_from(&TypeAnnotation::Untyped));
        assert_eq!(TypeAnnotation::AnyType.base(), None);
    }

    #[test]
    fn schema_types_link_into_the_hierarchy() {
        let price = TypeAnnotation::Schema(Arc::new(Price));
        assert!(price.is_simple());
        assert!(price.derives_from(&price.clone()));
        assert!(price.derives_from(&TypeAnnotation::Atomic(AtomicType::Decimal)));
        assert!(!TypeAnnotation::Atomic(AtomicType::Decimal).derives_from(&price));
        // Two schema types are the same only when they are the same object.
        let other = TypeAnnotation::Schema(Arc::new(Price));
        assert!(!price.derives_from(&other));
        assert_eq!(format!("{price:?}"), "Q{urn:shop}price");
    }

    #[test]
    fn values_link_to_schema_types() {
        let id = SchemaTypeId::register(Arc::new(Price));
        let plain = crate::AtomicValue::decimal(crate::Decimal::from(5));
        let priced = plain.clone().with_schema_type(id);
        assert_eq!(priced.type_annotation(), AtomicType::Decimal);
        assert_eq!(priced.schema_type(), Some(id));
        assert_eq!(priced.annotation(), id.annotation());
        assert!(
            priced
                .annotation()
                .derives_from(&TypeAnnotation::Atomic(AtomicType::Decimal))
        );
        assert_eq!(
            plain.annotation(),
            TypeAnnotation::Atomic(AtomicType::Decimal)
        );
        assert_ne!(priced, plain, "the link is part of the representation");
        assert_eq!(priced.without_schema_type(), plain);
    }
}
