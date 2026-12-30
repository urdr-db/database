//! A server-wide cap on queries and transformations evaluating at once
//! (security report M2, [`crate::Engine::with_max_running`]).
//!
//! Every query may hold up to its memory limit while it evaluates, so the
//! number running at once bounds the memory and threads all of them take
//! together. A query beyond the cap waits for a free slot; the wait counts
//! against its time limit. Queries inside an open transaction do not
//! wait: they may hold locks that queries in line wait for.
//!
//! Checks of a database's indexes have slots of their own, for the same
//! reason ([`crate::check`]).

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::error::{EngineError, ErrorCode};
use crate::query::CancelToken;

/// How often a waiting query looks at its cancel token.
const CANCEL_POLL: Duration = Duration::from_millis(100);

/// The slots: how many may be taken, and how many are.
#[derive(Debug, Default)]
pub(crate) struct Slots {
    /// Most slots taken at once; 0 for no cap.
    max: usize,
    taken: Mutex<usize>,
    freed: Condvar,
}

/// A taken slot, given back when dropped.
#[derive(Debug)]
pub(crate) struct Slot<'a>(Option<&'a Slots>);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if let Some(slots) = self.0 {
            *slots.lock() -= 1;
            slots.freed.notify_one();
        }
    }
}

impl Slots {
    /// `max` slots; 0 for no cap.
    pub(crate) fn new(max: usize) -> Self {
        Self {
            max,
            ..Self::default()
        }
    }

    /// The cap; 0 for none.
    pub(crate) fn max(&self) -> usize {
        self.max
    }

    fn lock(&self) -> MutexGuard<'_, usize> {
        // The count is one number, changed in one step.
        self.taken.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes a slot, waiting for one until `deadline` or until `cancel`
    /// is set.
    ///
    /// # Errors
    /// `urdr:TIME0001` if `deadline` passes first, `urdr:CANC0001` if the
    /// request is cancelled first.
    pub(crate) fn take(
        &self,
        deadline: Option<Instant>,
        cancel: &CancelToken,
    ) -> Result<Slot<'_>, EngineError> {
        if self.max == 0 {
            return Ok(Slot(None));
        }
        let mut taken = self.lock();
        while *taken >= self.max {
            if cancel.is_cancelled() {
                return Err(EngineError::new(
                    ErrorCode::CANC0001,
                    "request cancelled by the client",
                ));
            }
            let wait = match deadline {
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(EngineError::new(
                            ErrorCode::TIME0001,
                            format!(
                                "the query ran out of time waiting to start: the server runs at most {} queries at once",
                                self.max
                            ),
                        ));
                    }
                    left.min(CANCEL_POLL)
                }
                None => CANCEL_POLL,
            };
            taken = self
                .freed
                .wait_timeout(taken, wait)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        *taken += 1;
        Ok(Slot(Some(self)))
    }

    /// Slots taken now.
    #[cfg(test)]
    fn taken(&self) -> usize {
        *self.lock()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn no_cap_never_waits() {
        let slots = Slots::new(0);
        let held: Vec<_> = (0..100)
            .map(|_| slots.take(None, &CancelToken::new()).unwrap())
            .collect();
        assert_eq!(held.len(), 100);
        assert_eq!(slots.taken(), 0);
    }

    #[test]
    fn a_full_cap_times_out_or_is_cancelled() {
        let slots = Slots::new(2);
        let cancel = CancelToken::new();
        let a = slots.take(None, &cancel).unwrap();
        let _b = slots.take(None, &cancel).unwrap();
        let soon = Instant::now() + Duration::from_millis(50);
        let e = slots.take(Some(soon), &cancel).unwrap_err();
        assert_eq!(e.code, ErrorCode::TIME0001);
        let stopped = CancelToken::new();
        stopped.cancel();
        let e = slots.take(None, &stopped).unwrap_err();
        assert_eq!(e.code, ErrorCode::CANC0001);
        drop(a);
        assert_eq!(slots.taken(), 1);
        let _c = slots.take(Some(Instant::now()), &cancel).unwrap();
        assert_eq!(slots.taken(), 2);
    }

    #[test]
    fn a_freed_slot_wakes_a_waiter() {
        let slots = std::sync::Arc::new(Slots::new(1));
        let held = slots.take(None, &CancelToken::new()).unwrap();
        let waiter = {
            let slots = std::sync::Arc::clone(&slots);
            std::thread::spawn(move || {
                let started = Instant::now();
                let deadline = Some(started + Duration::from_secs(30));
                let _slot = slots.take(deadline, &CancelToken::new()).unwrap();
                started.elapsed()
            })
        };
        std::thread::sleep(Duration::from_millis(50));
        drop(held);
        let waited = waiter.join().unwrap();
        assert!(waited >= Duration::from_millis(40), "{waited:?}");
        assert!(waited < Duration::from_secs(30));
    }
}
