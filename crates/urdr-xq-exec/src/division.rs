//! The turns of a loop on several threads (decision `query-cores`).
//!
//! A `for` loop over the value of a variable has every item before its
//! first turn begins, and what a turn computes does not depend on the
//! turns before it. Under [`DynamicContext::cores`] such a loop is run by
//! [`Run::turns`]: one turn after another on the thread that came to the
//! loop, until the turns have shown that they take long enough for other
//! threads to be worth starting, and from then on by that thread and by
//! helpers started for the loop and ended with it.
//!
//! # What must not be seen
//!
//! Which thread ran a turn, and whether a turn ran before or after an
//! earlier one had ended, cannot be told from the result. Four things
//! see to that.
//!
//! - **Places.** Each turn makes its trees in a scope of its own
//!   ([`urdr_xdm::Place::enter_turns`]), so their order and the names
//!   `fn:generate-id` gives their nodes come from the loop and the turn,
//!   not from when a thread made them.
//! - **Record and replay.** The thread that came to the loop is its
//!   *front*: it runs the earliest turn no one has taken *in place*, its
//!   items going straight to whoever takes the loop's items. A helper
//!   runs a turn *apart*: it keeps what the turn gives, in order, on a
//!   *tape* ([`Entry`]): the items, what `fn:trace` wrote, the updates it
//!   asked for. The front hands the tapes on in the order of the turns,
//!   so an error of the taker (an attribute after a child, say) is
//!   raised where one thread would raise it, the error of the earlier of
//!   two failing turns is the one raised, and a taker that has enough
//!   stops the loop at the item where it would have stopped it.
//! - **Coming to the front.** Whatever writes to something the whole run
//!   shares, or outside the run, is done by the turn that one thread
//!   would have done it in: the first computation of a global variable,
//!   the loading of a document, a result document. Before such a step a
//!   turn that runs apart hands on its tape so far and waits until every
//!   earlier turn has been handed on and its own tape too
//!   ([`Apart::come_to_front`]); then it looks again, since an earlier
//!   turn may have done the step meanwhile. A wait is never for a later
//!   turn, so no two threads wait for each other; a waiting thread still
//!   looks at its stop signal regularly.
//! - **Ahead of the turn.** A turn that has come to the front runs after
//!   the turns before it, not beside them, so what nearly every turn
//!   needs must not need the front. The result of a `memo` function (the
//!   table of a key) is such a thing. A turn that is behind computes it
//!   at once ([`Apart::ahead`]) and comes to the front afterwards only
//!   if the computation made a tree or wrote something, to learn whether
//!   an earlier turn has the result: if one has, the turn is put back
//!   where it was before the call. A step that needs the front fails
//!   inside such a computation, which is then made again at the front.
//!   The caller is [`crate::functions::call_declared`].
//! - **Leaving.** When a turn fails or the taker has enough, the later
//!   turns are no longer wanted ([`crate::Left`]): their threads stop at
//!   their next look at the clock and what they recorded is dropped. A
//!   turn that waits to come to the front is let go the same way, so it
//!   never does the step it waited for.
//!
//! The helpers leave a turn for the front to run in place
//! ([`Turns::kept`]), so that the front computes as much as a helper and
//! does not come to a turn that still runs.
//!
//! A turn in place and a turn apart compute the same things in the same
//! order. They differ in how a node a constructor makes reaches the
//! taker: built straight into the taker's open node, or built as a tree
//! and copied there. Both take the same counts of their scope
//! ([`urdr_xdm::Place::skip`]).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use urdr_xdm::{Item, Place, PlaceScope, Sequence};
use urdr_xq_plan::{LocalVar, SeqType, Span};
use urdr_xq_update::PendingUpdates;

use crate::eval::{Cx, Seed};
use crate::prepared::{Flow, Run};
use crate::steps::Step;
use crate::{DynamicContext, DynamicError, Left, StopReason};

type R<T> = Result<T, DynamicError>;

/// How many entries a tape holds before its turn hands it on and waits
/// for it to be taken: a turn that gives a great many items is held back
/// until the taker has caught up, as a turn in place is by its taker.
const TAPE: usize = 1024;

/// How many turns may be begun and not yet handed on: what the tapes of
/// a loop may hold together when an early turn takes much longer than
/// the turns after it.
const WINDOW: usize = 64;

/// The default of [`DynamicContext::cores_from`]: the fewest checks of
/// the stop signal ([`crate::Interrupt::checks`]) the turns still to
/// come are expected to make for threads to be started for them.
/// Starting a thread costs about as much as a few hundred checks.
const REST: u64 = 4096;

/// The share of that measure a turn makes on average in a loop that is
/// divided: below it, recording a turn and handing it on costs more
/// than the turn.
const TURNS: u64 = 128;

/// How many checks of the stop signal the thread that came to a loop
/// makes on its own, with the clock read before and after, before
/// threads are started for the loop: the pace the divided loop is then
/// held against ([`Pace`]).
const ALONE: u64 = 1024;

