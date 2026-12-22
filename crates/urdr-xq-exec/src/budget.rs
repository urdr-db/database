//! The memory all the queries of a server may hold together (decision
//! `query-memory-budget`).
//!
//! Each query has a memory limit of its own ([`crate::Interrupt`]), but
//! many queries that each stay within theirs can still take more memory
//! together than the machine has. A [`MemoryBudget`] is shared by every
//! query a server runs: what a query counts against its own limit it also
//! takes from the budget, and gives back when it no longer holds it. A
//! query that would take the budget over its size stops with
//! `urdr:LIMT0005`, which says that the server is busy, not that the
//! query is too large: the same query may run once others have finished.
//!
//! A query does not take from the budget byte by byte: the threads of
//! all queries would then write one count for every item they hold, and
//! wait for one another to do it. A thread takes room in steps, of
//! [`STEP`] or a 256th of the budget if that is less, and keeps up to two
//! steps more than it holds, so a query that holds little takes from the
//! budget a few times only. The budget can so look fuller than what the
//! queries hold, by up to two steps for each thread of each query that
//! runs.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Most room a thread of a query takes from the budget at once.
pub(crate) const STEP: usize = 1 << 20;

/// The memory all queries of a server may hold at once. See the
/// [module documentation](self).
#[derive(Debug)]
pub struct MemoryBudget {
    /// Most bytes the queries may hold together.
    limit: usize,
    /// How much room a thread takes at once: [`STEP`], or less in a
    /// small budget, so that a few threads do not take it all.
    step: usize,
    /// Bytes the queries have taken.
    used: AtomicUsize,
    /// How many times a query was refused room, for the server's
    /// metrics.
    refused: AtomicU64,
}

impl MemoryBudget {
    /// A budget of `limit` bytes, to share between the queries that run.
    #[must_use]
    pub fn new(limit: usize) -> Arc<Self> {
        Arc::new(MemoryBudget {
            limit,
            step: (limit / 256).min(STEP),
            used: AtomicUsize::new(0),
            refused: AtomicU64::new(0),
        })
    }

    /// Most bytes the queries may hold together.
    #[must_use]
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Bytes the queries that run now have taken: what they hold, and
    /// some room each keeps for what it holds next.
    #[must_use]
    pub fn used(&self) -> usize {
        self.used.load(Ordering::Relaxed)
    }

    /// How many times a query was refused room since the server started:
    /// each time a query stopped with `urdr:LIMT0005`, or did without
    /// memory it could do without.
    #[must_use]
    pub fn refused(&self) -> u64 {
        self.refused.load(Ordering::Relaxed)
    }

    /// Takes `bytes` if they fit; otherwise takes nothing and returns
    /// `false`.
    pub(crate) fn take(&self, bytes: usize) -> bool {
        let taken = self.take_up_to(bytes, self.limit);
        if !taken {
            self.refused.fetch_add(1, Ordering::Relaxed);
        }
        taken
    }

    /// [`Self::take`] while no more than `limit` bytes are used then.
    fn take_up_to(&self, bytes: usize, limit: usize) -> bool {
        let mut used = self.used.load(Ordering::Relaxed);
        loop {
            let Some(after) = used.checked_add(bytes).filter(|a| *a <= limit) else {
                return false;
            };
            match self
                .used
                .compare_exchange_weak(used, after, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return true,
                Err(now) => used = now,
            }
        }
    }

    /// Gives `bytes` back.
    pub(crate) fn give(&self, bytes: usize) {
        self.used.fetch_sub(bytes, Ordering::Relaxed);
    }
}

/// What the interrupt of one thread of a query has of a budget: the
/// bytes this thread holds and the room it has taken for them.
#[derive(Debug)]
pub(crate) struct Share {
    budget: Arc<MemoryBudget>,
    /// Bytes this thread counted and has not given back. A thread that
    /// does a part of divided work starts with nothing here, though it
    /// counts against the query's own limit what the thread that divided
    /// the work held: that is in the other thread's share already.
    holds: AtomicUsize,
    /// Bytes taken from the budget for them.
    taken: AtomicUsize,
    /// Whether it leaves a quarter of the budget to others.
    modest: bool,
}

impl Share {
    pub(crate) fn new(budget: Arc<MemoryBudget>) -> Self {
        Share {
            budget,
            holds: AtomicUsize::new(0),
            taken: AtomicUsize::new(0),
            modest: false,
        }
    }

    /// Another share of the same budget that takes nothing of its last
    /// quarter: for memory a query can give up and only holds to be
    /// faster. Queries that have to have what they ask for find room
    /// there. What it is refused does not count as a refusal
    /// ([`MemoryBudget::refused`]), since no query fails by it.
    pub(crate) fn modest(&self) -> Self {
        let mut share = self.another();
        share.modest = true;
        share
    }

