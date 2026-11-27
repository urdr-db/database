//! Function items.
//!
//! The data model fixes the parts of a function item it needs: an
//! optional name, an arity and identity. The body is the runtime's
//! ([`FunctionBody`]): it may hold values, the variables an inline
//! function closes over for one, so like every value it belongs to one
//! thread and has a form that crosses threads ([`SentFunction`],
//! decision `values-per-thread`).

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use crate::qname::QName;
use crate::sent::{Reading, Sending};

/// A function item: a named or anonymous function value.
///
/// The body is opaque to the data model; the runtime stores whatever it needs
/// and downcasts it back. Equality is identity: two function items are equal only
/// if they are clones of the same item. An item read from its sent form
/// ([`SentFunction::to_local`]) is a new item in that sense; within one
/// reading ([`Reading`]) the clones of an item stay clones of one item.
#[derive(Clone)]
pub struct FunctionItem(Arc<FunctionInner>);

struct FunctionInner {
    name: Option<QName>,
    arity: usize,
    body: Arc<dyn FunctionBody>,
}

/// What the runtime keeps as the body of a function item.
pub trait FunctionBody: Any + crate::node::ThreadBound {
    /// The body itself, to downcast.
    fn as_any(&self) -> &dyn Any;

    /// The body in the form that crosses threads. The values it holds
    /// are sent as part of `sending`.
    fn to_sent<'a>(&'a self, sending: &mut Sending<'a>) -> Arc<dyn SentFunctionBody>;
}

/// The body of a function item, as it crosses threads.
pub trait SentFunctionBody: Send + Sync {
    /// The body, for the thread that calls this. The values it holds are
    /// read as part of `reading`.
    fn to_local<'a>(&'a self, reading: &mut Reading<'a>) -> Arc<dyn FunctionBody>;
}

/// A body that holds nothing: for a function item that only stands for
/// one, such as a test's.
impl FunctionBody for () {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn to_sent<'a>(&'a self, _: &mut Sending<'a>) -> Arc<dyn SentFunctionBody> {
        Arc::new(())
    }
}

impl SentFunctionBody for () {
    fn to_local<'a>(&'a self, _: &mut Reading<'a>) -> Arc<dyn FunctionBody> {
        Arc::new(())
    }
}

/// A function item, as it crosses threads. Cloning shares the body.
#[derive(Clone)]
pub struct SentFunction(Arc<SentInner>);

struct SentInner {
    name: Option<QName>,
    arity: usize,
    body: Arc<dyn SentFunctionBody>,
}

impl SentFunction {
    /// The function item of the reading thread, without looking whether
    /// `reading` has one.
    pub(crate) fn read<'a>(&'a self, reading: &mut Reading<'a>) -> FunctionItem {
        FunctionItem::new(
            self.0.name.clone(),
            self.0.arity,
            self.0.body.to_local(reading),
        )
    }

    /// Where the item is kept, if anything else holds it too.
    pub(crate) fn shared_storage(&self) -> Option<usize> {
        (Arc::strong_count(&self.0) > 1).then(|| Arc::as_ptr(&self.0).addr())
    }
}

impl fmt::Debug for SentFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0.name {
            Some(name) => write!(f, "{name}#{}", self.0.arity),
            None => write!(f, "(anonymous function)#{}", self.0.arity),
        }
    }
}

impl FunctionItem {
    /// Creates a function item.
    pub fn new(name: Option<QName>, arity: usize, body: Arc<dyn FunctionBody>) -> Self {
        Self(Arc::new(FunctionInner { name, arity, body }))
    }

    /// The sent form, without looking whether `sending` has one.
    pub(crate) fn send<'a>(&'a self, sending: &mut Sending<'a>) -> SentFunction {
        SentFunction(Arc::new(SentInner {
            name: self.0.name.clone(),
            arity: self.0.arity,
            body: self.0.body.to_sent(sending),
        }))
    }

    /// Where the item is kept, if anything else holds it too.
    pub(crate) fn shared_storage(&self) -> Option<usize> {
        (Arc::strong_count(&self.0) > 1).then(|| Arc::as_ptr(&self.0).addr())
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
    pub fn body(&self) -> &dyn Any {
        self.0.body.as_any()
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
