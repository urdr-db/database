//! Streaming pull-based executor and dynamic context.
//!
//! Layer: 5. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! [`evaluate`] runs a plan from `urdr-xq-plan` as a tree of lazy
//! iterators (decision 27): each operator pulls items from its inputs only
//! when its own consumer asks for the next item. A query that is stopped
//! after its first result does only the work for that result, and a
//! positional predicate such as `[1]` stops its input once it has matched.
//!
//! Operators that must see all of their input before they can answer
//! (sorting path results into document order, for example) collect it
//! first. Path expressions stream when they start from a single node and
//! take a forward axis step, which covers `/a/b` and `//a` from the
//! document node.
//!
//! Nodes come from any [`urdr_xdm::TreeSource`]; the evaluator never waits
//! for storage while it navigates (the node store loads a document before
//! the query runs).
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod axis;
mod eval;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

pub use urdr_xq_plan::{ERR_NAMESPACE, Span, URDR_NAMESPACE, VarName};

use urdr_xdm::{Item, NodeHandle, Sequence, XdmError};
use urdr_xq_plan::{Op, PlanError};

/// An error raised while running a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicError {
    /// The error code's namespace: [`ERR_NAMESPACE`] or [`URDR_NAMESPACE`].
    pub namespace: &'static str,
    /// The local part of the code, such as `XPTY0004`.
    pub code: &'static str,
    /// A human-readable message.
    pub message: String,
    /// The source span of the expression that raised it.
    pub span: Span,
}

impl DynamicError {
    /// A W3C error.
    #[must_use]
    pub fn w3c(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            namespace: ERR_NAMESPACE,
            code,
            message: message.into(),
            span,
        }
    }

    /// Wraps a data model error raised by the expression at `span`.
    #[must_use]
    pub fn from_xdm(e: &XdmError, span: Span) -> Self {
        Self::w3c(e.code(), e.message(), span)
    }

    /// The code with its conventional prefix, such as `err:XPTY0004`.
    #[must_use]
    pub fn prefixed_code(&self) -> String {
        let prefix = if self.namespace == URDR_NAMESPACE {
            "urdr"
        } else {
            "err"
        };
        format!("{prefix}:{}", self.code)
    }
}

impl From<PlanError> for DynamicError {
    fn from(e: PlanError) -> Self {
        Self {
            namespace: e.namespace,
            code: e.code,
            message: e.message,
            span: e.span,
        }
    }
}

impl fmt::Display for DynamicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.prefixed_code(), self.message)
    }
}

impl std::error::Error for DynamicError {}

/// The parts of the dynamic context supplied from outside the query.
#[derive(Debug, Clone, Default)]
pub struct DynamicContext {
    /// The initial context item, such as a document node; `None` leaves it
    /// absent (`XPDY0002` if the query uses it).
    pub context_item: Option<Item>,
    /// The implicit timezone, in minutes east of UTC.
    pub implicit_timezone: i16,
    /// Values of external variables, supplied by the host. An external
    /// variable with no entry here takes its default value, or raises
    /// `XPDY0002` if it has none.
    pub variables: HashMap<VarName, Sequence>,
    /// Results of the plan's index scans, looked up by the host before
    /// the query runs; `None` evaluates every scan's fallback path.
    pub index: Option<Arc<dyn IndexResults>>,
}

/// Index scan results the host supplies (the path index hook of P1-02).
///
/// The host looks up the scans that `urdr_xq_plan::index_scans` lists
/// before evaluation starts, because the evaluator never waits for storage.
/// Results come as an iterator, so a host may later hand them out in
/// batches.
pub trait IndexResults: fmt::Debug + Send + Sync {
    /// The nodes of scan `id` in the document whose document node is
    /// `root`, in document order without duplicates; `None` if the host
    /// has no result for that scan and document, in which case the
    /// evaluator walks the document instead.
    fn scan(
        &self,
        id: usize,
        root: &NodeHandle,
    ) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>>;
}

/// A lazy stream of result items. Errors end the stream.
pub type Items<'a> = Box<dyn Iterator<Item = Result<Item, DynamicError>> + 'a>;

/// Runs a plan. Nothing is evaluated until the first item is pulled.
pub fn evaluate<'a>(plan: &'a Op, context: &'a DynamicContext) -> Items<'a> {
    eval::run(plan, context)
}

/// Runs a plan to completion and collects the result.
///
/// # Errors
/// The first dynamic error.
pub fn evaluate_to_sequence(plan: &Op, context: &DynamicContext) -> Result<Sequence, DynamicError> {
    evaluate(plan, context)
        .collect::<Result<Vec<_>, _>>()
        .map(Sequence::from)
}
