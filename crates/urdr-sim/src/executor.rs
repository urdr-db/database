//! Single-threaded, seeded async executor with a simulated clock.
//!
//! Every task runs on the calling thread. Whenever more than one task is
//! ready, the run's random number generator picks which one is polled next,
//! so different seeds explore different interleavings and one seed always
//! gives the same interleaving. Time only moves when the executor moves it:
//! a little after every poll (scheduling jitter) and in jumps to the next
//! timer when every task is waiting.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

use crate::rng::SimRng;

/// A point on the simulated clock, in nanoseconds since the run started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SimInstant(u64);

impl SimInstant {
    /// The start of every run.
    pub const ZERO: SimInstant = SimInstant(0);

    /// Nanoseconds since the start of the run.
    #[must_use]
    pub fn as_nanos(self) -> u64 {
        self.0
    }

    /// Time elapsed since `earlier`, or zero if `earlier` is later.
    #[must_use]
    pub fn saturating_duration_since(self, earlier: SimInstant) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }

    /// This instant plus `d`, saturating at the end of time.
    #[must_use]
    pub fn saturating_add(self, d: Duration) -> SimInstant {
        let nanos = u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
        SimInstant(self.0.saturating_add(nanos))
    }
}

/// Why the executor stopped a run early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimError {
    /// The awaited future cannot finish: no task is ready and no timer is
    /// pending.
    Stalled {
        /// Simulated time at which the run stalled.
        at: SimInstant,
    },
    /// A task returned `Pending` while inside a no-await zone, for example
    /// while holding a page latch.
    AwaitInNoAwaitZone {
        /// The offending task.
        task: u64,
        /// Simulated time of the violation.
        at: SimInstant,
    },
}

impl fmt::Display for SimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SimError::Stalled { at } => {
                write!(
                    f,
                    "stalled at {}ns: no task ready and no timer pending",
                    at.0
                )
            }
            SimError::AwaitInNoAwaitZone { task, at } => write!(
                f,
                "task {task} awaited inside a no-await zone at {}ns (a latch or guard was held across .await)",
                at.0
            ),
        }
    }
}

impl std::error::Error for SimError {}

type TaskId = u64;
type BoxFuture = Pin<Box<dyn Future<Output = ()>>>;
type ReadySet = Arc<Mutex<BTreeSet<TaskId>>>;
/// Polls `block_on`'s future in place; returns whether it completed.
type RootPoll<'a> = &'a mut dyn FnMut(&mut Context<'_>) -> bool;

struct TaskWaker {
    id: TaskId,
    ready: ReadySet,
}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(self.id);
    }
}

struct Inner {
    now: u64,
    rng: SimRng,
    next_task: TaskId,
    /// `None` while the task is being polled.
    tasks: BTreeMap<TaskId, Option<BoxFuture>>,
    timers: BTreeMap<(u64, u64), Waker>,
    next_timer: u64,
    trace: u64,
    max_jitter_ns: u64,
    no_await_depth: u32,
    external_check: Option<fn() -> u32>,
}

struct Shared {
    inner: RefCell<Inner>,
    ready: ReadySet,
}

/// A cheap, clonable handle to a simulation's executor, clock and random
/// number generator. Hand it to code under test in place of real time,
/// randomness and thread spawning.
#[derive(Clone)]
pub struct SimHandle {
    shared: Rc<Shared>,
}

impl fmt::Debug for SimHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.shared.inner.borrow();
        f.debug_struct("SimHandle")
            .field("now_ns", &inner.now)
            .field("tasks", &inner.tasks.len())
            .field("timers", &inner.timers.len())
            .finish()
    }
}

const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;
const FNV_OFFSET: u64 = 0xCBF2_9CE4_8422_2325;

impl SimHandle {
    pub(crate) fn new(rng: SimRng) -> Self {
        SimHandle {
            shared: Rc::new(Shared {
                inner: RefCell::new(Inner {
                    now: 0,
                    rng,
                    next_task: 0,
                    tasks: BTreeMap::new(),
                    timers: BTreeMap::new(),
                    next_timer: 0,
                    trace: FNV_OFFSET,
                    max_jitter_ns: 1_000,
                    no_await_depth: 0,
                    external_check: None,
                }),
                ready: Arc::new(Mutex::new(BTreeSet::new())),
            }),
        }
    }

    /// Current simulated time.
    #[must_use]
    pub fn now(&self) -> SimInstant {
        SimInstant(self.shared.inner.borrow().now)
    }

