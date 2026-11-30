//! The built-in schema types, as far as static analysis needs them.
//!
//! Urdr is not schema-aware yet, so the in-scope schema types are exactly
//! the built-in types of XML Schema 1.1 and XPath 3.1 in the `xs` namespace.

/// How a built-in type may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TypeKind {
    /// A concrete atomic type, or a union type of atomic types
    /// (`xs:numeric`, `xs:error`): allowed in a sequence type, as a cast
    /// target and as a constructor function.
    Atomic,
    /// A list type (`xs:NMTOKENS`): a cast target and constructor function,
    /// but not an item type.
    List,
    /// `xs:anyAtomicType` and `xs:NOTATION`: item types, but abstract, so no
    /// cast target (`XPST0080`) and no constructor function.
    AbstractAtomic,
    /// `xs:anySimpleType`: neither an item type nor a cast target (`XPST0080`).
    AnySimple,
    /// `xs:anyType` and `xs:untyped`: complex types, only usable in
    /// `element(*, T)` tests.
    Complex,
}

const TYPES: &[(&str, TypeKind)] = {
    use TypeKind::*;
    &[
        ("anyType", Complex),
        ("untyped", Complex),
        ("anySimpleType", AnySimple),
        ("anyAtomicType", AbstractAtomic),
        ("NOTATION", AbstractAtomic),
        ("untypedAtomic", Atomic),
        ("numeric", Atomic),
        ("error", Atomic),
        ("string", Atomic),
        ("normalizedString", Atomic),
        ("token", Atomic),
        ("language", Atomic),
        ("NMTOKEN", Atomic),
        ("Name", Atomic),
        ("NCName", Atomic),
        ("ID", Atomic),
        ("IDREF", Atomic),
        ("ENTITY", Atomic),
        ("boolean", Atomic),
        ("decimal", Atomic),
        ("integer", Atomic),
        ("nonPositiveInteger", Atomic),
        ("negativeInteger", Atomic),
        ("long", Atomic),
        ("int", Atomic),
        ("short", Atomic),
        ("byte", Atomic),
        ("nonNegativeInteger", Atomic),
        ("unsignedLong", Atomic),
        ("unsignedInt", Atomic),
        ("unsignedShort", Atomic),
        ("unsignedByte", Atomic),
        ("positiveInteger", Atomic),
        ("float", Atomic),
        ("double", Atomic),
        ("duration", Atomic),
        ("yearMonthDuration", Atomic),
        ("dayTimeDuration", Atomic),
        ("dateTime", Atomic),
        ("dateTimeStamp", Atomic),
        ("time", Atomic),
        ("date", Atomic),
        ("gYearMonth", Atomic),
        ("gYear", Atomic),
        ("gMonthDay", Atomic),
        ("gDay", Atomic),
        ("gMonth", Atomic),
        ("hexBinary", Atomic),
        ("base64Binary", Atomic),
        ("anyURI", Atomic),
        ("QName", Atomic),
        ("NMTOKENS", List),
        ("IDREFS", List),
        ("ENTITIES", List),
    ]
};

/// The kind of the built-in type `xs:local`, if there is one.
pub(crate) fn xs_type(local: &str) -> Option<TypeKind> {
    TYPES.iter().find(|(n, _)| *n == local).map(|(_, k)| *k)
}

/// The local names of the built-in types, for "did you mean" in messages.
pub(crate) fn xs_type_names() -> impl Iterator<Item = &'static str> {
    TYPES.iter().map(|(n, _)| *n)
}

/// Code points with Unicode digit value zero (general category `Nd`), the
/// valid values of the `zero-digit` decimal-format property.
pub(crate) const ZERO_DIGITS: &[u32] = &[
    0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66,
    0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90,
    0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
    0x104A0, 0x10D30, 0x11066, 0x110F0, 0x11136, 0x111D0, 0x112F0, 0x11450, 0x114D0, 0x11650,
    0x116C0, 0x11730, 0x118E0, 0x11950, 0x11C50, 0x11D50, 0x11DA0, 0x11F50, 0x16A60, 0x16AC0,
    0x16B50, 0x1D7CE, 0x1D7D8, 0x1D7E2, 0x1D7EC, 0x1D7F6, 0x1E140, 0x1E2F0, 0x1E4F0, 0x1E950,
    0x1FBF0,
];