/// The shortest time a loop has been divided for before it is judged:
/// threads that were just started have done little yet.
const JUDGED_FROM: Duration = Duration::from_millis(2);

/// How long a thread waits for another before it looks at its own stop
/// signal again.
const TICK: Duration = Duration::from_millis(20);

/// What a turn that runs apart gives, in the order it gave it.
pub(crate) enum Entry {
    /// An item of its value.
    Item(Item),
    /// What `fn:trace` wrote: the label and the value.
    Trace(Box<str>, Sequence),
    /// The updates it asked for (XQuery Update), all at the turn's end.
    Updates(PendingUpdates),
}

/// A count of threads that are free to be started.
#[derive(Debug, Default)]
struct Free(AtomicIsize);

impl Free {
    fn of(threads: usize) -> Free {
        Free(AtomicIsize::new(
            isize::try_from(threads).unwrap_or(isize::MAX),
        ))
    }

    /// Takes up to `most` and says how many it got.
    fn take(&self, most: usize) -> usize {
        let most = isize::try_from(most).unwrap_or(isize::MAX);
        let mut free = self.0.load(Ordering::Relaxed);
        loop {
            let take = free.min(most);
            if take <= 0 {
                return 0;
            }
            match self.0.compare_exchange_weak(
                free,
                free - take,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return usize::try_from(take).unwrap_or(0),
                Err(now) => free = now,
            }
        }
    }

    /// Gives `threads` back.
    fn give(&self, threads: usize) {
        self.0.fetch_add(
            isize::try_from(threads).unwrap_or(isize::MAX),
            Ordering::Relaxed,
        );
    }
}

/// The threads all the queries of a host may start together, beyond the
/// one each of them runs on (decision `query-cores`). A host that runs
/// many queries at once gives each the same count in
/// [`DynamicContext::shared_cores`]: a query then starts a thread for a
/// loop only while one is free here, and gives it back when the loop
/// ends. A query never waits for one; it runs the turns on the threads
/// it has, with the same result. So the count holds whatever
/// [`DynamicContext::cores`] the queries have, also for the queries and
/// transformations a query starts itself.
#[derive(Debug)]
pub struct SharedCores(Free);

impl SharedCores {
    /// A count of `threads` threads.
    #[must_use]
    pub fn new(threads: usize) -> Arc<SharedCores> {
        Arc::new(SharedCores(Free::of(threads)))
    }

    /// How many threads are free to be started right now.
    #[must_use]
    pub fn free(&self) -> usize {
        usize::try_from(self.0.0.load(Ordering::Relaxed)).unwrap_or(0)
    }
}

/// How many more threads may work on a run right now. The thread that
/// began the run is not counted. A thread that waits for another gives
/// its share away meanwhile and takes it back when it goes on, without
/// waiting for one to be free: so for a moment a thread more than
/// [`DynamicContext::cores`] can be at work, and then fewer are started.
/// The host's count over all queries ([`SharedCores`]) is not lent: no
/// more threads than it allows are ever started.
#[derive(Debug, Default)]
pub(crate) struct Permits {
    free: Free,
    /// The host's count over all its queries, if it keeps one.
    all: Option<Arc<SharedCores>>,
}

impl Permits {
    /// For a run that up to `cores` threads may work on, under the
    /// host's count `all`.
    pub(crate) fn new(
        cores: Option<std::num::NonZeroUsize>,
        all: Option<Arc<SharedCores>>,
    ) -> Permits {
        Permits {
            free: Free::of(cores.map_or(0, |n| n.get() - 1)),
            all,
        }
    }

    /// Takes up to `most` shares and says how many it got.
    fn take(&self, most: usize) -> usize {
        let own = self.free.take(most);
        let Some(all) = &self.all else {
            return own;
        };
        let got = all.0.take(own);
        self.free.give(own - got);
        got
    }

    /// Gives `shares` back.
    fn give(&self, shares: usize) {
        self.free.give(shares);
        if let Some(all) = &self.all {
            all.0.give(shares);
        }
    }

    /// Runs `wait`, which waits for another thread, with this thread's
    /// share given away meanwhile.
    fn lent<T>(&self, wait: impl FnOnce() -> T) -> T {
        self.free.0.fetch_add(1, Ordering::Relaxed);
        let out = wait();
        self.free.0.fetch_sub(1, Ordering::Relaxed);
        out
    }
}

/// What a thread has to itself of the turn it runs apart: part of the
/// thread's state of the run ([`crate::eval::Shared`]). On a thread that
/// runs no turn apart, such as the one that began the run, it is empty
/// and nothing is recorded.
#[derive(Default)]
pub(crate) struct Apart {
    /// The loop and the turn.
    turn: RefCell<Option<(Arc<Loop>, usize)>>,
    /// What the turn has given and not handed on.
    tape: RefCell<Vec<Entry>>,
    /// Whether the turn has come to the front and given nothing since.
    at_front: Cell<bool>,
    /// How many computations ahead of the turn are going on, one inside
    /// the other ([`Apart::ahead`]).
    ahead: Cell<u32>,
}

