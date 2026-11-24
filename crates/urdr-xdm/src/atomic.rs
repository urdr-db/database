//! Atomic types and atomic values.

use std::fmt;
use std::sync::Arc;

use crate::annotation::{SchemaTypeId, TypeAnnotation};
use crate::datetime::{DateTime, Duration};
use crate::error::{XdmError, XdmResult};
use crate::numeric::{Decimal, Integer};
use crate::qname::QName;

/// The namespace URI of the XML Schema built-in types.
pub const XS_NAMESPACE: &str = "http://www.w3.org/2001/XMLSchema";

macro_rules! atomic_types {
    ($( $variant:ident => $name:literal, $base:ident, $payload:ident; )*) => {
        /// A built-in atomic type of XPath 3.1: the XSD 1.1 primitive types, the
        /// derived types XPath uses, and `xs:untypedAtomic`.
        ///
        /// The full type hierarchy (facets, casting) lives in `urdr-xsd-types`; this
        /// enum carries what the data model needs: the name, the base type and the
        /// representation of values of the type.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[non_exhaustive]
        pub enum AtomicType {
            $(
                #[doc = concat!("`xs:", $name, "`")]
                $variant,
            )*
        }

        impl AtomicType {
            /// Every built-in atomic type, in declaration order.
            pub const ALL: &'static [AtomicType] = &[$(AtomicType::$variant),*];

            /// The local name of the type in the XML Schema namespace.
            pub fn local_name(self) -> &'static str {
                match self { $(AtomicType::$variant => $name,)* }
            }

            /// The type this one is derived from. `xs:anyAtomicType` is its own base.
            pub fn base(self) -> AtomicType {
                match self { $(AtomicType::$variant => AtomicType::$base,)* }
            }

            /// The representation that values of this type use.
            pub fn payload_kind(self) -> PayloadKind {
                match self { $(AtomicType::$variant => PayloadKind::$payload,)* }
            }
        }
    };
}

atomic_types! {
    AnyAtomicType => "anyAtomicType", AnyAtomicType, None;
    UntypedAtomic => "untypedAtomic", AnyAtomicType, String;
    String => "string", AnyAtomicType, String;
    NormalizedString => "normalizedString", String, String;
    Token => "token", NormalizedString, String;
    Language => "language", Token, String;
    NmToken => "NMTOKEN", Token, String;
    Name => "Name", Token, String;
    NcName => "NCName", Name, String;
    Id => "ID", NcName, String;
    IdRef => "IDREF", NcName, String;
    Entity => "ENTITY", NcName, String;
    AnyUri => "anyURI", AnyAtomicType, String;
    Boolean => "boolean", AnyAtomicType, Boolean;
    Decimal => "decimal", AnyAtomicType, Decimal;
    Integer => "integer", Decimal, Integer;
    NonPositiveInteger => "nonPositiveInteger", Integer, Integer;
    NegativeInteger => "negativeInteger", NonPositiveInteger, Integer;
    Long => "long", Integer, Integer;
    Int => "int", Long, Integer;
    Short => "short", Int, Integer;
    Byte => "byte", Short, Integer;
    NonNegativeInteger => "nonNegativeInteger", Integer, Integer;
    UnsignedLong => "unsignedLong", NonNegativeInteger, Integer;
    UnsignedInt => "unsignedInt", UnsignedLong, Integer;
    UnsignedShort => "unsignedShort", UnsignedInt, Integer;
    UnsignedByte => "unsignedByte", UnsignedShort, Integer;
    PositiveInteger => "positiveInteger", NonNegativeInteger, Integer;
    Float => "float", AnyAtomicType, Float;
    Double => "double", AnyAtomicType, Double;
    Duration => "duration", AnyAtomicType, Duration;
    YearMonthDuration => "yearMonthDuration", Duration, Duration;
    DayTimeDuration => "dayTimeDuration", Duration, Duration;
    DateTime => "dateTime", AnyAtomicType, DateTime;
    DateTimeStamp => "dateTimeStamp", DateTime, DateTime;
    Date => "date", AnyAtomicType, DateTime;
    Time => "time", AnyAtomicType, DateTime;
    GYearMonth => "gYearMonth", AnyAtomicType, DateTime;
    GYear => "gYear", AnyAtomicType, DateTime;
    GMonthDay => "gMonthDay", AnyAtomicType, DateTime;
    GDay => "gDay", AnyAtomicType, DateTime;
    GMonth => "gMonth", AnyAtomicType, DateTime;
    HexBinary => "hexBinary", AnyAtomicType, Binary;
    Base64Binary => "base64Binary", AnyAtomicType, Binary;
    QName => "QName", AnyAtomicType, QName;
    Notation => "NOTATION", AnyAtomicType, QName;
}

