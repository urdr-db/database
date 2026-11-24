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
/// A type is listed when a schema is compiled. The list only points at
/// it: the type stays listed while it lives and its [`RegisteredType`],
/// which the type itself keeps, has not been dropped; then its place is
/// free for a later type. So the list holds the types still in use (by a
/// schema or by validated nodes), not those of every schema ever
/// compiled (security review finding L7). A number names the place and
/// how often it was reused, so a value that outlives its type never finds
/// another type there: [`SchemaTypeId::get`] gives `None` for it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SchemaTypeId(NonZeroU32);

/// Bits of a [`SchemaTypeId`] for the place in the list; the rest count
/// its reuses.
const PLACE_BITS: u32 = 20;
const PLACE_MASK: u32 = (1 << PLACE_BITS) - 1;
/// The most places: types of schemas in use at one time.
pub const MAX_SCHEMA_TYPES: usize = PLACE_MASK as usize;
/// The most times one place is used. A place used up is never used
/// again, so a number is never given twice.
const MAX_USES: u32 = 1 << (32 - PLACE_BITS);

#[derive(Default)]
struct Registry {
    /// Each place's type, if listed, and how many types it has held.
    places: Vec<(Option<std::sync::Weak<dyn SchemaType>>, u32)>,
    /// Places whose type was let go and that may hold another.
    free: Vec<usize>,
}

fn types() -> &'static RwLock<Registry> {
    static TYPES: OnceLock<RwLock<Registry>> = OnceLock::new();
    TYPES.get_or_init(RwLock::default)
}

fn registry() -> std::sync::RwLockWriteGuard<'static, Registry> {
    types().write().unwrap_or_else(PoisonError::into_inner)
}

/// More schema-defined atomic types are in use at once than
/// [`MAX_SCHEMA_TYPES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManySchemaTypes;

impl fmt::Display for TooManySchemaTypes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "more than {MAX_SCHEMA_TYPES} schema-defined atomic types are in use"
        )
    }
}

impl std::error::Error for TooManySchemaTypes {}

/// A listed schema type: it stays listed until this is dropped. The type
/// keeps it, so that it is dropped with the type.
pub struct RegisteredType {
    id: SchemaTypeId,
}

impl RegisteredType {
    /// The type's number.
    pub fn id(&self) -> SchemaTypeId {
        self.id
    }
}

impl fmt::Debug for RegisteredType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RegisteredType({:?})", self.id)
    }
}

impl Drop for RegisteredType {
    fn drop(&mut self) {
        let (place, _) = self.id.parts();
        let mut reg = registry();
        let entry = &mut reg.places[place];
        entry.0 = None;
        if entry.1 < MAX_USES {
            reg.free.push(place);
        }
    }
}

impl SchemaTypeId {
    /// Lists a schema-defined atomic type: its number finds it while it
    /// lives and the [`RegisteredType`] has not been dropped. The list
    /// does not keep the type alive; the type should keep the
    /// [`RegisteredType`], so that its place is freed with it.
    ///
    /// # Errors
    /// [`TooManySchemaTypes`] when [`MAX_SCHEMA_TYPES`] types are listed.
    pub fn register(t: &Arc<dyn SchemaType>) -> Result<RegisteredType, TooManySchemaTypes> {
        let mut reg = registry();
        let place = match reg.free.pop() {
            Some(place) => place,
            None if reg.places.len() < MAX_SCHEMA_TYPES => {
                reg.places.push((None, 0));
                reg.places.len() - 1
            }
            None => return Err(TooManySchemaTypes),
        };
        let entry = &mut reg.places[place];
        entry.0 = Some(Arc::downgrade(t));
        let uses = entry.1;
        entry.1 += 1;
        // `place + 1`, so the number is never zero.
        let n = (uses << PLACE_BITS) | (place as u32 + 1);
        let id = SchemaTypeId(NonZeroU32::new(n).ok_or(TooManySchemaTypes)?);
        Ok(RegisteredType { id })
    }

    /// How many places the list has: the most types listed at one time
    /// so far. For monitoring and tests.
    pub fn places() -> usize {
        types()
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .places
            .len()
    }

    /// The place and the use this number names.
    fn parts(self) -> (usize, u32) {
        let n = self.0.get();
        ((n & PLACE_MASK) as usize - 1, n >> PLACE_BITS)
    }

    /// The type, or `None` once it is no longer in use.
    pub fn get(self) -> Option<Arc<dyn SchemaType>> {
        let (place, uses) = self.parts();
        let reg = types().read().unwrap_or_else(PoisonError::into_inner);
        match reg.places.get(place) {
            // `1` past the use that listed it: the place was not reused.
            Some((Some(t), n)) if *n == uses + 1 => t.upgrade(),
            _ => None,
        }
    }

    /// The type as an annotation, or `None` once it is no longer in use.
    pub fn annotation(self) -> Option<TypeAnnotation> {
        self.get().map(TypeAnnotation::Schema)
    }
}

impl fmt::Debug for SchemaTypeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.annotation() {
            Some(a) => write!(f, "{a:?}"),
            None => write!(f, "SchemaTypeId({}, released)", self.0),
        }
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
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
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
        let price: Arc<dyn SchemaType> = Arc::new(Price);
        let registered = SchemaTypeId::register(&price).unwrap();
        let id = registered.id();
        let plain = crate::AtomicValue::decimal(crate::Decimal::from(5));
        let priced = plain.clone().with_schema_type(id);
        assert_eq!(priced.type_annotation(), AtomicType::Decimal);
        assert_eq!(priced.schema_type(), Some(id));
        assert_eq!(Some(priced.annotation()), id.annotation());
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

    #[test]
    fn released_types_leave_the_list() {
        // Security review finding L7: compiling schemas again and again
        // must not grow the list, and the list must not keep types alive.
        let price: Arc<dyn SchemaType> = Arc::new(Price);
        let first = SchemaTypeId::register(&price).unwrap();
        let old = first.id();
        let value = crate::AtomicValue::decimal(crate::Decimal::from(5)).with_schema_type(old);
        let held = Arc::downgrade(&price);
        drop(price);
        assert!(held.upgrade().is_none(), "the list does not keep the type");
        assert!(old.get().is_none());
        drop(first);
        // A value that outlived its type falls back to its built-in type.
        assert!(old.get().is_none());
        assert_eq!(
            value.annotation(),
            TypeAnnotation::Atomic(AtomicType::Decimal)
        );
        assert!(format!("{old:?}").contains("released"));

        let places = SchemaTypeId::places;
        let before = places();
        for _ in 0..10_000 {
            let t: Arc<dyn SchemaType> = Arc::new(Price);
            let r = SchemaTypeId::register(&t).unwrap();
            assert!(r.id().get().is_some());
            // A reused place never answers to an old number.
            assert!(old.get().is_none());
            assert_ne!(r.id(), old);
        }
        // Other tests may list types at the same time, but not thousands.
        assert!(places() < before + 100, "{before} -> {}", places());
    }
}