/// A computation a turn makes ahead of its turn: begun by
/// [`Apart::ahead`], ended when this is dropped.
pub(crate) struct Ahead<'t>(&'t Apart);

impl Drop for Ahead<'_> {
    fn drop(&mut self) {
        self.0.ahead.set(self.0.ahead.get().saturating_sub(1));
    }
}

impl Apart {
    /// Whether this thread runs a turn apart, so that what it writes is
    /// recorded.
    #[inline]
    pub(crate) fn records(&self) -> bool {
        self.turn.borrow().is_some()
    }

    /// Records what `fn:trace` wrote.
    pub(crate) fn trace(&self, label: &str, value: &Sequence) {
        self.at_front.set(false);
        self.tape
            .borrow_mut()
            .push(Entry::Trace(label.into(), value.clone()));
    }

    /// Records an item of the turn's value. A full tape is handed on
    /// first, and the turn waits until it was taken.
    fn give(&self, item: Item, ctx: &DynamicContext, span: Span) -> R<Flow> {
        self.at_front.set(false);
        let full = {
            let mut tape = self.tape.borrow_mut();
            tape.push(Entry::Item(item));
            tape.len() >= TAPE
        };
        if full {
            self.hand_on(false, ctx, span)?;
        }
        Ok(Flow::More)
    }

    /// Hands the tape so far to the front and waits until it was taken;
    /// with `front`, until this turn is the one a single thread would be
    /// running, on every loop around it too.
    fn hand_on(&self, front: bool, ctx: &DynamicContext, span: Span) -> R<()> {
        let Some((lp, turn)) = self.turn.borrow().clone() else {
            return Ok(());
        };
        let tape = std::mem::take(&mut *self.tape.borrow_mut());
        lp.ask(turn, tape, front, ctx, span)
    }

    /// Whether this thread runs a turn apart that has not come to the
    /// front, or has given something since: [`Self::come_to_front`]
    /// would wait.
    #[inline]
    pub(crate) fn is_behind(&self) -> bool {
        self.records() && !self.at_front.get()
    }

    /// Before a step that writes to what the whole run shares, or
    /// outside the run: waits until this thread is where one thread
    /// would be when it takes that step. Nothing to do on a thread that
    /// runs no turn apart, or in a turn that has come to the front and
    /// given nothing since. The caller then looks again whether the step
    /// is still to be done.
    ///
    /// # Errors
    /// The stop error of the query; `urdr:CANC0001` for a turn that is
    /// no longer wanted, which no one is shown, and inside a computation
    /// ahead of the turn ([`Self::ahead`]), which that gives up.
    pub(crate) fn come_to_front(&self, ctx: &DynamicContext, span: Span) -> R<()> {
        if !self.records() || self.at_front.get() {
            return Ok(());
        }
        if self.ahead.get() > 0 {
            return Err(Self::give_up(span));
        }
        self.hand_on(true, ctx, span)?;
        self.at_front.set(true);
        Ok(())
    }

    /// Begins a computation ahead of the turn: one that a turn which is
    /// behind makes at once, though an earlier turn may make it too,
    /// because its result is the same whoever computes it unless it
    /// makes a node or writes something. Until what is returned is
    /// dropped, a step that needs the front ([`Self::come_to_front`])
    /// fails with an error no query catches. When the computation
    /// fails, of that error or its own, the caller puts everything back
    /// as it was ([`Self::forget`]), comes to the front and computes
    /// there.
    pub(crate) fn ahead(&self) -> Ahead<'_> {
        self.ahead.set(self.ahead.get() + 1);
        Ahead(self)
    }

    /// The error of a step that needs the front inside a computation
    /// ahead of the turn: it gives the computation up.
    fn give_up(span: Span) -> DynamicError {
        DynamicError::stopped(StopReason::Cancelled, span)
    }

    /// How much the turn has given and not handed on: to forget later
    /// what it gives from now on ([`Self::forget`]).
    pub(crate) fn given(&self) -> usize {
        self.tape.borrow().len()
    }

    /// Forgets what the turn has given since [`Self::given`] said
    /// `given`: what a computation ahead of the turn wrote that is not
    /// to count.
    pub(crate) fn forget(&self, given: usize) {
        self.tape.borrow_mut().truncate(given);
    }

    /// [`Self::come_to_front`] for a turn that has finished a
    /// computation ahead of its turn which wrote something: what the
    /// turn gave before the computation (up to `given`) is handed on,
    /// what the computation wrote is held back and returned. The caller
    /// looks whether an earlier turn has made the computation meanwhile:
    /// if so it drops what was held back, else it gives it back
    /// ([`Self::give_back`]), and the computation is the one a single
    /// thread would have made here.
    ///
    /// # Errors
    /// As [`Self::come_to_front`]; inside another computation ahead of
    /// the turn, the error that gives that one up.
    pub(crate) fn come_to_front_holding(
        &self,
        given: usize,
        ctx: &DynamicContext,
        span: Span,
    ) -> R<Vec<Entry>> {
        if self.ahead.get() > 0 {
            return Err(Self::give_up(span));
        }
        let held = {
            let mut tape = self.tape.borrow_mut();
            let at = given.min(tape.len());
            tape.split_off(at)
        };
        self.hand_on(true, ctx, span)?;
        self.at_front.set(true);
        Ok(held)
    }

    /// Gives what [`Self::come_to_front_holding`] held back. The turn
    /// has then given something since it came to the front, so it hands
    /// that on before its next step that needs the front.
    pub(crate) fn give_back(&self, held: Vec<Entry>) {
        if !held.is_empty() {
            self.at_front.set(false);
        }
        self.tape.borrow_mut().extend(held);
    }
}

