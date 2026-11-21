//! XML Schema 1.1 (decision `xsd-version`): reading schema documents into
//! components ([`load`], SA-01).
//!
//! See `docs/work-packages/schema.md` for the plan and
//! `docs/xml/validation.md` for what is supported so far.

mod components;
mod error;
mod read;

pub use components::{
    AttributeDecl, AttributeId, AttributeUse, ComplexType, Content, ElementDecl, ElementId, Name,
    Particle, Schema, SimpleType, Term, TypeDef, TypeId, TypeKind, TypeRef,
};
pub use error::{SchemaError, SchemaErrorKind};
pub use read::load;
