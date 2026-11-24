//! XML Schema 1.1 (decision `xsd-version`): reading schema documents into
//! components ([`load`], SA-01) and validating documents against them
//! ([`validate`], SA-03).
//!
//! See `docs/work-packages/schema.md` for the plan and
//! `docs/xml/validation.md` for what is supported so far.

mod components;
mod content;
mod error;
mod facets;
mod identity;
mod outline;
mod read;
mod s4s;
mod simple;
mod validate;

pub use components::{
    Assertion, AttributeDecl, AttributeId, AttributeUse, Category, ComplexType, ConstraintId,
    Content, Derivation, ElementDecl, ElementId, IdentityConstraint, Name, Namespaces, OpenContent,
    Particle, Process, Schema, SimpleType, Term, TypeAlternative, TypeDef, TypeId, TypeKind,
    TypeRef, ValueConstraint, Variety, Wildcard, WildcardId,
};
pub use error::{SchemaError, SchemaErrorKind, ValidationError, ValidationErrorKind};
pub use identity::{NameTest, Path, Paths, Step};
pub use read::{
    MAX_DEPTH, MAX_DOCUMENTS, NoDocuments, SchemaResolver, builtin_schema, load, load_with,
    load_with_xpath,
};
pub use validate::{ValidationMode, validate, validate_constructed, validate_with};