/// What a divided loop is run for: the parts of its
/// [`crate::steps::StepKind::For`].
pub(crate) struct Each<'s> {
    /// The variable's place in the frame.
    pub(crate) place: usize,
    /// The place of the position variable.
    pub(crate) position: Option<usize>,
    /// The variable.
    pub(crate) var: &'s LocalVar,
    /// The declared type of one item.
    pub(crate) item_ty: Option<&'s SeqType>,
    /// Where the input is written.
    pub(crate) at: Span,
    /// What a turn computes.
    pub(crate) body: &'s Step,
}

/// How fast one thread ran the turns of a loop before threads were
/// started for it: so many checks of the stop signal in so many
/// nanoseconds. A divided loop is held against it, because several
/// threads are not always faster than one: turns that write to what the
/// run shares wait for each other, and turns that read the same
/// document count its node handles on one counter, which every thread
/// then waits for.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pace {
    checks: u64,
    ns: u64,
}

impl Pace {
    /// How long one thread would take for `work` checks, in
    /// nanoseconds.
    fn alone(self, work: u64) -> u64 {
        let ns = u128::from(work) * u128::from(self.ns) / u128::from(self.checks.max(1));
        u64::try_from(ns).unwrap_or(u64::MAX)
    }
}

/// Whether work that one thread would take `alone` nanoseconds for, and
/// that took `ns` on several, pays for its threads: it must be a fifth
/// faster at least. Anything less is within what the measure is off by,
/// and the threads are better left to another loop or another query.
fn pays(alone: u64, ns: u64) -> bool {
    u128::from(alone) * 5 >= u128::from(ns) * 6
}

/// What a run has measured of one loop, over every time it was divided.
#[derive(Debug, Default)]
pub(crate) struct Site {
    /// How long one thread would have taken, by its pace before each
    /// division.
    alone: u64,
    /// How long the divided loop took.
    ns: u64,
    /// Threads did not pay here: the loop is not divided again in this
    /// run.
    no: bool,
}

/// What a run has measured of its loops, by the address of the step
/// each one's turns run.
pub(crate) type Sites = HashMap<usize, Site>;

/// The pace a divided loop is held against, and from when.
struct Judge {
    pace: Pace,
    since: Instant,
}

/// What [`Run::turns`] knows of the pace of the thread that runs it.
enum Alone {
    /// Nothing: the loop has not been worth dividing so far.
    Unasked,
    /// It is being measured: the clock and the work when that began.
    Timing(Instant, u64),
    /// It is known; `None` where the host says threads are always
    /// worth starting ([`DynamicContext::cores_from`] 0), and nothing is
    /// measured.
    Known(Option<Pace>),
}

/// What [`Run::turns`] asks of the loop it runs.
pub(crate) enum Out<'o> {
    /// Run the body for the turn that was just begun, in place: its
    /// items go straight to whoever takes the loop's items. The scope is
    /// the turn's: the taker runs outside it
    /// ([`PlaceScope::outside`]).
    Here(&'o mut PlaceScope),
    /// Take this item, which a turn that ran apart gave.
    Item(Item),
}

/// What takes the turns of a loop: see [`Out`].
pub(crate) type Taker<'t, 'a> = &'t mut dyn FnMut(&mut Run<'a>, Out<'_>) -> R<Flow>;

/// One turn of a divided loop, from when a thread takes it until the
/// front has handed it on.
enum Slot {
    /// A helper runs it.
    Running,
    /// The front runs it in place.
    Here,
    /// No helper takes it: the front will run it in place
    /// ([`Turns::kept`]).
    Kept,
    /// Its helper has handed on its tape so far and waits: for the tape
    /// to be taken, or with `front` to be the turn one thread would be
    /// running.
    Asking { tape: Vec<Entry>, front: bool },
    /// The front is handing on what the turn gave.
    Taken,
    /// What its helper waited for is so.
    Granted,
    /// It has ended, with this tape and this result.
    Done { tape: Vec<Entry>, out: R<()> },
}

