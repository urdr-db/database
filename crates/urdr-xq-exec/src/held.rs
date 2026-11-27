//! A table every thread of a run may read and write.
//!
//! A run keeps what all its threads share ([`crate::eval::Wide`]) behind
//! these. One rule keeps two threads from ever waiting for each other: a
//! table is locked for one read or one write of it, and never while the
//! evaluator runs code of the query, which could come back to the same
//! table or to another one.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// A value behind a lock.
#[derive(Debug, Default)]
pub(crate) struct Held<T>(Mutex<T>);

impl<T> Held<T> {
    /// `value` behind a lock.
    pub(crate) const fn new(value: T) -> Self {
        Held(Mutex::new(value))
    }

    /// The value, until the guard is dropped. A thread that panicked with
    /// the value in its hands leaves it as it was at that moment: every
    /// table kept here is whole after each single insertion or removal.
    pub(crate) fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
