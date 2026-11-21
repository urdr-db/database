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
mod read;
mod s4s;
mod simple;
mod validate;

pub use components::{
    AttributeDecl, AttributeId, AttributeUse, ComplexType, Content, Derivation, ElementDecl,
    ElementId, Name, Namespaces, Particle, Process, Schema, SimpleType, Term, TypeDef, TypeId,
    TypeKind, TypeRef, ValueConstraint, Variety, Wildcard, WildcardId,
};
pub use error::{SchemaError, SchemaErrorKind, ValidationError, ValidationErrorKind};
pub use read::{NoDocuments, SchemaResolver, load, load_with};
pub use validate::validate;