impl AtomicType {
    /// Returns `true` if `self` is `other` or derived from it.
    pub fn is_subtype_of(self, other: AtomicType) -> bool {
        let mut t = self;
        loop {
            if t == other {
                return true;
            }
            if t == AtomicType::AnyAtomicType {
                return false;
            }
            t = t.base();
        }
    }

    /// The primitive type this type is derived from, such as `xs:decimal` for
    /// `xs:int`. `xs:untypedAtomic` and `xs:anyAtomicType` are their own primitive
    /// type, as in XPath.
    pub fn primitive(self) -> AtomicType {
        let mut t = self;
        while t.base() != AtomicType::AnyAtomicType {
            t = t.base();
        }
        t
    }

    /// The type's expanded name.
    pub fn qname(self) -> QName {
        QName::new(Some(XS_NAMESPACE), Some("xs"), self.local_name())
    }

    /// Looks up a built-in atomic type by its local name in the XML Schema namespace.
    pub fn from_local_name(name: &str) -> Option<AtomicType> {
        AtomicType::ALL
            .iter()
            .copied()
            .find(|t| t.local_name() == name)
    }
}

impl fmt::Display for AtomicType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "xs:{}", self.local_name())
    }
}

/// The representation a type's values use; one per [`Payload`] variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PayloadKind {
    /// No values: abstract types such as `xs:anyAtomicType`.
    None,
    /// [`Payload::String`].
    String,
    /// [`Payload::Boolean`].
    Boolean,
    /// [`Payload::Decimal`].
    Decimal,
    /// [`Payload::Integer`].
    Integer,
    /// [`Payload::Float`].
    Float,
    /// [`Payload::Double`].
    Double,
    /// [`Payload::Duration`].
    Duration,
    /// [`Payload::DateTime`].
    DateTime,
    /// [`Payload::Binary`].
    Binary,
    /// [`Payload::QName`].
    QName,
}

/// The value part of an atomic value, independent of its type annotation.
#[derive(Debug, Clone)]
pub enum Payload {
    /// Strings and every string-derived type, `xs:anyURI` and `xs:untypedAtomic`.
    String(Arc<str>),
    /// `xs:boolean`.
    Boolean(bool),
    /// `xs:decimal` (but not its integer subtypes).
    Decimal(Decimal),
    /// `xs:integer` and every integer subtype.
    Integer(Integer),
    /// `xs:float`.
    Float(f32),
    /// `xs:double`.
    Double(f64),
    /// `xs:duration` and its subtypes.
    Duration(Duration),
    /// Every date, time and Gregorian type.
    DateTime(DateTime),
    /// `xs:hexBinary` and `xs:base64Binary`.
    Binary(Arc<[u8]>),
    /// `xs:QName` and `xs:NOTATION`.
    QName(QName),
}

impl Payload {
    /// The kind of this payload.
    pub fn kind(&self) -> PayloadKind {
        match self {
            Payload::String(_) => PayloadKind::String,
            Payload::Boolean(_) => PayloadKind::Boolean,
            Payload::Decimal(_) => PayloadKind::Decimal,
            Payload::Integer(_) => PayloadKind::Integer,
            Payload::Float(_) => PayloadKind::Float,
            Payload::Double(_) => PayloadKind::Double,
            Payload::Duration(_) => PayloadKind::Duration,
            Payload::DateTime(_) => PayloadKind::DateTime,
            Payload::Binary(_) => PayloadKind::Binary,
            Payload::QName(_) => PayloadKind::QName,
        }
    }
}

