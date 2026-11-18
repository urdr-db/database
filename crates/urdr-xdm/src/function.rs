//! Function items.
//!
//! This is a placeholder until the runtime (Phase 1) defines how function bodies
//! are represented. It fixes the parts of a function item the data model needs:
//! an optional name, an arity and identity.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use crate::qname::QName;

/// A function item: a named or anonymous function value.
///
/// The body is opaque to the data model; the runtime stores whatever it needs
/// and downcasts it back. Equality is identity: two function items are equal only
/// if they are clones of the same item.
#[derive(Clone)]
pub struct FunctionItem(Arc<FunctionInner>);

struct FunctionInner {
    name: Option<QName>,
    arity: usize,
    body: Arc<dyn Any + Send + Sync>,
}

impl FunctionItem {
    /// Creates a function item.
    pub fn new(name: Option<QName>, arity: usize, body: Arc<dyn Any + Send + Sync>) -> Self {
        Self(Arc::new(FunctionInner { name, arity, body }))
    }

    /// The function's name, or `None` for an anonymous function.
    pub fn name(&self) -> Option<&QName> {
        self.0.name.as_ref()
    }

    /// The number of arguments the function takes.
    pub fn arity(&self) -> usize {
        self.0.arity
    }

    /// The runtime's representation of the function body.
    pub fn body(&self) -> &Arc<dyn Any + Send + Sync> {
        &self.0.body
    }
}

impl PartialEq for FunctionItem {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for FunctionItem {}

impl fmt::Debug for FunctionItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.name {
            Some(name) => write!(f, "{name}#{}", self.0.arity),
            None => write!(f, "(anonymous function)#{}", self.0.arity),
        }
    }
}