/// Where the turns of a divided loop are.
struct Turns {
    /// The earliest turn not yet handed on.
    front: usize,
    /// The earliest turn no thread has taken.
    next: usize,
    /// How many turns there are.
    len: usize,
    /// The turns from `front` up to `next`.
    slots: VecDeque<Slot>,
    /// The loop has ended: with every turn handed on, or early.
    over: bool,
    /// How many helpers the loop has.
    helpers: usize,
    /// The turn the helpers leave for the front. While the front runs a
    /// turn in place each helper runs about one turn too, and their
    /// tapes are what the front finds next. Were the turn after those
    /// taken by a helper as well, the front would come to it while it
    /// still ran and wait: so that turn is kept for the front, which
    /// then works as much as a helper does.
    kept: Option<usize>,
    /// How many checks of the stop signal the turns that ended since
    /// the loop was divided made, on whichever thread.
    work: u64,
    /// How many turns ended since the loop was divided.
    ended: usize,
    /// The number of ended turns from which the loop is judged next.
    judge_at: usize,
    /// The loop was not faster on its threads than on one
    /// ([`Loop::judge`]): the helpers take no more turns, and the front
    /// runs the rest in place.
    alone: bool,
}

/// A loop whose turns several threads run: what they tell each other.
pub(crate) struct Loop {
    turns: Mutex<Turns>,
    /// Told whenever `turns` changes.
    changed: Condvar,
    /// Left when the loop ends early.
    left: Arc<Left>,
    /// The run's shares, which waiting threads lend.
    permits: Arc<Permits>,
    /// How many trees the helpers made, each adding its own when it
    /// ends: the thread that came to the loop counts them as its own
    /// ([`urdr_xdm::TreeId::made_for_here`]).
    made: AtomicU64,
    /// What the loop is held against, unless the host says threads are
    /// always worth starting.
    judge: Option<Judge>,
}

impl Loop {
    fn lock(&self) -> MutexGuard<'_, Turns> {
        // A thread that panicked holding the lock has left the turns as
        // they were: nothing is written halfway under it.
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until the turns change, or a tick has passed.
    fn wait<'l>(&'l self, turns: MutexGuard<'l, Turns>) -> MutexGuard<'l, Turns> {
        self.permits.lent(|| {
            self.changed
                .wait_timeout(turns, TICK)
                .map_or_else(|e| e.into_inner().0, |(turns, _)| turns)
        })
    }

    /// The next turn for a helper, or `None` when none is left for it.
    fn claim(&self) -> Option<usize> {
        let mut turns = self.lock();
        loop {
            if turns.over || turns.alone || turns.next >= turns.len {
                return None;
            }
            if turns.next - turns.front < WINDOW {
                let turn = turns.next;
                turns.next += 1;
                if turns.kept == Some(turn) {
                    turns.slots.push_back(Slot::Kept);
                    continue;
                }
                turns.slots.push_back(Slot::Running);
                return Some(turn);
            }
            turns = self.wait(turns);
        }
    }

    /// A helper's turn has ended, having made `work` checks of the stop
    /// signal.
    fn done(&self, turn: usize, tape: Vec<Entry>, out: R<()>, work: u64) {
        let mut turns = self.lock();
        if turns.over {
            return;
        }
        turns.work += work;
        turns.ended += 1;
        let at = turn - turns.front;
        if let Some(slot) = turns.slots.get_mut(at) {
            *slot = Slot::Done { tape, out };
        }
        drop(turns);
        self.changed.notify_all();
    }

    /// A helper hands on the tape of its turn so far and waits until
    /// the front has taken it and, with `front`, has come to the front
    /// itself.
    fn ask(
        &self,
        turn: usize,
        tape: Vec<Entry>,
        front: bool,
        ctx: &DynamicContext,
        span: Span,
    ) -> R<()> {
        let mut turns = self.lock();
        if !turns.over {
            let at = turn - turns.front;
            if let Some(slot) = turns.slots.get_mut(at) {
                *slot = Slot::Asking { tape, front };
            }
            self.changed.notify_all();
        }
        loop {
            if turns.over {
                return Err(DynamicError::stopped(StopReason::Cancelled, span));
            }
            let at = turn - turns.front;
            if let Some(slot @ Slot::Granted) = turns.slots.get_mut(at) {
                *slot = Slot::Running;
                return Ok(());
            }
            turns = self.wait(turns);
            // A turn that waits still stops with its query, and when it
            // is no longer wanted.
            ctx.interrupt.look(span)?;
        }
    }

