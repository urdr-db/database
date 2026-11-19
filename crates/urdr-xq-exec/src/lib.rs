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
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::time::Instant;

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

    /// `urdr:CANC0001` or `urdr:TIME0001`.
    #[must_use]
    pub fn stopped(reason: StopReason, span: Span) -> Self {
        let (code, message) = match reason {
            StopReason::Cancelled => ("CANC0001", "the query was cancelled"),
            StopReason::TimedOut => ("TIME0001", "the query exceeded its time limit"),
        };
        Self {
            namespace: URDR_NAMESPACE,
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
    /// Lets another thread stop the query, or stops it at a deadline. The
    /// time it takes to pull result items out of [`evaluate`] counts, so a
    /// caller that waits between items should not use a deadline here.
    pub interrupt: Interrupt,
}

/// Why a query was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The client cancelled it: `urdr:CANC0001`.
    Cancelled,
    /// It ran past its time limit: `urdr:TIME0001`.
    TimedOut,
}

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const TIMED_OUT: u8 = 2;

/// How often [`Interrupt::check`] reads the clock: once every this many
/// calls, so a check stays a single atomic load most of the time.
const CLOCK_EVERY: u32 = 256;

#[derive(Debug, Default)]
struct InterruptState {
    stop: AtomicU8,
    calls: AtomicU32,
    deadline: Option<Instant>,
    /// A flag set elsewhere that means "cancelled".
    cancelled: Option<Arc<AtomicBool>>,
}

/// A stop signal for a running query, shared between the evaluator and
/// whoever may stop it. The evaluator checks it at every node an axis step
/// visits, so even a query that returns nothing for a long time stops
/// promptly.
#[derive(Debug, Clone, Default)]
pub struct Interrupt(Arc<InterruptState>);

impl Interrupt {
    /// An interrupt that never fires on its own.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// An interrupt that fires when `deadline` passes, if there is one,
    /// or when `cancelled` becomes true, if given. Both are looked at once
    /// every few hundred checks.
    #[must_use]
    pub fn with(deadline: Option<Instant>, cancelled: Option<Arc<AtomicBool>>) -> Self {
        Self(Arc::new(InterruptState {
            deadline,
            cancelled,
            ..InterruptState::default()
        }))
    }

    /// Stops the query. The first reason given wins.
    pub fn stop(&self, reason: StopReason) {
        let code = match reason {
            StopReason::Cancelled => CANCELLED,
            StopReason::TimedOut => TIMED_OUT,
        };
        let _ = self
            .0
            .stop
            .compare_exchange(RUNNING, code, Ordering::Relaxed, Ordering::Relaxed);
    }

    /// Why the query was stopped, if it was. Reads the clock.
    #[must_use]
    pub fn reason(&self) -> Option<StopReason> {
        if self
            .0
            .cancelled
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
        {
            self.stop(StopReason::Cancelled);
        }
        if let Some(deadline) = self.0.deadline {
            if Instant::now() >= deadline {
                self.stop(StopReason::TimedOut);
            }
        }
        match self.0.stop.load(Ordering::Relaxed) {
            CANCELLED => Some(StopReason::Cancelled),
            TIMED_OUT => Some(StopReason::TimedOut),
            _ => None,
        }
    }

    /// `Err` with `urdr:CANC0001` or `urdr:TIME0001` once the query should
    /// stop.
    ///
    /// # Errors
    /// The stop reason, as an error raised at `span`.
    pub fn check(&self, span: Span) -> Result<(), DynamicError> {
        let stopped = if self.0.calls.fetch_add(1, Ordering::Relaxed) % CLOCK_EVERY == 0 {
            self.reason()
        } else {
            match self.0.stop.load(Ordering::Relaxed) {
                RUNNING => None,
                CANCELLED => Some(StopReason::Cancelled),
                _ => Some(StopReason::TimedOut),
            }
        };
        match stopped {
            None => Ok(()),
            Some(reason) => Err(DynamicError::stopped(reason, span)),
        }
    }
}

/// Index scan results the host supplies (the index hook of P1-02).
///
/// The host looks up the scans that `urdr_xq_plan::index_scans` and
/// `urdr_xq_plan::range_scans` list before evaluation starts, because the
/// evaluator never waits for storage. Path and range scans share one
/// numbering.
/// Results come as an iterator, so a host may later hand them out in
/// batches.
pub trait IndexResults: fmt::Debug + Send + Sync {
    /// The nodes of scan `id` in the document whose document node is
    /// `root`, in document order without duplicates; `None` if the host
    /// has no result for that scan and document, in which case the
    /// evaluator runs the scan's fallback instead. A range scan's nodes
    /// may include nodes outside its range: the filters above it decide.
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

/// Runs a plan to completion and atomizes the result, as for the key of a
/// declared index.
///
/// # Errors
/// The first dynamic error, or `FOTY0013` for a map or function item.
pub fn evaluate_atomized(
    plan: &Op,
    context: &DynamicContext,
) -> Result<Vec<urdr_xdm::AtomicValue>, DynamicError> {
    eval::atomize_all(evaluate(plan, context), plan.span)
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