    /// Another share of the same budget, for another thread.
    pub(crate) fn another(&self) -> Self {
        Share::new(Arc::clone(&self.budget))
    }

    /// Counts `bytes` more. `false`, with the bytes counted, if the
    /// budget has no room for them: they are given back with
    /// [`Self::release`] as any others.
    pub(crate) fn hold(&self, bytes: usize) -> bool {
        let holds = self.holds.fetch_add(bytes, Ordering::Relaxed) + bytes;
        self.cover(holds)
    }

    /// Counts `bytes` more if the budget has room for them; otherwise
    /// counts nothing and returns `false`.
    pub(crate) fn try_hold(&self, bytes: usize) -> bool {
        let holds = self.holds.fetch_add(bytes, Ordering::Relaxed) + bytes;
        if self.cover(holds) {
            true
        } else {
            self.holds.fetch_sub(bytes, Ordering::Relaxed);
            false
        }
    }

    /// Takes room from the budget so that `holds` bytes are covered.
    fn cover(&self, holds: usize) -> bool {
        let taken = self.taken.load(Ordering::Relaxed);
        if holds <= taken {
            return true;
        }
        let want = (holds - taken).saturating_add(self.budget.step);
        let took = if self.modest {
            let limit = self.budget.limit;
            self.budget.take_up_to(want, limit - limit / 4)
        } else {
            self.budget.take(want)
        };
        if !took {
            return false;
        }
        self.taken.fetch_add(want, Ordering::Relaxed);
        true
    }

    /// Counts `bytes` fewer, and gives back the room kept beyond two
    /// steps more than what is held.
    pub(crate) fn release(&self, bytes: usize) {
        let holds = self.holds.fetch_sub(bytes, Ordering::Relaxed) - bytes;
        let step = self.budget.step;
        let mut taken = self.taken.load(Ordering::Relaxed);
        while taken > holds.saturating_add(2 * step) {
            let back = taken - holds - step;
            match self.taken.compare_exchange_weak(
                taken,
                taken - back,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    self.budget.give(back);
                    return;
                }
                Err(now) => taken = now,
            }
        }
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.budget.give(*self.taken.get_mut());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_budget_takes_small_steps() {
        let budget = MemoryBudget::new(256 << 10);
        let share = Share::new(Arc::clone(&budget));
        assert!(share.hold(10));
        assert_eq!(budget.used(), 10 + (1 << 10));
        share.release(10);
        drop(share);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn takes_in_steps_and_gives_all_back() {
        let budget = MemoryBudget::new(1024 * STEP);
        let share = Share::new(Arc::clone(&budget));
        assert!(share.hold(10));
        assert_eq!(budget.used(), 10 + STEP);
        // Within the room taken: the budget is not asked again.
        assert!(share.hold(STEP - 10));
        assert_eq!(budget.used(), 10 + STEP);
        share.release(STEP);
        // Two steps are kept at most beyond what is held.
        assert!(budget.used() <= 2 * STEP);
        drop(share);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn a_modest_share_leaves_a_quarter() {
        let budget = MemoryBudget::new(1024 * STEP);
        let a = Share::new(Arc::clone(&budget));
        let b = a.modest();
        assert!(b.try_hold(700 * STEP));
        assert!(!b.try_hold(100 * STEP));
        assert_eq!(budget.refused(), 0);
        assert!(a.hold(300 * STEP));
        assert!(!b.try_hold(10 * STEP));
        b.release(700 * STEP);
        assert!(b.try_hold(10 * STEP));
    }

    #[test]
    fn refuses_what_does_not_fit() {
        let budget = MemoryBudget::new(1024 * STEP);
        let a = Share::new(Arc::clone(&budget));
        let b = a.another();
        assert!(a.hold(600 * STEP));
        assert!(!b.hold(600 * STEP));
        assert_eq!(budget.refused(), 1);
        assert!(!b.try_hold(600 * STEP));
        // What `a` holds stays taken.
        assert!(budget.used() >= 600 * STEP);
        b.release(600 * STEP);
        drop(a);
        // What `b` kept for what it held is given back with it.
        drop(b);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn gives_back_room_no_longer_needed() {
        let budget = MemoryBudget::new(1024 * STEP);
        let share = Share::new(Arc::clone(&budget));
        assert!(share.hold(50 * STEP));
        share.release(50 * STEP);
        assert!(budget.used() <= 2 * STEP, "{}", budget.used());
    }
}