    /// Looks whether the loop is faster on its threads than the thread
    /// that came to it was alone, once enough turns have ended for that
    /// to be seen, and again after as many more. A loop that is not
    /// stands its helpers down: they end the turns they run and take no
    /// more. The result is the same either way; only the time differs.
    fn judge(&self, turns: &mut Turns) {
        let Some(judge) = &self.judge else {
            return;
        };
        if turns.alone || turns.ended < turns.judge_at {
            return;
        }
        turns.judge_at = turns.ended + 4 * (turns.helpers + 1);
        let ns = judge.since.elapsed();
        if ns < JUDGED_FROM {
            return;
        }
        let ns = u64::try_from(ns.as_nanos()).unwrap_or(u64::MAX);
        if !pays(judge.pace.alone(turns.work), ns) {
            turns.alone = true;
            self.changed.notify_all();
        }
    }

    /// Ends the loop. One that ended early leaves the turns that still
    /// run.
    fn end(&self, whole: bool) {
        if !whole {
            self.left.leave();
        }
        let mut turns = self.lock();
        turns.over = true;
        turns.slots.clear();
        drop(turns);
        self.changed.notify_all();
    }
}

impl<'a> Run<'a> {
    /// Begins turn number `turn` (from 0) of a loop, for `item`.
    fn begin_turn(&mut self, each: &Each<'_>, item: &Item, turn: usize) -> R<()> {
        // Each turn is a chance to stop a long-running query.
        self.ctx().interrupt.check(each.at)?;
        crate::flwor::check(std::slice::from_ref(item), each.item_ty, each.var, each.at)?;
        self.set(each.place, Sequence::one(item.clone()));
        if let Some(p) = each.position {
            self.set(p, crate::prepared::integer(turn + 1));
        }
        Ok(())
    }

    /// Runs the turns of the loop `each` over `items`, under
    /// [`DynamicContext::cores`]: `taker` is asked to run a turn in
    /// place, or to take an item a turn that ran apart gave, in the
    /// order one thread would give the items.
    pub(crate) fn turns(
        &mut self,
        items: &Sequence,
        each: &Each<'_>,
        taker: Taker<'_, 'a>,
    ) -> R<Flow> {
        let ctx = self.ctx();
        let cores = ctx.cores.map_or(1, std::num::NonZeroUsize::get);
        let items = items.as_slice();
        let mut scope = Place::enter_turns_here();
        let mut work = 0u64;
        let mut divide = cores > 1;
        let mut alone = Alone::Unasked;
        for turn in 0..items.len() {
            let rest = items.len() - turn;
            let from = ctx.cores_from.unwrap_or(REST);
            if divide && rest >= 2 && worth(from, work, turn, rest) {
                // Before threads are started the pace of this thread
                // alone is taken, over the next turns: what the loop is
                // held against once it is divided.
                match alone {
                    Alone::Unasked if from == 0 => alone = Alone::Known(None),
                    Alone::Unasked
                        if self
                            .cx
                            .q
                            .sites
                            .lock()
                            .get(&site(each))
                            .is_some_and(|s| s.no) =>
                    {
                        divide = false;
                    }
                    Alone::Unasked => alone = Alone::Timing(Instant::now(), work),
                    Alone::Timing(since, at) if work - at >= ALONE => {
                        let ns = u64::try_from(since.elapsed().as_nanos()).unwrap_or(u64::MAX);
                        alone = Alone::Known(Some(Pace {
                            checks: work - at,
                            ns,
                        }));
                    }
                    Alone::Timing(..) | Alone::Known(_) => {}
                }
                if let Alone::Known(pace) = alone {
                    let permits = self.cx.q.permits();
                    let helpers = permits.take((cores - 1).min(rest - 1));
                    if helpers > 0 {
                        let under = scope.place();
                        let turns = Divided {
                            first: turn,
                            helpers,
                            pace,
                        };
                        return self.divided(items, turns, each, taker, &under, &mut scope);
                    }
                }
            }
            let before = ctx.interrupt.checks();
            scope.turn(turn_number(turn));
            self.begin_turn(each, &items[turn], turn)?;
            if taker(self, Out::Here(&mut scope))? == Flow::Stop {
                return Ok(Flow::Stop);
            }
            work += u64::from(ctx.interrupt.checks().wrapping_sub(before));
        }
        Ok(Flow::More)
    }