    /// Next 64 random bits from the run's generator.
    #[must_use]
    pub fn random_u64(&self) -> u64 {
        self.shared.inner.borrow_mut().rng.next_u64()
    }

    /// A random value in `0..n` (0 when `n` is 0).
    #[must_use]
    pub fn random_below(&self, n: u64) -> u64 {
        self.shared.inner.borrow_mut().rng.below(n)
    }

    /// `true` with probability `p`.
    #[must_use]
    pub fn random_chance(&self, p: f64) -> bool {
        self.shared.inner.borrow_mut().rng.chance(p)
    }

    /// An independent generator derived from the run's generator.
    #[must_use]
    pub fn fork_rng(&self) -> SimRng {
        self.shared.inner.borrow_mut().rng.fork()
    }

    /// Mixes `value` into the run's trace hash. Two runs of the same seed
    /// must produce the same trace hash; a difference means hidden
    /// nondeterminism.
    pub fn trace(&self, value: u64) {
        let mut inner = self.shared.inner.borrow_mut();
        for b in value.to_le_bytes() {
            inner.trace = (inner.trace ^ u64::from(b)).wrapping_mul(FNV_PRIME);
        }
    }

    /// The run's trace hash so far.
    #[must_use]
    pub fn trace_hash(&self) -> u64 {
        self.shared.inner.borrow().trace
    }

    /// Sets the largest amount of simulated time that passes after each poll.
    pub fn set_max_jitter(&self, d: Duration) {
        self.shared.inner.borrow_mut().max_jitter_ns =
            u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
    }

    /// Registers a function that reports how many no-await zones are open
    /// in code the simulator cannot see directly (for example a latch
    /// counter kept by the buffer manager). A non-zero value when a task
    /// returns `Pending` fails the run.
    pub fn set_no_await_check(&self, check: fn() -> u32) {
        self.shared.inner.borrow_mut().external_check = Some(check);
    }

    /// Opens a no-await zone that lasts until the guard is dropped. A task
    /// that returns `Pending` while any zone is open fails the run with
    /// [`SimError::AwaitInNoAwaitZone`].
    #[must_use]
    pub fn no_await_zone(&self) -> NoAwaitGuard {
        self.shared.inner.borrow_mut().no_await_depth += 1;
        NoAwaitGuard {
            handle: self.clone(),
        }
    }

