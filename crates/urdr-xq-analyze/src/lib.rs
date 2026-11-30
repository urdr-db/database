//! Static context, name resolution, static typing and version/feature checks.
//!
//! Layer: 5. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! [`analyze`] takes a module parsed by `urdr-xq-syntax` and the static
//! context it runs in, resolves every name in place (prefixes become
//! namespace URIs in [`Name::uri`](urdr_xq_syntax::ast::Name::uri)) and
//! raises the static errors of XQuery 3.1 and XPath 3.1 that need no static
//! typing: unknown functions, variables, types and prefixes, duplicate
//! declarations, misplaced or repeated prolog settings, invalid direct
//! constructors and so on. Library modules named by `import module` are
//! fetched through a [`ModuleResolver`], parsed and analyzed too. With
//! [`StaticContext::update`], it also checks the static rules of the XQuery
//! Update Facility 3.0 (`XUST0001` and the rest).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod analyze;
mod context;
mod error;
mod names;
mod output;
mod types;
mod update;

pub use analyze::{Program, analyze, analyze_program, analyze_query, analyze_with_libraries};
pub use context::{LibrarySource, ModuleResolver, NoModules, SchemaImportError, StaticContext};
pub use error::StaticError;
pub use names::{ExpandedName, ns, well_known_namespace};
pub use output::{OutputDeclarations, output_declarations};