/// An atomic value: a payload with its type annotation.
///
/// The constructor checks that the payload has the representation the type uses.
/// It does not check facets (for example that an `xs:byte` is within -128..=127);
/// that is the job of the casting and validation code in `urdr-xsd-types`.
///
/// `PartialEq` is representation equality: same type annotation and same payload,
/// with NaN equal to NaN and `-0` distinct from `+0` for floating-point values.
/// It is not any of the XPath comparison operators.
///
/// A value validated against a schema-defined atomic type also links to that
/// type ([`AtomicValue::schema_type`], decision `user-type-values`);
/// [`AtomicValue::type_annotation`] still gives its nearest built-in type,
/// which decides how it compares, sorts and casts.
#[derive(Debug, Clone)]
pub struct AtomicValue {
    ty: AtomicType,
    schema_type: Option<SchemaTypeId>,
    payload: Payload,
}

impl AtomicValue {
    /// Creates an atomic value, checking that the payload matches the type's representation.
    pub fn new(ty: AtomicType, payload: Payload) -> XdmResult<Self> {
        if ty.payload_kind() != payload.kind() {
            return Err(XdmError::new(
                "XPTY0004",
                format!("a {:?} value cannot be annotated as {ty}", payload.kind()),
            ));
        }
        Ok(Self {
            ty,
            schema_type: None,
            payload,
        })
    }

    /// An `xs:string`.
    pub fn string(value: impl Into<Arc<str>>) -> Self {
        Self {
            ty: AtomicType::String,
            schema_type: None,
            payload: Payload::String(value.into()),
        }
    }

    /// An `xs:untypedAtomic`.
    pub fn untyped(value: impl Into<Arc<str>>) -> Self {
        Self {
            ty: AtomicType::UntypedAtomic,
            schema_type: None,
            payload: Payload::String(value.into()),
        }
    }

    /// An `xs:anyURI`.
    pub fn any_uri(value: impl Into<Arc<str>>) -> Self {
        Self {
            ty: AtomicType::AnyUri,
            schema_type: None,
            payload: Payload::String(value.into()),
        }
    }

    /// An `xs:boolean`.
    pub fn boolean(value: bool) -> Self {
        Self {
            ty: AtomicType::Boolean,
            schema_type: None,
            payload: Payload::Boolean(value),
        }
    }

    /// An `xs:integer`.
    pub fn integer(value: impl Into<Integer>) -> Self {
        Self {
            ty: AtomicType::Integer,
            schema_type: None,
            payload: Payload::Integer(value.into()),
        }
    }

    /// An `xs:decimal`.
    pub fn decimal(value: Decimal) -> Self {
        Self {
            ty: AtomicType::Decimal,
            schema_type: None,
            payload: Payload::Decimal(value),
        }
    }

    /// An `xs:float`.
    pub fn float(value: f32) -> Self {
        Self {
            ty: AtomicType::Float,
            schema_type: None,
            payload: Payload::Float(value),
        }
    }

    /// An `xs:double`.
    pub fn double(value: f64) -> Self {
        Self {
            ty: AtomicType::Double,
            schema_type: None,
            payload: Payload::Double(value),
        }
    }

    /// An `xs:QName`.
    pub fn qname(value: QName) -> Self {
        Self {
            ty: AtomicType::QName,
            schema_type: None,
            payload: Payload::QName(value),
        }
    }

    /// The type annotation: the nearest built-in type of the value's type.
    pub fn type_annotation(&self) -> AtomicType {
        self.ty
    }

    /// The schema-defined type the value was validated against, if any.
    pub fn schema_type(&self) -> Option<SchemaTypeId> {
        self.schema_type
    }

    /// The value's type: its schema-defined type, or its built-in type.
    /// A value that outlives the schema it was validated against (which
    /// lets go of its types once nothing uses them, see [`SchemaTypeId`])
    /// has its built-in type.
    pub fn annotation(&self) -> TypeAnnotation {
        self.schema_type
            .and_then(SchemaTypeId::annotation)
            .unwrap_or(TypeAnnotation::Atomic(self.ty))
    }