    /// Spawns a task. It starts running the next time the executor runs.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        let state = Rc::new(RefCell::new(JoinState {
            result: None,
            waker: None,
        }));
        let task_state = Rc::clone(&state);
        let task = async move {
            let value = future.await;
            let waker = {
                let mut s = task_state.borrow_mut();
                s.result = Some(value);
                s.waker.take()
            };
            if let Some(w) = waker {
                w.wake();
            }
        };
        let id = {
            let mut inner = self.shared.inner.borrow_mut();
            let id = inner.next_task;
            inner.next_task += 1;
            inner.tasks.insert(id, Some(Box::pin(task)));
            id
        };
        self.shared
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id);
        JoinHandle { state }
    }

    /// Completes after `d` of simulated time.
    #[must_use]
    pub fn sleep(&self, d: Duration) -> Sleep {
        Sleep {
            handle: self.clone(),
            deadline: self.now().saturating_add(d).0,
            key: None,
        }
    }

    /// Completes at simulated time `at` (immediately if it has passed).
    #[must_use]
    pub fn sleep_until(&self, at: SimInstant) -> Sleep {
        Sleep {
            handle: self.clone(),
            deadline: at.0,
            key: None,
        }
    }

    /// Returns `Pending` once, letting the scheduler run other tasks.
    #[must_use]
    pub fn yield_now(&self) -> YieldNow {
        YieldNow { yielded: false }
    }

    /// Number of tasks that have not finished.
    #[must_use]
    pub fn live_tasks(&self) -> usize {
        self.shared.inner.borrow().tasks.len()
    }

    /// Drops every task and timer, as if the process died. Tasks never see
    /// their futures complete. Used to simulate a crash.
    pub fn kill_all_tasks(&self) {
        let (tasks, timers) = {
            let mut inner = self.shared.inner.borrow_mut();
            inner.no_await_depth = 0;
            (
                std::mem::take(&mut inner.tasks),
                std::mem::take(&mut inner.timers),
            )
        };
        self.shared
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        // Drop outside the borrow: destructors may touch the handle.
        drop(tasks);
        drop(timers);
        // Destructors may have woken tasks that no longer exist.
        self.shared
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.trace(0x4B11);
    }

    /// Runs tasks until `future` completes and returns its output.
    ///
    /// `future` need not be `'static`: it is polled in place, so it may
    /// borrow from the caller. It takes part in scheduling like a spawned
    /// task.
    ///
    /// # Errors
    /// [`SimError::Stalled`] if the future can never complete, and
    /// [`SimError::AwaitInNoAwaitZone`] if a task breaks a no-await zone.
    pub fn block_on<F: Future>(&self, future: F) -> Result<F::Output, SimError> {
        let mut future = std::pin::pin!(future);
        let id = {
            let mut inner = self.shared.inner.borrow_mut();
            let id = inner.next_task;
            inner.next_task += 1;
            id
        };
        self.shared
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id);
        let mut output = None;
        let mut poll_root = |cx: &mut Context<'_>| {
            if let Poll::Ready(v) = future.as_mut().poll(cx) {
                output = Some(v);
                true
            } else {
                false
            }
        };
        let finished = self.run(&|| false, None, true, Some((id, &mut poll_root)))?;
        match (finished, output) {
            (true, Some(v)) => Ok(v),
            _ => Err(SimError::Stalled { at: self.now() }),
        }
    }

    /// Runs tasks for `d` of simulated time, or until no task is left.
    /// If every task is waiting on something other than a timer, time jumps
    /// to the end of the period.
    ///
    /// # Errors
    /// [`SimError::AwaitInNoAwaitZone`] if a task breaks a no-await zone.
    pub fn run_for(&self, d: Duration) -> Result<(), SimError> {
        let deadline = self.now().saturating_add(d).0;
        let never = || false;
        self.run(&never, Some(deadline), false, None).map(|_| ())
    }

    /// Runs the scheduler. With a root future (from `block_on`), returns
    /// `Ok(true)` once it completes; the root is polled in place whenever
    /// its id is picked.
    fn run(
        &self,
        stop: &dyn Fn() -> bool,
        deadline: Option<u64>,
        stall_is_error: bool,
        mut root: Option<(TaskId, RootPoll<'_>)>,
    ) -> Result<bool, SimError> {
        loop {
            if stop() {
                return Ok(false);
            }
            if let Some(d) = deadline {
                if self.shared.inner.borrow().now >= d {
                    return Ok(false);
                }
            }
            // Timers whose time has come fire even while a task is ready:
            // a task that keeps yielding until another one's disk
            // operation is done would otherwise run for ever, since the
            // clock moves on but the operation never ends.
            let now = self.shared.inner.borrow().now;
            if self.next_timer().is_some_and(|at| at <= now) {
                self.fire_timers(now);
            }
            if let Some(id) = self.pick_ready() {
                match &mut root {
                    Some((root_id, poll)) if *root_id == id => {
                        if self.poll_root(id, &mut **poll)? {
                            return Ok(true);
                        }
                    }
                    _ => self.poll_task(id)?,
                }
                continue;
            }
            // Nothing ready: move the clock to the next timer.
            match self.next_timer() {
                Some(at) => {
                    if let Some(d) = deadline {
                        if at > d {
                            self.shared.inner.borrow_mut().now = d;
                            return Ok(false);
                        }
                    }
                    self.fire_timers(at);
                }
                None => {
                    if stop() {
                        return Ok(false);
                    }
                    let mut inner = self.shared.inner.borrow_mut();
                    if inner.tasks.is_empty() || !stall_is_error {
                        if let Some(d) = deadline {
                            inner.now = inner.now.max(d);
                        }
                        return Ok(false);
                    }
                    return Err(SimError::Stalled {
                        at: SimInstant(inner.now),
                    });
                }
            }
        }
    }

    /// When the next timer is due.
    fn next_timer(&self) -> Option<u64> {
        let inner = self.shared.inner.borrow();
        inner.timers.keys().next().map(|(at, _)| *at)
    }

    fn pick_ready(&self) -> Option<TaskId> {
        let mut ready = self
            .shared
            .ready
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if ready.is_empty() {
            return None;
        }
        let n = ready.len() as u64;
        let idx = self.shared.inner.borrow_mut().rng.below(n);
        let id = ready
            .iter()
            .nth(usize::try_from(idx).unwrap_or(0))
            .copied()?;
        ready.remove(&id);
        Some(id)
    }

    /// Polls `block_on`'s future, with the same trace, clock step and
    /// no-await check as a spawned task. Returns whether it completed.
    fn poll_root(
        &self,
        id: TaskId,
        poll: &mut dyn FnMut(&mut Context<'_>) -> bool,
    ) -> Result<bool, SimError> {
        self.trace(id);
        let waker = Waker::from(Arc::new(TaskWaker {
            id,
            ready: Arc::clone(&self.shared.ready),
        }));
        let mut cx = Context::from_waker(&waker);
        let done = poll(&mut cx);
        let mut inner = self.shared.inner.borrow_mut();
        let jitter = inner.max_jitter_ns;
        let step = inner.rng.range_inclusive(0, jitter);
        inner.now = inner.now.saturating_add(step);
        if !done {
            let open = inner.no_await_depth + inner.external_check.map_or(0, |f| f());
            if open > 0 {
                return Err(SimError::AwaitInNoAwaitZone {
                    task: id,
                    at: SimInstant(inner.now),
                });
            }
        }
        Ok(done)
    }

    fn poll_task(&self, id: TaskId) -> Result<(), SimError> {
        let fut = {
            let mut inner = self.shared.inner.borrow_mut();
            match inner.tasks.get_mut(&id) {
                Some(slot) => slot.take(),
                None => None,
            }
        };
        let Some(mut fut) = fut else {
            return Ok(());
        };
        self.trace(id);
        let waker = Waker::from(Arc::new(TaskWaker {
            id,
            ready: Arc::clone(&self.shared.ready),
        }));
        let mut cx = Context::from_waker(&waker);
        let poll = fut.as_mut().poll(&mut cx);
        let mut inner = self.shared.inner.borrow_mut();
        let jitter = inner.max_jitter_ns;
        let step = inner.rng.range_inclusive(0, jitter);
        inner.now = inner.now.saturating_add(step);
        match poll {
            Poll::Ready(()) => {
                inner.tasks.remove(&id);
                drop(inner);
                drop(fut);
            }
            Poll::Pending => {
                let open = inner.no_await_depth + inner.external_check.map_or(0, |f| f());
                if open > 0 {
                    let at = SimInstant(inner.now);
                    inner.tasks.remove(&id);
                    drop(inner);
                    drop(fut);
                    return Err(SimError::AwaitInNoAwaitZone { task: id, at });
                }
                if let Some(slot) = inner.tasks.get_mut(&id) {
                    *slot = Some(fut);
                }
            }
        }
        Ok(())
    }

    fn fire_timers(&self, at: u64) {
        let fired: Vec<Waker> = {
            let mut inner = self.shared.inner.borrow_mut();
            inner.now = inner.now.max(at);
            let now = inner.now;
            let later = inner.timers.split_off(&(now.saturating_add(1), 0));
            let due = std::mem::replace(&mut inner.timers, later);
            due.into_values().collect()
        };
        self.trace(0x7131);
        for w in fired {
            w.wake();
        }
    }

    fn register_timer(&self, deadline: u64, key: Option<(u64, u64)>, waker: &Waker) -> (u64, u64) {
        let mut inner = self.shared.inner.borrow_mut();
        let key = match key {
            Some(k) if inner.timers.contains_key(&k) => k,
            _ => {
                let k = (deadline, inner.next_timer);
                inner.next_timer += 1;
                k
            }
        };
        inner.timers.insert(key, waker.clone());
        key
    }

    fn cancel_timer(&self, key: (u64, u64)) {
        // The handle may already be gone during teardown; ignore that.
        if let Ok(mut inner) = self.shared.inner.try_borrow_mut() {
            inner.timers.remove(&key);
        }
    }
}

/// Guard returned by [`SimHandle::no_await_zone`].
#[derive(Debug)]
pub struct NoAwaitGuard {
    handle: SimHandle,
}

impl Drop for NoAwaitGuard {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.handle.shared.inner.try_borrow_mut() {
            inner.no_await_depth = inner.no_await_depth.saturating_sub(1);
        }
    }
}

