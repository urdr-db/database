//! Serialization parameters declared in a query's prolog.

use urdr_xq_syntax::ast::{Module, PrologDecl};

use crate::context::StaticContext;
use crate::names::ns;

/// The serialization parameters a main module declares with
/// `declare option output:name "value";`, and the namespaces in scope for
/// the element names some of them list (`cdata-section-elements`,
/// `suppress-indentation`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutputDeclarations {
    /// `(local name, value)` in prolog order, `parameter-document` included.
    pub options: Vec<(String, String)>,
    /// Prefixes in scope: the static context's, then the prolog's.
    pub namespaces: Vec<(String, String)>,
    /// The default element namespace, or empty.
    pub default_element_namespace: String,
}

impl OutputDeclarations {
    /// The namespace of `prefix`; the empty prefix gives the default
    /// element namespace, or `None` when there is none.
    #[must_use]
    pub fn resolve(&self, prefix: &str) -> Option<String> {
        if prefix.is_empty() {
            return Some(self.default_element_namespace.clone()).filter(|u| !u.is_empty());
        }
        self.namespaces
            .iter()
            .rev()
            .find(|(p, _)| p == prefix)
            .map(|(_, u)| u.clone())
    }
}

/// Collects the output declarations of an analyzed module (names in it
/// must be resolved, as [`crate::analyze`] leaves them).
#[must_use]
pub fn output_declarations(module: &Module, ctx: &StaticContext) -> OutputDeclarations {
    let mut out = OutputDeclarations {
        options: Vec::new(),
        namespaces: ctx.namespaces.clone(),
        default_element_namespace: ctx.default_element_namespace.clone(),
    };
    for decl in &module.prolog {
        match decl {
            PrologDecl::Namespace { prefix, uri, .. } => {
                out.namespaces.push((prefix.clone(), uri.clone()));
            }
            PrologDecl::DefaultNamespace {
                element: true, uri, ..
            } => out.default_element_namespace.clone_from(uri),
            PrologDecl::Option { name, value, .. } if name.uri.as_deref() == Some(ns::OUTPUT) => {
                out.options.push((name.local.clone(), value.clone()));
            }
            _ => {}
        }
    }
    out
}