    /// The same value as a value of the schema-defined type `t`, which must
    /// be derived from the value's built-in type (the caller checks).
    #[must_use]
    pub fn with_schema_type(mut self, t: SchemaTypeId) -> Self {
        self.schema_type = Some(t);
        self
    }

    /// The same value without its schema-defined type.
    #[must_use]
    pub fn without_schema_type(mut self) -> Self {
        self.schema_type = None;
        self
    }

    /// The payload.
    pub fn payload(&self) -> &Payload {
        &self.payload
    }

    /// The string payload, for string-like types (strings, `xs:anyURI`, `xs:untypedAtomic`).
    pub fn as_str(&self) -> Option<&str> {
        match &self.payload {
            Payload::String(s) => Some(s),
            _ => None,
        }
    }

    /// Returns `true` for values of `xs:float`, `xs:double`, `xs:decimal` or a subtype.
    pub fn is_numeric(&self) -> bool {
        matches!(
            self.payload,
            Payload::Decimal(_) | Payload::Integer(_) | Payload::Float(_) | Payload::Double(_)
        )
    }
}

impl PartialEq for AtomicValue {
    fn eq(&self, other: &Self) -> bool {
        if self.ty != other.ty || self.schema_type != other.schema_type {
            return false;
        }
        match (&self.payload, &other.payload) {
            (Payload::String(a), Payload::String(b)) => a == b,
            (Payload::Boolean(a), Payload::Boolean(b)) => a == b,
            (Payload::Decimal(a), Payload::Decimal(b)) => a == b,
            (Payload::Integer(a), Payload::Integer(b)) => a == b,
            (Payload::Float(a), Payload::Float(b)) => {
                a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
            }
            (Payload::Double(a), Payload::Double(b)) => {
                a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
            }
            (Payload::Duration(a), Payload::Duration(b)) => a == b,
            (Payload::DateTime(a), Payload::DateTime(b)) => a == b,
            (Payload::Binary(a), Payload::Binary(b)) => a == b,
            (Payload::QName(a), Payload::QName(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for AtomicValue {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hierarchy() {
        assert!(AtomicType::Byte.is_subtype_of(AtomicType::Integer));
        assert!(AtomicType::Byte.is_subtype_of(AtomicType::Decimal));
        assert!(!AtomicType::Byte.is_subtype_of(AtomicType::UnsignedByte));
        assert!(AtomicType::Id.is_subtype_of(AtomicType::String));
        assert_eq!(AtomicType::UnsignedByte.primitive(), AtomicType::Decimal);
        assert_eq!(
            AtomicType::DayTimeDuration.primitive(),
            AtomicType::Duration
        );
        assert_eq!(
            AtomicType::UntypedAtomic.primitive(),
            AtomicType::UntypedAtomic
        );
        for t in AtomicType::ALL {
            assert!(t.is_subtype_of(AtomicType::AnyAtomicType));
            assert_eq!(AtomicType::from_local_name(t.local_name()), Some(*t));
        }
    }

    #[test]
    fn payload_must_match_type() {
        assert!(AtomicValue::new(AtomicType::Byte, Payload::Integer(Integer::from(3))).is_ok());
        let err = AtomicValue::new(AtomicType::Byte, Payload::Boolean(true));
        assert_eq!(err.map_err(|e| e.code()), Err("XPTY0004"));
        assert!(AtomicValue::new(AtomicType::AnyAtomicType, Payload::Boolean(true)).is_err());
    }

    #[test]
    fn representation_equality() {
        assert_eq!(AtomicValue::double(f64::NAN), AtomicValue::double(f64::NAN));
        assert_ne!(AtomicValue::double(0.0), AtomicValue::double(-0.0));
        assert_ne!(AtomicValue::string("a"), AtomicValue::untyped("a"));
        assert_ne!(
            AtomicValue::integer(1),
            AtomicValue::decimal(Decimal::from(1))
        );
    }
}