struct JoinState<T> {
    result: Option<T>,
    waker: Option<Waker>,
}

/// Awaits the output of a spawned task. Dropping it does not cancel the
/// task.
pub struct JoinHandle<T> {
    state: Rc<RefCell<JoinState<T>>>,
}

impl<T> fmt::Debug for JoinHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinHandle")
            .field("finished", &self.state.borrow().result.is_some())
            .finish()
    }
}

impl<T> JoinHandle<T> {
    /// Whether the task has finished.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.state.borrow().result.is_some()
    }
}

impl<T> Future for JoinHandle<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut s = self.state.borrow_mut();
        match s.result.take() {
            Some(v) => Poll::Ready(v),
            None => {
                s.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

/// Future returned by [`SimHandle::sleep`].
#[derive(Debug)]
pub struct Sleep {
    handle: SimHandle,
    deadline: u64,
    key: Option<(u64, u64)>,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.handle.now().0 >= self.deadline {
            if let Some(k) = self.key.take() {
                self.handle.cancel_timer(k);
            }
            return Poll::Ready(());
        }
        let key = self
            .handle
            .register_timer(self.deadline, self.key, cx.waker());
        self.key = Some(key);
        Poll::Pending
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        if let Some(k) = self.key.take() {
            self.handle.cancel_timer(k);
        }
    }
}

/// Future returned by [`SimHandle::yield_now`].
#[derive(Debug)]
pub struct YieldNow {
    yielded: bool,
}

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.yielded {
            return Poll::Ready(());
        }
        self.yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    fn handle(seed: u64) -> SimHandle {
        SimHandle::new(SimRng::new(seed))
    }

    #[test]
    fn block_on_returns_output() {
        let h = handle(1);
        assert_eq!(h.block_on(async { 7 }), Ok(7));
    }

    #[test]
    fn sleep_advances_simulated_time() {
        let h = handle(1);
        let h2 = h.clone();
        let elapsed = h
            .block_on(async move {
                let start = h2.now();
                h2.sleep(Duration::from_secs(3600)).await;
                h2.now().saturating_duration_since(start)
            })
            .unwrap();
        assert!(elapsed >= Duration::from_secs(3600));
        assert!(elapsed < Duration::from_secs(3601));
    }

    #[test]
    fn interleaving_depends_on_seed_and_is_reproducible() {
        fn order(seed: u64) -> Vec<u32> {
            let h = handle(seed);
            let log = Rc::new(RefCell::new(Vec::new()));
            for t in 0..4u32 {
                let log = Rc::clone(&log);
                let h2 = h.clone();
                h.spawn(async move {
                    for _ in 0..3 {
                        log.borrow_mut().push(t);
                        h2.yield_now().await;
                    }
                });
            }
            h.run_for(Duration::from_secs(1)).unwrap();
            log.borrow().clone()
        }
        assert_eq!(order(5), order(5));
        let distinct: BTreeSet<Vec<u32>> = (0..20).map(order).collect();
        assert!(distinct.len() > 1, "seeds should change the interleaving");
    }

    #[test]
    fn join_handle_yields_value() {
        let h = handle(3);
        let h2 = h.clone();
        let v = h
            .block_on(async move {
                let a = h2.spawn(async { 1 });
                let b = h2.spawn(async { 2 });
                a.await + b.await
            })
            .unwrap();
        assert_eq!(v, 3);
    }

    /// A task that yields until another one has slept must not keep the
    /// clock from reaching the end of that sleep.
    #[test]
    fn a_yielding_task_does_not_hold_up_timers() {
        let h = handle(4);
        let slept = Rc::new(std::cell::Cell::new(false));
        let (h2, done) = (h.clone(), Rc::clone(&slept));
        h.spawn(async move {
            h2.sleep(Duration::from_micros(50)).await;
            done.set(true);
        });
        let h2 = h.clone();
        let turns = h
            .block_on(async move {
                let mut turns = 0;
                while !slept.get() && turns < 100_000 {
                    h2.yield_now().await;
                    turns += 1;
                }
                turns
            })
            .unwrap();
        assert!(turns < 100_000);
        assert!(h.now().as_nanos() >= 50_000);
    }

    #[test]
    fn stall_is_reported() {
        let h = handle(1);
        let r = h.block_on(std::future::pending::<()>());
        assert!(matches!(r, Err(SimError::Stalled { .. })));
    }

    #[test]
    fn await_inside_no_await_zone_fails() {
        let h = handle(1);
        let h2 = h.clone();
        let r = h.block_on(async move {
            let _latch = h2.no_await_zone();
            h2.yield_now().await;
        });
        assert!(matches!(r, Err(SimError::AwaitInNoAwaitZone { .. })));
    }

    #[test]
    fn no_await_zone_without_await_is_fine() {
        let h = handle(1);
        let h2 = h.clone();
        let r = h.block_on(async move {
            {
                let _latch = h2.no_await_zone();
            }
            h2.yield_now().await;
        });
        assert_eq!(r, Ok(()));
    }

    #[test]
    fn kill_all_tasks_drops_everything() {
        let h = handle(1);
        let h2 = h.clone();
        h.spawn(async move { h2.sleep(Duration::from_secs(10)).await });
        h.run_for(Duration::from_millis(1)).unwrap();
        assert_eq!(h.live_tasks(), 1);
        h.kill_all_tasks();
        assert_eq!(h.live_tasks(), 0);
        assert_eq!(h.block_on(async { 1 }), Ok(1));
    }
}