    /// [`Self::turns`] from turn `first` on, with `helpers` threads
    /// started for the loop, whose shares of the run are taken already.
    #[inline(never)]
    fn divided(
        &mut self,
        items: &[Item],
        how: Divided,
        each: &Each<'_>,
        taker: Taker<'_, 'a>,
        under: &Place,
        scope: &mut PlaceScope,
    ) -> R<Flow> {
        let Divided {
            first,
            helpers,
            pace,
        } = how;
        let ctx = self.ctx();
        let permits = Arc::clone(self.cx.q.permits());
        let left = Left::inside(ctx.interrupt.part_of().cloned());
        let lp = Arc::new(Loop {
            turns: Mutex::new(Turns {
                front: first,
                next: first,
                len: items.len(),
                slots: VecDeque::new(),
                over: false,
                helpers,
                kept: None,
                work: 0,
                ended: 0,
                judge_at: 4 * (helpers + 1),
                alone: false,
            }),
            changed: Condvar::new(),
            left: Arc::clone(&left),
            permits: Arc::clone(&permits),
            made: AtomicU64::new(0),
            judge: pace.map(|pace| Judge {
                pace,
                since: Instant::now(),
            }),
        });
        let seed = self.cx.seed(self.frame_of_call(), under.clone());
        let stack = crate::stack::size_to_go_on(seed.stack());
        let flow = std::thread::scope(|threads| {
            for _ in 0..helpers {
                // Each helper has a context of its own, so that it
                // counts its own checks of the stop signal.
                let mut own = ctx.clone();
                own.interrupt = ctx.interrupt.for_part(Arc::clone(&left));
                let (lp, seed, permits) = (Arc::clone(&lp), &seed, Arc::clone(&permits));
                let started = std::thread::Builder::new()
                    .name("urdr-turns".into())
                    .stack_size(stack)
                    .spawn_scoped(threads, move || {
                        help(&own, seed, &lp, items, each);
                        permits.give(1);
                    });
                // A thread that cannot be started is done without: the
                // turns it would have run are run by the others.
                if started.is_err() {
                    self.cx.q.permits().give(1);
                }
            }
            let flow = self.front(&lp, items, each, taker, scope);
            lp.end(matches!(flow, Ok(Flow::More)));
            flow
        });
        // Every helper has ended. A call around this loop made the trees
        // its turns made, whichever thread ran them.
        urdr_xdm::TreeId::made_for_here(lp.made.load(Ordering::Relaxed));
        if let Some(judge) = &lp.judge {
            // What the run knows of this loop now: one that did not
            // pay, here or over all the times it was divided, is not
            // divided again.
            let ns = u64::try_from(judge.since.elapsed().as_nanos()).unwrap_or(u64::MAX);
            let (work, stood_down) = {
                let turns = lp.lock();
                (turns.work, turns.alone)
            };
            let mut sites = self.cx.q.sites.lock();
            let known = sites.entry(site(each)).or_default();
            known.alone = known.alone.saturating_add(judge.pace.alone(work));
            known.ns = known.ns.saturating_add(ns);
            known.no |= stood_down
                || (known.ns >= u64::try_from(JUDGED_FROM.as_nanos()).unwrap_or(u64::MAX)
                    && !pays(known.alone, known.ns));
        }
        flow
    }

    /// What the thread that came to a divided loop does: it hands on
    /// what the helpers' turns gave, in the order of the turns, and runs
    /// in place the earliest turn whenever no helper has taken it.
    fn front(
        &mut self,
        lp: &Loop,
        items: &[Item],
        each: &Each<'_>,
        taker: Taker<'_, 'a>,
        scope: &mut PlaceScope,
    ) -> R<Flow> {
        let ctx = self.ctx();
        let mut turns = lp.lock();
        loop {
            if turns.over {
                // Only this thread ends the loop, but for a helper that
                // panicked: the panic is raised here when the threads
                // are joined.
                return Err(DynamicError::stopped(StopReason::Cancelled, each.at));
            }
            if turns.front >= turns.len {
                return Ok(Flow::More);
            }
            let here = if turns.front == turns.next {
                turns.next += 1;
                turns.slots.push_back(Slot::Here);
                true
            } else if let Some(slot @ Slot::Kept) = turns.slots.front_mut() {
                *slot = Slot::Here;
                true
            } else {
                false
            };
            if here {
                let turn = turns.front;
                // The turn this thread comes to when every helper has
                // run a turn meanwhile is kept for it, unless the
                // helpers are further ahead than that already.
                let next = turn + turns.helpers + 1;
                turns.kept = (next >= turns.next && next < turns.len).then_some(next);
                drop(turns);
                let before = ctx.interrupt.checks();
                scope.turn(turn_number(turn));
                self.begin_turn(each, &items[turn], turn)?;
                if taker(self, Out::Here(scope))? == Flow::Stop {
                    return Ok(Flow::Stop);
                }
                turns = lp.lock();
                turns.work += u64::from(ctx.interrupt.checks().wrapping_sub(before));
                turns.ended += 1;
                lp.judge(&mut turns);
                turns.slots.pop_front();
                turns.front += 1;
                lp.changed.notify_all();
                continue;
            }
            let Some(slot) = turns.slots.front_mut() else {
                return Ok(Flow::More);
            };
            match std::mem::replace(slot, Slot::Taken) {
                Slot::Done { tape, out } => {
                    drop(turns);
                    if scope.outside(|| self.replay(tape, taker))? == Flow::Stop {
                        return Ok(Flow::Stop);
                    }
                    if let Err(error) = out {
                        ctx.interrupt.raised_by_part(&error);
                        return Err(error);
                    }
                    turns = lp.lock();
                    lp.judge(&mut turns);
                    turns.slots.pop_front();
                    turns.front += 1;
                    lp.changed.notify_all();
                }
                Slot::Asking { tape, front } => {
                    drop(turns);
                    if scope.outside(|| self.replay(tape, taker))? == Flow::Stop {
                        return Ok(Flow::Stop);
                    }
                    if front {
                        // The turn is the one a single thread would be
                        // running only once this thread's own turn is,
                        // on the loops around this one.
                        self.cx.q.come_to_front(each.at)?;
                    }
                    turns = lp.lock();
                    if let Some(slot) = turns.slots.front_mut() {
                        *slot = Slot::Granted;
                    }
                    lp.changed.notify_all();
                }
                waiting => {
                    *slot = waiting;
                    turns = lp.wait(turns);
                    ctx.interrupt.look(each.at)?;
                }
            }
        }
    }

