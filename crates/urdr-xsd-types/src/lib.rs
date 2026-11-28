//! XSD built-in atomic types: lexical forms, canonical output, casting and
//! value comparison.
//!
//! Layer: 1. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! The values themselves are defined in `urdr-xdm` ([`AtomicValue`]); this
//! crate gives them their XML Schema 1.1 meaning (decision D15):
//!
//! - [`parse`] reads a string in a type's lexical space, applying its
//!   whitespace facet and checking its facets (`FORG0001` otherwise).
//! - [`to_string`] gives the string value: the canonical lexical form, or
//!   XPath's special rules for `xs:double` and `xs:float`.
//! - [`cast`] and [`castable`] implement the casting table of Functions
//!   and Operators 3.1, section 19.
//! - [`compare`] implements the value comparisons `eq`, `ne`, `lt`, `le`,
//!   `gt` and `ge` between atomic values.
//! - [`ordering`] gives in one answer what `lt` and `gt` say of a pair,
//!   for sorting.
//! - [`restriction`] checks the constraining facets of user-defined simple
//!   types, with XML Schema's own equality and order of values.
//!
//! Dates follow XML Schema 1.1: year 0000 exists and means 1 BCE.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod canonical;
mod cast;
mod compare;
pub mod facets;
mod lexical;
pub mod restriction;

pub use canonical::to_string;
pub use cast::{cast, castable};
pub use compare::{Comparison, compare, ordering};
pub use lexical::{
    NoPrefixes, PrefixResolver, add_days, collapse, days_in_month, parse, parse_decimal,
    parse_double, parse_float, parse_integer, parse_qname, whitespace,
};
pub use urdr_xdm::{AtomicType, AtomicValue, XdmError, XdmResult};

/// `FORG0001` for a string that is not a valid `ty`.
pub(crate) fn invalid(ty: AtomicType, s: &str) -> XdmError {
    XdmError::new("FORG0001", format!("'{s}' is not a valid {ty}"))
}
