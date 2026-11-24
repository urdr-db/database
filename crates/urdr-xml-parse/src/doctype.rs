//! The declarations of a document type definition, as the parser read
//! them (XML 1.0 sections 3.2 to 3.3, 4.2 and 4.7), for DTD validation
//! (package SA-10, module `dtd` of `urdr-xml-validate`).
//!
//! [`Parser::document_type`](crate::Parser::document_type) and
//! [`parse_document`](crate::tree::parse_document) give the model of a
//! document's DTD. The parser itself does not validate: it keeps every
//! declaration, in order and with duplicates, and notes the few validity
//! problems only it can see (decision `dtd-validation`), such as a
//! standalone document that relies on an external declaration, or a
//! CDATA section where only elements may appear.

/// The declarations of a DTD: the internal subset, then the external
/// subset and the external parameter entities it reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DocumentType {
    /// The root element type the document type declaration names.
    pub name: String,
    /// Public identifier of the external subset.
    pub public_id: Option<String>,
    /// System identifier of the external subset.
    pub system_id: Option<String>,
    /// Element type declarations in the order read, duplicates included.
    pub elements: Vec<ElementDecl>,
    /// Attribute definitions in the order read, duplicates included (the
    /// first one for an element type and name binds).
    pub attributes: Vec<AttributeDecl>,
    /// Notation declarations in the order read.
    pub notations: Vec<NotationDecl>,
    /// General entity declarations in the order read (the first one for a
    /// name binds).
    pub entities: Vec<EntityDecl>,
    /// `standalone="yes"` in the XML declaration.
    pub standalone: bool,
    /// The document was read with namespace processing, so names in
    /// `ID`, `IDREF`, `ENTITY` and `NOTATION` values must have no colon
    /// (Namespaces in XML 1.0, section 7).
    pub namespaces: bool,
    /// `false` when part of the DTD was not read: an external subset or
    /// parameter entity without a resolver. Declarations after it are
    /// missing, so validity cannot be decided.
    pub complete: bool,
    /// Validity problems the parser saw that a tree cannot show; see the
    /// [module documentation](self).
    pub problems: Vec<String>,
}

/// `<!ELEMENT name content>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementDecl {
    /// The element type, as written (`prefix:local` included).
    pub name: String,
    /// What its content may be.
    pub content: ContentSpec,
    /// Declared in the external subset or an external parameter entity.
    pub external: bool,
}

/// The content of an element type declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentSpec {
    /// `EMPTY`.
    Empty,
    /// `ANY`.
    Any,
    /// `(#PCDATA | a | b)*`: text mixed with these element types (none
    /// for `(#PCDATA)`), in order, duplicates included.
    Mixed(Vec<String>),
    /// Element content: a group of element types.
    Children(ContentParticle),
}

/// A name or a group in element content, with how often it occurs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentParticle {
    /// The name or group.
    pub term: ContentTerm,
    /// `?`, `*`, `+` or once.
    pub occurs: Occurs,
}

/// What a content particle is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentTerm {
    /// An element type.
    Name(String),
    /// `(a, b, c)`.
    Sequence(Vec<ContentParticle>),
    /// `(a | b | c)`.
    Choice(Vec<ContentParticle>),
}

/// How often a content particle occurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occurs {
    /// Exactly once.
    Once,
    /// `?`.
    Optional,
    /// `*`.
    ZeroOrMore,
    /// `+`.
    OneOrMore,
}

/// One attribute definition of `<!ATTLIST element ...>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeDecl {
    /// The element type.
    pub element: String,
    /// The attribute name.
    pub name: String,
    /// The declared type.
    pub ty: AttType,
    /// `#REQUIRED`, `#IMPLIED`, `#FIXED` or a default.
    pub default: DefaultDecl,
    /// Declared in the external subset or an external parameter entity.
    pub external: bool,
}

/// The declared type of an attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttType {
    /// `CDATA`.
    Cdata,
    /// `ID`.
    Id,
    /// `IDREF`.
    Idref,
    /// `IDREFS`.
    Idrefs,
    /// `ENTITY`.
    Entity,
    /// `ENTITIES`.
    Entities,
    /// `NMTOKEN`.
    Nmtoken,
    /// `NMTOKENS`.
    Nmtokens,
    /// `NOTATION (a | b)`, the names in order.
    Notation(Vec<String>),
    /// `(a | b)`, the tokens in order.
    Enumeration(Vec<String>),
}

/// The default declaration of an attribute. Values are normalized as the
/// attribute's type asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultDecl {
    /// `#REQUIRED`.
    Required,
    /// `#IMPLIED`.
    Implied,
    /// `#FIXED "value"`.
    Fixed(String),
    /// `"value"`.
    Value(String),
}

impl DefaultDecl {
    /// The default value, if there is one.
    #[must_use]
    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Fixed(v) | Self::Value(v) => Some(v),
            Self::Required | Self::Implied => None,
        }
    }
}

/// `<!NOTATION name ...>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotationDecl {
    /// The notation name.
    pub name: String,
    /// Public identifier.
    pub public_id: Option<String>,
    /// System identifier.
    pub system_id: Option<String>,
}

/// An unparsed entity (`<!ENTITY name SYSTEM "..." NDATA notation>`), as
/// XDM keeps it in the `unparsed-entities` property of a document node
/// (XDM 3.1, section 6.1.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnparsedEntity {
    /// The entity name.
    pub name: String,
    /// The system identifier, resolved against the base URI of the entity
    /// the declaration is in when it is relative.
    pub system_id: String,
    /// The public identifier, if one is declared.
    pub public_id: Option<String>,
}

/// `<!ENTITY name ...>`, a general entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityDecl {
    /// The entity name.
    pub name: String,
    /// For an unparsed entity, the notation after `NDATA`.
    pub notation: Option<String>,
    /// Declared in the external subset or an external parameter entity.
    pub external: bool,
}