    /// Hands on what a turn that ran apart gave.
    fn replay(&mut self, tape: Vec<Entry>, taker: Taker<'_, 'a>) -> R<Flow> {
        for entry in tape {
            match entry {
                Entry::Item(item) => {
                    if taker(self, Out::Item(item))? == Flow::Stop {
                        return Ok(Flow::Stop);
                    }
                }
                Entry::Trace(label, value) => self.cx.q.trace(&label, &value),
                Entry::Updates(updates) => self.cx.q.pending.borrow_mut().merge(updates),
            }
        }
        Ok(Flow::More)
    }
}

/// The number of turn `turn` (from 0) in the places of its trees. Zero is
/// left free.
/// What [`Run::turns`] found when it divided a loop.
struct Divided {
    /// The first turn that is run divided.
    first: usize,
    /// How many threads are started, whose shares of the run are taken
    /// already.
    helpers: usize,
    /// The pace of this thread alone, if it was measured.
    pace: Option<Pace>,
}

/// What a run knows a loop by ([`Sites`]).
fn site(each: &Each<'_>) -> usize {
    std::ptr::from_ref(each.body).addr()
}

fn turn_number(turn: usize) -> u64 {
    u64::try_from(turn).unwrap_or(u64::MAX).saturating_add(1)
}

/// Whether threads are worth starting for the `rest` turns still to come
/// of a loop whose first `done` turns made `work` checks of the stop
/// signal, when they are worth starting from `from` checks on
/// ([`DynamicContext::cores_from`]).
fn worth(from: u64, work: u64, done: usize, rest: usize) -> bool {
    if from == 0 {
        return true;
    }
    if done == 0 {
        return false;
    }
    let (done, rest) = (done as u64, rest as u64);
    work.saturating_mul(TURNS) >= from.saturating_mul(done)
        && work.saturating_mul(rest) / done >= from
}

/// What a helper does: turn after turn of the loop `lp`, apart, until no
/// turn is left for it.
fn help(ctx: &DynamicContext, seed: &Seed, lp: &Arc<Loop>, items: &[Item], each: &Each<'_>) {
    crate::stack::go_on(seed.stack());
    let Some((cx, frame)) = seed.grow(ctx) else {
        return;
    };
    let made = urdr_xdm::TreeId::made_here();
    let apart = std::rc::Rc::clone(cx.q.apart());
    // The thread that came to the loop waits for this one's turns: were
    // this one to panic, it would wait for ever.
    let _ended_if_unwound = EndIfUnwound(lp);
    let mut run = Run::new(cx, frame);
    let mut scope = Place::enter_turns(seed.under());
    while let Some(turn) = lp.claim() {
        *apart.turn.borrow_mut() = Some((Arc::clone(lp), turn));
        apart.at_front.set(false);
        scope.turn(turn_number(turn));
        let before = ctx.interrupt.checks();
        let out = run.begin_turn(each, &items[turn], turn).and_then(|()| {
            run.push(each.body, &mut |run, item| {
                run.cx.q.apart().give(item, run.cx.q.ctx, each.at)
            })
            .map(|_| ())
        });
        let mut tape = std::mem::take(&mut *apart.tape.borrow_mut());
        let updates = std::mem::take(&mut *run.cx.q.pending.borrow_mut());
        if !updates.is_empty() {
            tape.push(Entry::Updates(updates));
        }
        *apart.turn.borrow_mut() = None;
        let work = u64::from(ctx.interrupt.checks().wrapping_sub(before));
        lp.done(turn, tape, out, work);
    }
    lp.made.fetch_add(
        urdr_xdm::TreeId::made_here().wrapping_sub(made),
        Ordering::Relaxed,
    );
}

/// Ends a loop when the helper that holds this panics.
struct EndIfUnwound<'l>(&'l Loop);

impl Drop for EndIfUnwound<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.end(false);
        }
    }
}

impl Cx<'_> {
    /// Whether a loop here may be run by [`Run::turns`].
    #[inline]
    pub(crate) fn divides(&self) -> bool {
        self.q.ctx.cores.is_some()
    }

    /// Whether more than one thread may work on the run, so that what
    /// one of them builds is worth giving to the others.
    pub(crate) fn shares_indexes(&self) -> bool {
        self.q.ctx.cores.is_some_and(|n| n.get() > 1)
    }
}
