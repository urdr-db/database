//! The turns of a loop on several threads (decision `query-cores`).
//!
//! A `for` loop over the value of a variable has every item before its
//! first turn begins, or the host reads the item of each turn when the
//! turn comes to it ([`crate::LateItems`]), and what a turn computes does
//! not depend on the turns before it. Under [`DynamicContext::cores`] such a loop is run by
//! [`Run::turns`]: one turn after another on the thread that came to the
//! loop, until the turns have shown that they take long enough for other
//! threads to be worth starting, and from then on by that thread and by
//! the helpers of the run.
//!
//! The helpers are threads of the run, not of the loop ([`Helpers`],
//! decision `values-per-thread`, step 4): the first loop that is divided
//! starts them, and they wait for the next one until the last evaluation
//! in the run has ended ([`Using`]). A helper so keeps what it has made
//! for itself from loop to loop: its tables of the run, its dynamic
//! context and its readings of the long values that came to it. A loop
//! hands the helpers its turns as jobs ([`Job`]) that own all they need,
//! and takes back the jobs no helper has begun when it ends.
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
//!   The caller is [`crate::functions::call_declared`]. The threads do
//!   not each make the computation that all of them come to: the first
//!   claims the call and the others wait for its result
//!   ([`crate::eval::Claims`]). That wait may be for a later turn, so a
//!   thread gives its claims up before it waits for the front: the
//!   thread it would wait for may be waiting for one of them.
//! - **Leaving.** When a turn fails or the taker has enough, the later
//!   turns are no longer wanted ([`crate::Left`]): their threads stop at
//!   their next look at the clock and what they recorded is dropped. A
//!   turn that waits to come to the front is let go the same way, so it
//!   never does the step it waited for.
//!
//! The threads take the turns in *runs* ([`Turns::run`]): one turn at
//! first, and then as many as the runs that have ended say take about
//! [`RUN`] ([`Loop::paced`]), so one turn where the turns are long and
//! hundreds where they are short. A run is taken, recorded on one tape
//! and handed on as one. The clock that is read for it decides only
//! which thread runs a turn, so no result and no count of the run
//! depends on it.
//!
//! Threads are not always faster than one: turns that each come to the
//! front run one at a time, with a sleep and a wake between them. So a
//! divided loop that lasts is timed, tried for a moment on the thread
//! that came to it, and timed again ([`Judged`]). If it was no faster
//! divided, it goes on *alone* ([`Turns::alone`]): the helpers leave,
//! and the loop is not divided again in this run.
//!
//! The helpers leave a run for the front to run in place
//! ([`Turns::kept`]), so that the front computes as much as a helper. A
//! helper that ends a run takes the next before the front has woken to
//! hand that run on, so a front that only waited where it comes to a run
//! that still runs would wait for one run after another and compute
//! nothing: a loop on two threads would be run by one, with a wake for
//! every run. Whenever the front would wait it therefore keeps the next
//! run no one has begun ([`Loop::keep`]), and when it begins a run in
//! place with the helpers already ahead of it, it keeps the next one
//! then. Only where the helpers are a whole window ahead does it keep
//! none: the loop then waits for what the front hands on.
//!
//! A turn in place and a turn apart compute the same things in the same
//! order. They differ in how a node a constructor makes reaches the
//! taker: built straight into the taker's open node, or built as a tree
//! and copied there. Both take the same counts of their scope
//! ([`urdr_xdm::Place::skip`]).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use urdr_xdm::{Item, NodeHandle, Place, PlaceScope, Reading, SentItem, SentSequence, Sequence};
use urdr_xq_plan::Span;
use urdr_xq_update::SentUpdates;

use crate::eval::{Cx, Seed, Shared};
use crate::prepared::{Flow, Run};
use crate::steps::Turn;
use crate::{DynamicContext, DynamicError, LateItems, Left, StopReason};

type R<T> = Result<T, DynamicError>;

/// How many entries a tape holds before its turn hands it on and waits
/// for it to be taken: a turn that gives a great many items is held back
/// until the taker has caught up, as a turn in place is by its taker.
const TAPE: usize = 1024;

/// How many turns may be begun and not yet handed on: what the tapes of
/// a loop may hold together when an early turn takes much longer than
/// the turns after it. A loop whose runs are long may have twice its
/// threads' runs begun instead ([`Loop::window`]).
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

/// How long a run of turns is to take ([`Turns::run`]). Handing a run
/// on costs more than its lock: a thread that waits for another's run
/// sleeps, and wakes with little of what it worked on still at hand.
/// With runs of a tenth of a millisecond a loop of short turns on four
/// threads took one and a half times as long as with runs of two.
///
/// It is a time and not a count of checks, as the measure of whether a
/// loop is divided is ([`REST`]): a check is made for every call and
/// every node a path visits, so a turn of ten microseconds makes over a
/// thousand of them in one stylesheet and sixteen in another. How long
/// the runs are changes which thread runs a turn, which no result
/// depends on.
const RUN: Duration = Duration::from_millis(2);

/// How long the threads of a divided loop run before their pace is
/// measured ([`Judged`]): threads that were just started have little at
/// hand yet.
const WARMED: Duration = Duration::from_millis(4);

/// How long the pace of a divided loop is measured for, at least, before
/// the loop is tried on one thread, and once more after the trial. The
/// turns are handed on a run at a time ([`RUN`]), so a shorter stretch
/// would be a run or two of a thread out, as much as the difference
/// that is looked for.
const MEASURED: Duration = Duration::from_millis(32);

/// How long the thread that came to a loop runs turns in place for its
/// trial on one thread, at least, and how many turns; and how long the
/// trial may take before it is given up.
const TRIED: Duration = Duration::from_millis(2);
const TRIED_TURNS: usize = 8;
const TRIED_MOST: Duration = Duration::from_millis(12);

/// How long a thread waits for another before it looks at its own stop
/// signal again.
const TICK: Duration = Duration::from_millis(20);

/// What a turn that runs apart gives, in the order it gave it. A tape
/// goes from the thread that ran the turn to the front, so its values
/// are in the form that crosses threads (decision `values-per-thread`).
pub(crate) enum Entry {
    /// An item of its value.
    Item(SentItem),
    /// What `fn:trace` wrote: the label and the value.
    Trace(Box<str>, SentSequence),
    /// The updates it asked for (XQuery Update), all at the turn's end.
    Updates(SentUpdates),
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

    /// Takes up to `most` of the threads that are free, without waiting
    /// for any, for work a host does outside a run: reading a large
    /// document on several threads before a query begins. They are
    /// given back when the value returned is dropped. Inside a run,
    /// [`lend_threads`] takes them under the run's own number too.
    pub fn lend(self: &Arc<Self>, most: usize) -> Lent {
        Lent {
            count: self.0.take(most),
            from: Some(Lender::All(Arc::clone(self))),
        }
    }
}

/// Threads a host may use beside the one it is on until this is
/// dropped ([`SharedCores::lend`], [`lend_threads`]). None may be lent:
/// the work is then done on the one thread, with the same result.
#[derive(Debug)]
#[must_use = "the threads are given back when this is dropped"]
pub struct Lent {
    count: usize,
    from: Option<Lender>,
}

/// Where lent threads are given back.
#[derive(Debug)]
enum Lender {
    All(Arc<SharedCores>),
    Run(Arc<Permits>),
}

impl Lent {
    /// How many threads were lent.
    #[must_use]
    pub fn count(&self) -> usize {
        self.count
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        match self.from.take() {
            Some(Lender::All(all)) => all.0.give(self.count),
            Some(Lender::Run(permits)) => permits.give(self.count),
            None => {}
        }
    }
}

thread_local! {
    /// The count of the run that is calling its host on this thread
    /// ([`Permits::calling`]).
    static CALLING: RefCell<Option<Arc<Permits>>> = const { RefCell::new(None) };
}

/// Takes up to `most` threads for work a host does while a run calls
/// it, such as reading a large document on several threads inside
/// [`AvailableDocuments::doc`](crate::AvailableDocuments::doc). It takes
/// no more than the run may still start under its own number
/// ([`DynamicContext::cores`], less its threads at work) and under the
/// host's count over all queries ([`SharedCores`]), and never waits for
/// one. They are given back when the value returned is dropped, which
/// must be before the host returns to the run. Called anywhere else it
/// lends none.
pub fn lend_threads(most: usize) -> Lent {
    let permits = CALLING.with(|c| c.borrow().clone());
    match permits {
        Some(permits) => Lent {
            count: permits.take(most),
            from: Some(Lender::Run(permits)),
        },
        None => Lent {
            count: 0,
            from: None,
        },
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

    /// Runs `call`, a call of the host on this thread, which may take
    /// threads of the run meanwhile ([`lend_threads`]).
    pub(crate) fn calling<T>(self: &Arc<Self>, call: impl FnOnce() -> T) -> T {
        /// Puts back what was there, also when the host panics.
        struct Back(Option<Arc<Permits>>);
        impl Drop for Back {
            fn drop(&mut self) {
                let was = self.0.take();
                CALLING.with(|c| *c.borrow_mut() = was);
            }
        }
        let _back = Back(CALLING.with(|c| c.borrow_mut().replace(Arc::clone(self))));
        call()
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
    /// The loop and the run of turns the turn is in ([`Turns`]).
    turn: RefCell<Option<(Arc<Loop>, usize)>>,
    /// What the turn has given and not handed on.
    tape: RefCell<Vec<Entry>>,
    /// Whether the turn has come to the front and given nothing since.
    at_front: Cell<bool>,
    /// How many computations ahead of the turn are going on, one inside
    /// the other ([`Apart::ahead`]).
    ahead: Cell<u32>,
    /// How long the run of turns has waited for the front so far
    /// ([`Self::hand_on`]): time its thread did not work.
    waited: Cell<Duration>,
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
            .push(Entry::Trace(label.into(), value.to_sent()));
    }

    /// Records an item of the turn's value. A full tape is handed on
    /// first, and the turn waits until it was taken.
    fn give(&self, item: Item, ctx: &DynamicContext, span: Span) -> R<Flow> {
        self.at_front.set(false);
        let full = {
            let mut tape = self.tape.borrow_mut();
            tape.push(Entry::Item(item.to_sent()));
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
        let began = Instant::now();
        let asked = lp.ask(turn, tape, front, ctx, span);
        self.waited
            .set(self.waited.get().saturating_add(began.elapsed()));
        asked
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

/// The items of a loop whose turns may run on several threads.
#[derive(Clone)]
pub(crate) enum Input {
    /// A value the query has.
    Held(Sequence),
    /// Nodes the host reads when a turn comes to them.
    Late(Arc<dyn LateItems>),
}

impl Input {
    fn len(&self) -> usize {
        match self {
            Input::Held(items) => items.as_slice().len(),
            Input::Late(items) => items.len(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// [`Input`], in the form that crosses threads.
#[derive(Clone)]
enum SentInput {
    Held(SentSequence),
    Late(Arc<dyn LateItems>),
}

/// The nodes a thread has asked the host for, for the turns it is at.
#[derive(Default)]
struct Ready {
    /// The turn the next of `nodes` is for.
    next: usize,
    nodes: std::vec::IntoIter<NodeHandle>,
}

impl Ready {
    /// The most nodes that are worked out at a time.
    const MOST: usize = 256;

    /// The item of turn `turn` of a loop over `items`, for a thread that
    /// is to run the turns up to `end`.
    fn item(&mut self, items: &dyn LateItems, turn: usize, end: usize, at: Span) -> R<Item> {
        if self.next != turn || self.nodes.len() == 0 {
            let most = end.saturating_sub(turn).clamp(1, Self::MOST);
            let nodes = items.read(turn, most).map_err(|mut e| {
                e.span = at;
                e
            })?;
            self.nodes = nodes.into_iter();
        }
        self.next = turn + 1;
        self.nodes.next().map(Item::Node).ok_or_else(|| {
            DynamicError::w3c("FODC0002", "the host gave no item for its position", at)
        })
    }
}

/// What a divided loop is run for: the parts of its
/// [`crate::steps::StepKind::For`].
pub(crate) struct Each<'s> {
    /// The variable's place in the frame.
    pub(crate) place: usize,
    /// The place of the position variable.
    pub(crate) position: Option<usize>,
    /// Where the input is written.
    pub(crate) at: Span,
    /// The variable, the declared type of one item, and what a turn
    /// computes.
    pub(crate) turn: &'s Arc<Turn>,
}

/// [`Each`], as a helper holds it: for as long as it runs the loop's
/// turns.
struct Held {
    place: usize,
    position: Option<usize>,
    at: Span,
    turn: Arc<Turn>,
}

impl Held {
    fn of(each: &Each<'_>) -> Held {
        Held {
            place: each.place,
            position: each.position,
            at: each.at,
            turn: Arc::clone(each.turn),
        }
    }

    fn each(&self) -> Each<'_> {
        Each {
            place: self.place,
            position: self.position,
            at: self.at,
            turn: &self.turn,
        }
    }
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

/// One run of turns of a divided loop, from when a thread takes it
/// until the front has handed it on.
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
    /// It has ended, with this tape and this result; its turns made so
    /// many trees and nodes.
    Done {
        tape: Vec<Entry>,
        out: R<()>,
        made: u64,
    },
}

/// Whether threads that worked for `worked` between them in a stretch
/// of `time` worked one at a time, or nearly: for less than five
/// quarters of the stretch ([`Judged`]).
fn one_at_a_time(worked: Duration, time: Duration) -> bool {
    worked.saturating_mul(4) < time.saturating_mul(5)
}

/// How much of a loop was got through in how much time: so many turns,
/// which made so many trees and nodes ([`PlaceScope::counted`]). The
/// turns of a loop differ, and often by what they build, so a stretch
/// of few long turns is not slow for its few turns. What a turn makes
/// is counted the same whichever thread runs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pace {
    turns: usize,
    made: u64,
    time: Duration,
}

impl Pace {
    /// This and then `ran`, which took `took`.
    fn and(self, ran: Ran, took: Duration) -> Pace {
        Pace {
            turns: self.turns + ran.0,
            made: self.made.saturating_add(ran.1),
            time: self.time.saturating_add(took),
        }
    }

    /// Whether this is at most `tenths` tenths as fast as `other`, both
    /// by the turns and by what they made, if they made anything.
    fn at_most(self, tenths: u128, other: Pace) -> bool {
        let (mine, others) = (self.time.as_nanos(), other.time.as_nanos());
        let slow = |mine_did: u128, others_did: u128| {
            mine_did.saturating_mul(others).saturating_mul(10)
                <= others_did.saturating_mul(mine).saturating_mul(tenths)
        };
        slow(self.turns as u128, other.turns as u128)
            && (self.made == 0
                || other.made == 0
                || slow(u128::from(self.made), u128::from(other.made)))
    }

    /// Whether this is no faster than `other`.
    fn no_faster_than(self, other: Pace) -> bool {
        self.at_most(10, other)
    }
}

/// What a run of turns ran: so many turns, which made so many trees
/// and nodes.
type Ran = (usize, u64);

/// How a divided loop is judged: whether its threads get through the
/// turns faster than one thread does. They do not always. Turns that
/// each read a document, or write a result document, come to the front
/// first ([`Apart::come_to_front`]), so one thread works at a time and
/// every hand-over costs a sleep and a wake on top: such a loop took
/// nearly twice as long on four threads as on one. And threads that
/// all work may still be slower than one, when each must build for
/// itself what one thread builds once, or they meet on what they
/// share.
///
/// No count tells that, so the loop is timed, as the length of a run is
/// ([`RUN`]): what the times decide is which thread runs a turn, which
/// no result depends on. The turns handed on while the loop is divided
/// are held against the turns the thread that came to the loop runs in
/// place while the helpers are held back for a few milliseconds, the
/// *trial*. Turns differ, so the two stretches are next to each other,
/// and a loop goes on alone ([`Turns::alone`]) only when it was no
/// faster divided both before the trial and after it. Turns that get
/// shorter or longer along the loop then say the opposite once, and so
/// do threads that each built a table in the first stretch which one
/// thread builds once: the stretch after the trial has it built.
///
/// One kind of loop needs no trial. Where the turns come to the front
/// early, as turns that each read a document do, one thread works at a
/// time and the work goes from one processor to the next with every
/// turn: slower than one thread by a fifth, with nothing done twice.
/// A trial of a few turns does not tell that apart from turns that
/// differ. So while the pace of the divided loop is measured, the time
/// its threads work is added up too: the turns a helper runs, less
/// what it waits for the front, the turns the thread that came to the
/// loop runs in place, and its handing on of what the helpers gave. A
/// loop whose threads worked for less than five quarters of the
/// stretch between them ([`one_at_a_time`]) goes on alone at once. On
/// a machine with fewer processors than threads a thread also counts
/// as working while it waits for a processor, so the sum says little
/// there and the trial decides as before.
///
/// A loop is tried once in a run: what was found for it holds for the
/// times it is run again ([`crate::eval::Shared::goes_alone`],
/// [`crate::eval::Shared::gains`]). A loop that ends within a few dozen
/// milliseconds is never tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Judged {
    /// Not judged, or no longer: a loop whose division was asked for
    /// whatever its turns do, one that was found to gain, here or
    /// earlier in the run, and one whose trial was given up.
    Settled,
    /// The threads run until `until` before their pace is measured, the
    /// first time or, with the pace of the trial, the second.
    Warming { until: Instant, alone: Option<Pace> },
    /// The pace of the divided loop is being measured: `ran` has been
    /// handed on since `since`, and its threads have worked for
    /// `worked` between them.
    Divided {
        since: Instant,
        ran: Ran,
        worked: Duration,
        alone: Option<Pace>,
    },
    /// The trial: the helpers take no run, and the thread that came to
    /// the loop has run so many turns in place in so much time, the
    /// first of them begun at `began`, once what the helpers still had
    /// was handed on. `divided` is the pace measured before.
    Alone {
        began: Option<Instant>,
        ran: Pace,
        divided: Pace,
    },
}

/// What a judged loop was found to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    /// Its threads were no faster than one.
    Alone,
    /// They were faster, or the trial was given up.
    Gains,
}

impl Judged {
    /// A loop that is divided at `now`.
    fn from(now: Instant) -> Judged {
        Judged::Warming {
            until: now + WARMED,
            alone: None,
        }
    }

    /// Whether the time the threads work is being added up
    /// ([`Self::worked`]).
    fn measures(self) -> bool {
        matches!(self, Judged::Divided { .. })
    }

    /// A thread of the loop has worked for `time`.
    fn worked(&mut self, time: Duration) {
        if let Judged::Divided { worked, .. } = self {
            *worked = worked.saturating_add(time);
        }
    }

    /// Whether the helpers are held back.
    fn holds_back(self) -> bool {
        matches!(self, Judged::Alone { .. })
    }

    /// The thread that came to the loop begins a run in place at `now`:
    /// if it is the first of the trial, the trial is timed from here.
    fn begins_here(&mut self, now: Instant) {
        if let Judged::Alone { began, .. } = self {
            began.get_or_insert(now);
        }
    }

    /// Whether a trial has taken longer than a trial may by `now`: the
    /// thread that came to the loop is at turns too long to try.
    fn tried_too_long(self, now: Instant) -> bool {
        matches!(self, Judged::Alone { began: Some(began), .. }
            if now.saturating_duration_since(began) >= TRIED_MOST)
    }

    /// A run that ran `ran` has been handed on at `now`, by a loop of
    /// `threads` threads; `here` is how long the thread that came to
    /// the loop took for it if it ran it in place. Says what was found,
    /// once it is.
    fn handed(
        &mut self,
        ran: Ran,
        here: Option<Duration>,
        now: Instant,
        threads: usize,
    ) -> Option<Found> {
        match *self {
            Judged::Settled => None,
            Judged::Warming { until, alone } => {
                if now >= until {
                    *self = Judged::Divided {
                        since: now,
                        ran: (0, 0),
                        worked: Duration::ZERO,
                        alone,
                    };
                }
                None
            }
            Judged::Divided {
                since,
                ran: before,
                worked,
                alone,
            } => {
                let ran = (before.0 + ran.0, before.1.saturating_add(ran.1));
                let worked = worked.saturating_add(here.unwrap_or_default());
                let time = now.saturating_duration_since(since);
                if time < MEASURED || ran.0 < 4 * TRIED_TURNS * threads {
                    *self = Judged::Divided {
                        since,
                        ran,
                        worked,
                        alone,
                    };
                    return None;
                }
                if one_at_a_time(worked, time) {
                    // No trial tells more than that.
                    *self = Judged::Settled;
                    return Some(Found::Alone);
                }
                let divided = Pace::default().and(ran, time);
                match alone {
                    None => {
                        *self = Judged::Alone {
                            began: None,
                            ran: Pace::default(),
                            divided,
                        };
                        None
                    }
                    Some(alone) => {
                        *self = Judged::Settled;
                        Some(if divided.no_faster_than(alone) {
                            Found::Alone
                        } else {
                            Found::Gains
                        })
                    }
                }
            }
            Judged::Alone {
                began,
                ran: before,
                divided,
            } => {
                let alone = here.map_or(before, |took| before.and(ran, took));
                if alone.time >= TRIED && alone.turns >= TRIED_TURNS {
                    if divided.no_faster_than(alone) {
                        // Once more, to be held against the same trial.
                        *self = Judged::Warming {
                            until: now + WARMED,
                            alone: Some(alone),
                        };
                        return None;
                    }
                    *self = Judged::Settled;
                    return Some(Found::Gains);
                }
                if self.tried_too_long(now) {
                    // Such a loop is left divided.
                    *self = Judged::Settled;
                    return Some(Found::Gains);
                }
                *self = Judged::Alone {
                    began,
                    ran: alone,
                    divided,
                };
                None
            }
        }
    }
}

/// Where the turns of a divided loop are. A thread takes the turns in
/// *runs*, some turns one after another: a run is what is taken,
/// recorded on one tape and handed on, so that a loop of very many
/// short turns does not pay for a hand-over per turn. Runs are counted
/// from 0, from the first turn of the loop that is divided.
struct Turns {
    /// The earliest run not yet handed on.
    front: usize,
    /// The earliest run no thread has taken.
    next: usize,
    /// The earliest turn no run has.
    at: usize,
    /// How many turns the next run gets, if so many are left for it
    /// ([`Loop::take`]): one at first, and then as many as the runs
    /// that have ended say take about [`RUN`] ([`Loop::paced`]).
    run: usize,
    /// The runs from `front` up to `next`, and the turns of each.
    slots: VecDeque<Slot>,
    spans: VecDeque<std::ops::Range<usize>>,
    /// How many threads wait for the turns to change ([`Loop::wait`]):
    /// with none, a change is told to no one.
    waiting: usize,
    /// The loop has ended: with every turn handed on, or early.
    over: bool,
    /// How many helpers the loop has.
    helpers: usize,
    /// How many of them have not ended their work for the loop: the
    /// thread that came to the loop waits for them before it goes on.
    working: usize,
    /// One of them panicked.
    panicked: bool,
    /// The run the helpers leave for the front, when no helper has come
    /// to it yet. While the front runs a run in place each helper runs
    /// about one run too, and their tapes are what the front finds
    /// next. Were the run after those taken by a helper as well, the
    /// front would come to it while it still ran and wait: so that run
    /// is kept for the front, which then works as much as a helper
    /// does. A run that is kept at once has a slot ([`Slot::Kept`],
    /// [`Loop::keep`]) and is not named here.
    kept: Option<usize>,
    /// Whether the threads get through the turns faster than one does,
    /// and what was found ([`Judged`]). A loop whose threads do not goes
    /// on *alone*: the helpers end the runs they have and take no more,
    /// and the thread that came to the loop runs the turns that are
    /// left in place, as it would have run them all had the loop not
    /// been divided.
    judged: Judged,
    found: Option<Found>,
    alone: bool,
}

/// A loop whose turns several threads run: what they tell each other.
pub(crate) struct Loop {
    turns: Mutex<Turns>,
    /// Told when `turns` changes and a thread waits for that.
    changed: Condvar,
    /// How many turns the loop has.
    total: usize,
    /// Whether the runs grow to take about [`RUN`]. If not, every run
    /// is one turn: for a loop whose division was asked for whatever
    /// its turns do ([`DynamicContext::cores_from`] zero).
    paced: bool,
    /// Left when the loop ends early.
    left: Arc<Left>,
    /// The run's shares, which waiting threads lend.
    permits: Arc<Permits>,
    /// How many trees the helpers made, each adding its own when it
    /// ends: the thread that came to the loop counts them as its own
    /// ([`urdr_xdm::TreeId::made_for_here`]).
    made: AtomicU64,
}

impl Loop {
    fn lock(&self) -> MutexGuard<'_, Turns> {
        // A thread that panicked holding the lock has left the turns as
        // they were: nothing is written halfway under it.
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until the turns change, or a tick has passed.
    fn wait<'l>(&'l self, mut turns: MutexGuard<'l, Turns>) -> MutexGuard<'l, Turns> {
        turns.waiting += 1;
        let mut turns = self.permits.lent(|| {
            self.changed
                .wait_timeout(turns, TICK)
                .map_or_else(|e| e.into_inner().0, |(turns, _)| turns)
        });
        turns.waiting -= 1;
        turns
    }

    /// Tells the threads that wait for the turns to change, which
    /// `turns` has just been changed for. The lock is let go first.
    fn tell(&self, turns: MutexGuard<'_, Turns>) {
        let waiting = turns.waiting > 0;
        drop(turns);
        if waiting {
            self.changed.notify_all();
        }
    }

    /// Begins the next run, as `slot`: its number and its turns, or
    /// `None` when no turn is left. The run gets [`Turns::run`] turns,
    /// but never so many that the threads would not each get several
    /// runs of what is left: the last runs of a loop are short, so that
    /// no thread is still at a long one when the others have ended.
    fn take(&self, turns: &mut Turns, slot: Slot) -> Option<(usize, std::ops::Range<usize>)> {
        let left = self.total.checked_sub(turns.at).filter(|left| *left > 0)?;
        let most = (left / (4 * (turns.helpers + 1))).max(1);
        let span = turns.at..turns.at + turns.run.clamp(1, most);
        turns.at = span.end;
        turns.next += 1;
        turns.slots.push_back(slot);
        turns.spans.push_back(span.clone());
        Some((turns.next - 1, span))
    }

    /// A run of `ran` turns has ended that took `took`: the runs begun
    /// from now on get as many turns as would have taken [`RUN`], at
    /// most twice and at least half as many as the runs before them.
    fn paced(&self, turns: &mut Turns, ran: usize, took: Duration) {
        if !self.paced || ran == 0 {
            return;
        }
        let fit = (ran as u128).saturating_mul(RUN.as_nanos()) / took.as_nanos().max(1);
        let fit = usize::try_from(fit).unwrap_or(usize::MAX);
        turns.run = fit.clamp(turns.run / 2, turns.run.saturating_mul(2)).max(1);
    }

    /// A run that ran `ran` has been handed on at `now`; `here` is how
    /// long this thread took for it if it ran it in place
    /// ([`Judged::handed`]).
    fn handed(&self, turns: &mut Turns, ran: Ran, here: Option<Duration>, now: Instant) {
        let held_back = turns.judged.holds_back();
        if let Some(found) = turns.judged.handed(ran, here, now, turns.helpers + 1) {
            self.found(turns, found);
        }
        if held_back && !turns.judged.holds_back() && turns.waiting > 0 {
            self.changed.notify_all();
        }
    }

    /// The loop was found to do `found`.
    fn found(&self, turns: &mut Turns, found: Found) {
        turns.found = Some(found);
        if found == Found::Alone {
            turns.alone = true;
            turns.kept = None;
        }
        if turns.waiting > 0 {
            self.changed.notify_all();
        }
    }

    /// How many runs may be begun and not yet handed on: [`WINDOW`]
    /// turns, and no fewer runs than two for each thread.
    fn window(turns: &Turns) -> usize {
        (WINDOW / turns.run.max(1)).max(2 * (turns.helpers + 1))
    }

    /// Keeps the next run no thread has begun for the thread that came
    /// to the loop, if there is one: no helper takes it, and the front
    /// runs it in place when it has handed on the runs before it.
    fn keep(&self, turns: &mut Turns) {
        turns.kept = None;
        self.take(turns, Slot::Kept);
    }

    /// The next run for a helper and its turns, or `None` when none is
    /// left for it.
    fn claim(&self) -> Option<(usize, std::ops::Range<usize>)> {
        let mut turns = self.lock();
        loop {
            if turns.over || turns.alone || turns.at >= self.total {
                return None;
            }
            if turns.judged.holds_back() {
                // Held back for the trial, but not for long: the thread
                // that came to the loop may be at a turn that takes it
                // much longer than a trial is to take.
                if !turns.judged.tried_too_long(Instant::now()) {
                    turns = self.wait(turns);
                    continue;
                }
                turns.judged = Judged::Settled;
                self.found(&mut turns, Found::Gains);
            }
            if turns.next - turns.front < Self::window(&turns) {
                if turns.kept == Some(turns.next) {
                    self.take(&mut turns, Slot::Kept)?;
                    continue;
                }
                return self.take(&mut turns, Slot::Running);
            }
            turns = self.wait(turns);
        }
    }

    /// A helper's run has ended: with its last turn, or with the error
    /// of the turn it stopped at. It ran `ran`, which took `took`, of
    /// which the helper waited for the front for `waited`.
    fn done(
        &self,
        run: usize,
        tape: Vec<Entry>,
        out: R<()>,
        ran: Ran,
        (took, waited): (Duration, Duration),
    ) {
        let mut turns = self.lock();
        if turns.over {
            return;
        }
        if out.is_ok() {
            self.paced(&mut turns, ran.0, took);
        }
        turns.judged.worked(took.saturating_sub(waited));
        let at = run - turns.front;
        if let Some(slot) = turns.slots.get_mut(at) {
            let made = ran.1;
            *slot = Slot::Done { tape, out, made };
        }
        self.tell(turns);
    }

    /// A helper hands on the tape of its run of turns so far (`turn` is
    /// the run) and waits until the front has taken it and, with
    /// `front`, has come to the front itself.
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
            if turns.waiting > 0 {
                self.changed.notify_all();
            }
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

    /// Waits until every helper has ended its work for the loop, which
    /// has ended; `untaken` of them never began. Says whether one
    /// panicked.
    fn wait_for_helpers(&self, untaken: usize) -> bool {
        let mut turns = self.lock();
        turns.working = turns.working.saturating_sub(untaken);
        while turns.working > 0 {
            turns = self
                .changed
                .wait(turns)
                .unwrap_or_else(PoisonError::into_inner);
        }
        turns.panicked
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
        turns.spans.clear();
        drop(turns);
        self.changed.notify_all();
    }
}

impl<'a> Run<'a> {
    /// Begins turn number `turn` (from 0) of a loop, for `item`.
    fn begin_turn(&mut self, each: &Each<'_>, item: &Item, turn: usize) -> R<()> {
        // Each turn is a chance to stop a long-running query.
        self.ctx().interrupt.check(each.at)?;
        crate::flwor::check(
            std::slice::from_ref(item),
            each.turn.item_ty.as_ref(),
            &each.turn.var,
            each.at,
        )?;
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
        items: &Input,
        each: &Each<'_>,
        taker: Taker<'_, 'a>,
    ) -> R<Flow> {
        let ctx = self.ctx();
        let cores = ctx.cores.map_or(1, std::num::NonZeroUsize::get);
        let mut ready = Ready::default();
        let mut scope = Place::enter_turns_here();
        let mut work = 0u64;
        // A loop that went on alone earlier in the run, for want of
        // gain, is not divided again.
        let mut alone = false;
        for turn in 0..items.len() {
            let rest = items.len() - turn;
            let from = ctx.cores_from.unwrap_or(REST);
            if cores > 1 && !alone && rest >= 2 && worth(from, work, turn, rest) {
                let permits = self.cx.q.permits();
                let helpers = permits.take((cores - 1).min(rest - 1));
                if helpers > 0 && self.cx.q.went_alone(each.turn) {
                    permits.give(helpers);
                    alone = true;
                } else if helpers > 0 {
                    let under = scope.place();
                    let part = (turn, from > 0);
                    return self.divided(items, part, each, taker, &under, &mut scope, helpers);
                }
            }
            let before = ctx.interrupt.checks();
            scope.turn(turn_number(turn));
            match items {
                Input::Held(items) => self.begin_turn(each, &items.as_slice()[turn], turn)?,
                Input::Late(items) => {
                    let item = ready.item(&**items, turn, turn + 1, each.at)?;
                    self.begin_turn(each, &item, turn)?;
                }
            }
            if taker(self, Out::Here(&mut scope))? == Flow::Stop {
                return Ok(Flow::Stop);
            }
            work += u64::from(ctx.interrupt.checks().wrapping_sub(before));
        }
        Ok(Flow::More)
    }

    /// [`Self::turns`] from turn `first` on, in runs that grow to take
    /// about [`RUN`] if `paced`, with `helpers` threads started for the
    /// loop, whose shares of the run are taken already.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn divided(
        &mut self,
        items: &Input,
        (first, paced): (usize, bool),
        each: &Each<'_>,
        taker: Taker<'_, 'a>,
        under: &Place,
        scope: &mut PlaceScope,
        helpers: usize,
    ) -> R<Flow> {
        let ctx = self.ctx();
        let permits = Arc::clone(self.cx.q.permits());
        let pool = Arc::clone(self.cx.q.helpers());
        let left = Left::inside(ctx.interrupt.part_of().cloned());
        let lp = Arc::new(Loop {
            turns: Mutex::new(Turns {
                front: 0,
                next: 0,
                at: first,
                run: 1,
                slots: VecDeque::new(),
                spans: VecDeque::new(),
                waiting: 0,
                over: false,
                helpers,
                working: helpers,
                panicked: false,
                kept: None,
                judged: if paced && !self.cx.q.gained(each.turn) {
                    Judged::from(Instant::now())
                } else {
                    Judged::Settled
                },
                found: None,
                alone: false,
            }),
            changed: Condvar::new(),
            total: items.len(),
            paced,
            left: Arc::clone(&left),
            permits: Arc::clone(&permits),
            made: AtomicU64::new(0),
        });
        // Other threads read the run's tables from now on, and take
        // the loop's items and the variables of this call in the form
        // that crosses threads: one sending, so that a sequence the
        // call holds in several variables is sent once.
        self.cx.q.open();
        let (seed, sent) = {
            let q = std::rc::Rc::clone(&self.cx.q);
            let mut sending = q.sending();
            let sent = match items {
                Input::Held(items) => SentInput::Held(items.to_sent_in(&mut sending)),
                Input::Late(items) => SentInput::Late(Arc::clone(items)),
            };
            let seed = self.cx.seed(
                self.frame_of_call(),
                &each.turn.reads,
                under.clone(),
                &mut sending,
            );
            (Arc::new(seed), sent)
        };
        let stack = crate::stack::size_to_go_on(seed.stack());
        let jobs = (0..helpers).map(|_| Job {
            seed: Arc::clone(&seed),
            lp: Arc::clone(&lp),
            items: sent.clone(),
            each: Held::of(each),
            // Each helper has a stop signal of its own, so that it
            // counts its own checks of it.
            interrupt: ctx.interrupt.for_part(Arc::clone(&left)),
        });
        if !pool.hire(jobs, stack) {
            // No evaluation is known to be in the run, so no thread
            // would be ended for it: the turns run here.
            permits.give(helpers);
            let mut turns = lp.lock();
            (turns.helpers, turns.working) = (0, 0);
        }
        let flow = {
            // Were this thread to panic, the helpers would go on with
            // turns no one takes.
            let _ended_if_unwound = EndIfUnwound(&lp);
            self.front(&lp, items, each, taker, scope)
        };
        // What was found for the loop holds for the rest of the run.
        let found = lp.lock().found;
        match found {
            Some(Found::Alone) => self.cx.q.goes_alone(each.turn),
            Some(Found::Gains) => self.cx.q.gains(each.turn),
            None => {}
        }
        lp.end(matches!(flow, Ok(Flow::More)));
        // A job no helper has taken is taken back. The helpers that took
        // one are waited for: a call around this loop made the trees its
        // turns made, whichever thread ran them.
        let untaken = pool.withdraw(&lp);
        permits.give(untaken);
        assert!(
            !lp.wait_for_helpers(untaken),
            "a thread that helped with a loop of the query panicked"
        );
        urdr_xdm::TreeId::made_for_here(lp.made.load(Ordering::Relaxed));
        flow
    }

    /// What the thread that came to a divided loop does: it hands on
    /// what the helpers' runs of turns gave, in the order of the turns,
    /// and runs in place the earliest run whenever no helper has taken
    /// it.
    fn front(
        &mut self,
        lp: &Loop,
        items: &Input,
        each: &Each<'_>,
        taker: Taker<'_, 'a>,
        scope: &mut PlaceScope,
    ) -> R<Flow> {
        let ctx = self.ctx();
        let mut ready = Ready::default();
        let mut turns = lp.lock();
        loop {
            if turns.over {
                // Only this thread ends the loop, but for a helper that
                // panicked: the panic is raised here when the helpers
                // have been waited for.
                return Err(DynamicError::stopped(StopReason::Cancelled, each.at));
            }
            let here = if turns.slots.is_empty() {
                if lp.take(&mut turns, Slot::Here).is_none() {
                    return Ok(Flow::More);
                }
                true
            } else if let Some(slot @ Slot::Kept) = turns.slots.front_mut() {
                *slot = Slot::Here;
                true
            } else {
                false
            };
            if here {
                let run = turns.front;
                // The run this thread comes to when every helper has
                // run one meanwhile is kept for it. Where the helpers
                // are further ahead than that already, the next run no
                // one has begun is, unless they are a whole window
                // ahead: then this thread is the one the loop waits
                // for, and it only hands on until it has caught up.
                let next = run + turns.helpers + 1;
                if turns.alone {
                    // No helper takes a run any more.
                    turns.kept = None;
                } else if next >= turns.next {
                    turns.kept = Some(next);
                } else if turns.next - turns.front < Loop::window(&turns) {
                    lp.keep(&mut turns);
                } else {
                    turns.kept = None;
                }
                let span = turns.spans.front().cloned().unwrap_or(0..0);
                let began = Instant::now();
                turns.judged.begins_here(began);
                drop(turns);
                let mut made = 0u64;
                for turn in span.clone() {
                    scope.turn(turn_number(turn));
                    match items {
                        Input::Held(items) => {
                            self.begin_turn(each, &items.as_slice()[turn], turn)?;
                        }
                        Input::Late(items) => {
                            let item = ready.item(&**items, turn, span.end, each.at)?;
                            self.begin_turn(each, &item, turn)?;
                        }
                    }
                    if taker(self, Out::Here(scope))? == Flow::Stop {
                        return Ok(Flow::Stop);
                    }
                    made = made.saturating_add(scope.counted());
                }
                let now = Instant::now();
                turns = lp.lock();
                let took = now.saturating_duration_since(began);
                lp.paced(&mut turns, span.len(), took);
                lp.handed(&mut turns, (span.len(), made), Some(took), now);
                turns.slots.pop_front();
                turns.spans.pop_front();
                turns.front += 1;
                lp.tell(turns);
                turns = lp.lock();
                continue;
            }
            let Some(slot) = turns.slots.front_mut() else {
                return Ok(Flow::More);
            };
            match std::mem::replace(slot, Slot::Taken) {
                Slot::Done { tape, out, made } => {
                    // Handing on is work of this thread, where the
                    // work of the threads is added up.
                    let began = turns.judged.measures().then(Instant::now);
                    drop(turns);
                    if scope.outside(|| self.replay(tape, taker))? == Flow::Stop {
                        return Ok(Flow::Stop);
                    }
                    if let Err(error) = out {
                        ctx.interrupt.raised_by_part(&error);
                        return Err(error);
                    }
                    turns = lp.lock();
                    if let Some(began) = began {
                        turns.judged.worked(began.elapsed());
                    }
                    turns.slots.pop_front();
                    let ran = turns.spans.pop_front().map_or(0, |span| span.len());
                    if turns.judged != Judged::Settled {
                        lp.handed(&mut turns, (ran, made), None, Instant::now());
                    }
                    turns.front += 1;
                    if turns.waiting > 0 {
                        lp.changed.notify_all();
                    }
                }
                Slot::Asking { tape, front } => {
                    let began = turns.judged.measures().then(Instant::now);
                    drop(turns);
                    if scope.outside(|| self.replay(tape, taker))? == Flow::Stop {
                        return Ok(Flow::Stop);
                    }
                    let handed_on = began.map(|began| began.elapsed());
                    if front {
                        // The turn is the one a single thread would be
                        // running only once this thread's own turn is,
                        // on the loops around this one.
                        self.cx.q.come_to_front(each.at)?;
                    }
                    turns = lp.lock();
                    if let Some(handed_on) = handed_on {
                        turns.judged.worked(handed_on);
                    }
                    if let Some(slot) = turns.slots.front_mut() {
                        *slot = Slot::Granted;
                    }
                    if turns.waiting > 0 {
                        lp.changed.notify_all();
                    }
                }
                waiting => {
                    *slot = waiting;
                    // A helper that ends its run takes the next before
                    // this thread has woken. So that this thread does
                    // not only wait for one run after another, a run is
                    // kept for it to run in place when it comes to it.
                    if !turns.alone && !turns.slots.iter().any(|slot| matches!(slot, Slot::Kept)) {
                        lp.keep(&mut turns);
                    }
                    turns = lp.wait(turns);
                    ctx.interrupt.look(each.at)?;
                }
            }
        }
    }

    /// Hands on what a turn that ran apart gave.
    fn replay(&mut self, tape: Vec<Entry>, taker: Taker<'_, 'a>) -> R<Flow> {
        let crossed = std::rc::Rc::clone(&self.cx.q.crossed);
        for entry in &tape {
            match entry {
                Entry::Item(item) => {
                    let item = item.to_local_in(&mut Reading::with(&crossed));
                    if taker(self, Out::Item(item))? == Flow::Stop {
                        return Ok(Flow::Stop);
                    }
                }
                Entry::Trace(label, value) => {
                    let value = value.to_local_in(&mut Reading::with(&crossed));
                    self.cx.q.trace(label, &value);
                }
                Entry::Updates(updates) => {
                    self.cx.q.pending.borrow_mut().merge(updates.to_local());
                }
            }
        }
        Ok(Flow::More)
    }
}

/// The number of turn `turn` (from 0) in the places of its trees. Zero is
/// left free.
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

/// What a helper is asked to do: the turns of one loop that no other
/// thread takes. Everything in it is in the form that crosses threads,
/// or shared by a count: the helper lives longer than the loop.
struct Job {
    /// What the thread that came to the loop was doing there.
    seed: Arc<Seed>,
    lp: Arc<Loop>,
    /// The loop's items.
    items: SentInput,
    each: Held,
    /// The helper's stop signal for this loop.
    interrupt: crate::Interrupt,
}

/// What a helper has to itself of the run it helps with, from the first
/// loop to the last: its state of the run, with what it has read of the
/// run's tables and what it has built, and the run's dynamic context as
/// a context of its own.
struct Own {
    shared: Shared,
    ctx: DynamicContext,
}

/// The threads that help with the divided loops of one run (decision
/// `values-per-thread`, step 4).
///
/// A helper is started when a loop needs one and none is free, and then
/// waits for the next loop: so it reads what the run shares into values
/// of its own once ([`Own`]), not for every loop, and a loop that is
/// divided does not start threads again. The helpers end when no
/// evaluation is in the run any more ([`Using`]): a run that has ended
/// and is kept has no threads waiting for it.
#[derive(Default)]
pub(crate) struct Helpers {
    hired: Mutex<Hired>,
    /// Told when a job waits for a helper, and when the helpers are to
    /// end.
    changed: Condvar,
}

#[derive(Default)]
struct Hired {
    /// How many evaluations are in the run ([`Using`]).
    users: usize,
    /// The jobs no helper has taken yet.
    jobs: VecDeque<Job>,
    /// Which helpers go on: one started under an earlier number ends
    /// when it has no job.
    round: u64,
    /// How many helpers of this round are not at a job: each takes one
    /// of `jobs` before another helper is started.
    free: usize,
    /// The stack each helper of this round has.
    stack: usize,
    /// The helpers started and not joined yet.
    threads: Vec<std::thread::JoinHandle<()>>,
}

/// An evaluation that is in a run: the thread that began the run, until
/// it lets go of its state of the run, or a call into a kept run, until
/// it returns. The run's helpers end when the last one is dropped.
pub(crate) struct Using(Arc<Helpers>);

impl Drop for Using {
    fn drop(&mut self) {
        self.0.leave();
    }
}

impl Helpers {
    fn lock(&self) -> MutexGuard<'_, Hired> {
        // Nothing is written halfway under the lock.
        self.hired.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An evaluation enters the run.
    pub(crate) fn enter(self: &Arc<Self>) -> Using {
        self.lock().users += 1;
        Using(Arc::clone(self))
    }

    /// An evaluation leaves the run. The last one ends the helpers and
    /// waits until they are gone: none of them is at a job then, since a
    /// job lasts no longer than the loop it is for.
    fn leave(&self) {
        let ended = {
            let mut hired = self.lock();
            hired.users = hired.users.saturating_sub(1);
            if hired.users > 0 {
                return;
            }
            hired.round += 1;
            hired.free = 0;
            std::mem::take(&mut hired.threads)
        };
        if ended.is_empty() {
            return;
        }
        self.changed.notify_all();
        for thread in ended {
            // A helper that panicked has said so to its loop.
            let _ = thread.join();
        }
    }

    /// Gives `jobs` to the helpers, each of whom needs a stack of
    /// `stack` bytes, and starts helpers for the jobs no free one will
    /// take. `false`, with no job given, when no evaluation is in the
    /// run.
    fn hire(self: &Arc<Self>, jobs: impl Iterator<Item = Job>, stack: usize) -> bool {
        let mut hired = self.lock();
        if hired.users == 0 {
            return false;
        }
        if stack > hired.stack {
            // A helper goes on with the calls of the thread it helps as
            // if they were nested on its own stack
            // ([`crate::stack::go_on`]), so it needs as much stack as
            // that thread has. The helpers there are have less: they
            // end, and new ones are started.
            hired.round += 1;
            hired.free = 0;
            hired.stack = stack;
        }
        hired.jobs.extend(jobs);
        while hired.free < hired.jobs.len() {
            let (helpers, round) = (Arc::clone(self), hired.round);
            let started = std::thread::Builder::new()
                .name("urdr-turns".into())
                .stack_size(hired.stack)
                .spawn(move || helpers.work(round));
            // A thread that cannot be started is done without: its job
            // waits for a helper that becomes free, or is taken back
            // when the loop ends.
            let Ok(thread) = started else {
                break;
            };
            hired.threads.push(thread);
            hired.free += 1;
        }
        drop(hired);
        self.changed.notify_all();
        true
    }

    /// How many helpers were started and are not known to be gone, and
    /// how many evaluations are in the run.
    #[cfg(test)]
    pub(crate) fn started_and_users(&self) -> (usize, usize) {
        let hired = self.lock();
        (hired.threads.len(), hired.users)
    }

    /// Takes back the jobs of the loop `lp` that no helper has taken,
    /// and says how many there were.
    fn withdraw(&self, lp: &Arc<Loop>) -> usize {
        let mut hired = self.lock();
        let before = hired.jobs.len();
        hired.jobs.retain(|job| !Arc::ptr_eq(&job.lp, lp));
        before - hired.jobs.len()
    }

    /// The next job for a helper of round `round`, which waits for one;
    /// `None` when the helper is to end.
    fn next(&self, round: u64) -> Option<Job> {
        let mut hired = self.lock();
        loop {
            if hired.round != round {
                return None;
            }
            if let Some(job) = hired.jobs.pop_front() {
                hired.free = hired.free.saturating_sub(1);
                return Some(job);
            }
            hired = self
                .changed
                .wait(hired)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// What a helper does from when it is started: one job after
    /// another, with one state of the run for all of them.
    fn work(&self, round: u64) {
        let mut own: Option<Own> = None;
        while let Some(job) = self.next(round) {
            let _working = Working {
                helpers: self,
                round,
                lp: &job.lp,
            };
            if own.is_none() {
                own = job.seed.begin().map(|(shared, ctx)| Own { shared, ctx });
            }
            if let Some(own) = &mut own {
                help(own, &job);
            }
        }
    }
}

/// A helper at a job, from when it took the job until it has ended its
/// work for the job's loop.
struct Working<'j> {
    helpers: &'j Helpers,
    round: u64,
    lp: &'j Loop,
}

impl Drop for Working<'_> {
    fn drop(&mut self) {
        // A helper that panics is gone, and the thread that came to the
        // loop must not wait for its turns for ever.
        let panicked = std::thread::panicking();
        if panicked {
            self.lp.end(false);
        } else {
            // Free for the next loop before the thread that came to
            // this one goes on to it.
            let mut hired = self.helpers.lock();
            if hired.round == self.round {
                hired.free += 1;
            }
        }
        self.lp.permits.give(1);
        let mut turns = self.lp.lock();
        turns.working = turns.working.saturating_sub(1);
        turns.panicked |= panicked;
        drop(turns);
        self.lp.changed.notify_all();
    }
}

/// What a helper does for one loop: turn after turn of the loop, apart,
/// until no turn is left for it.
fn help(own: &mut Own, job: &Job) {
    let Job {
        seed,
        lp,
        items,
        each,
        interrupt,
    } = job;
    crate::stack::go_on(seed.stack());
    own.ctx.interrupt = interrupt.clone();
    let (shared, ctx) = (&own.shared, &own.ctx);
    let each = each.each();
    // What the thread that came to the loop sent, as values of this
    // thread: the variables of the call that the turns read, and each
    // turn's item when the turn is taken. A long sequence this thread has read for an earlier
    // loop is the one it has ([`urdr_xdm::Crossed`]).
    let crossed = std::rc::Rc::clone(&shared.crossed);
    let mut reading = Reading::with(&crossed);
    let Some((cx, frame)) = seed.grow(shared, ctx, &mut reading) else {
        return;
    };
    drop(reading);
    let made = urdr_xdm::TreeId::made_here();
    let apart = std::rc::Rc::clone(cx.q.apart());
    let mut run = Run::new(cx, frame);
    let mut scope = Place::enter_turns(seed.under());
    let mut ready = Ready::default();
    while let Some((taken, span)) = lp.claim() {
        *apart.turn.borrow_mut() = Some((Arc::clone(lp), taken));
        // The turns of the run, one after another on one tape, up to
        // the first that fails: the front hands the tape on and raises
        // that error where one thread would.
        let mut out = Ok(());
        let (began, mut ran): (_, Ran) = (Instant::now(), (0, 0));
        apart.waited.set(Duration::ZERO);
        for turn in span.clone() {
            // A turn is behind until it has come to the front itself.
            apart.at_front.set(false);
            scope.turn(turn_number(turn));
            let item = match items {
                SentInput::Held(items) => {
                    Ok(items.as_slice()[turn].to_local_in(&mut Reading::with(&crossed)))
                }
                SentInput::Late(items) => ready.item(&**items, turn, span.end, each.at),
            };
            let begun = item.and_then(|item| run.begin_turn(&each, &item, turn));
            out = begun.and_then(|()| {
                run.push(&each.turn.body, &mut |run, item| {
                    run.cx.q.apart().give(item, run.cx.q.ctx, each.at)
                })
                .map(|_| ())
            });
            let updates = std::mem::take(&mut *run.cx.q.pending.borrow_mut());
            if !updates.is_empty() {
                apart
                    .tape
                    .borrow_mut()
                    .push(Entry::Updates(updates.to_sent()));
            }
            if out.is_err() {
                break;
            }
            ran = (ran.0 + 1, ran.1.saturating_add(scope.counted()));
        }
        let took = began.elapsed();
        let tape = std::mem::take(&mut *apart.tape.borrow_mut());
        *apart.turn.borrow_mut() = None;
        lp.done(taken, tape, out, ran, (took, apart.waited.get()));
    }
    lp.made.fetch_add(
        urdr_xdm::TreeId::made_here().wrapping_sub(made),
        Ordering::Relaxed,
    );
}

/// Ends a loop when the thread that came to it panics.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A run of `cores` threads may start one fewer: the thread that
    /// began it is one of them. What it gives back it can take again,
    /// and no more.
    #[test]
    fn a_run_starts_one_thread_fewer_than_its_number() {
        let run = |cores| Permits::new(std::num::NonZeroUsize::new(cores), None);
        assert_eq!(run(4).take(10), 3);
        assert_eq!(run(2).take(10), 1);
        assert_eq!(run(1).take(10), 0);
        assert_eq!(Permits::new(None, None).take(10), 0);
        let three = run(3);
        assert_eq!(three.take(1), 1);
        assert_eq!(three.take(5), 1);
        assert_eq!(three.take(5), 0);
        three.give(2);
        assert_eq!(three.take(5), 2);
    }

    /// A loop of `total` turns that is divided from turn `first` on, in
    /// runs of `run` turns now.
    fn divided(first: usize, total: usize, run: usize, paced: bool, helpers: usize) -> Loop {
        Loop {
            turns: Mutex::new(Turns {
                front: 0,
                next: 0,
                at: first,
                run,
                slots: VecDeque::new(),
                spans: VecDeque::new(),
                waiting: 0,
                over: false,
                helpers,
                working: 0,
                panicked: false,
                kept: None,
                judged: Judged::Settled,
                found: None,
                alone: false,
            }),
            changed: Condvar::new(),
            total,
            paced,
            left: Left::inside(None),
            permits: Arc::new(Permits::new(std::num::NonZeroUsize::new(helpers + 1), None)),
            made: AtomicU64::new(0),
        }
    }

    /// The runs get as many turns as would have taken the time a run
    /// is to take, by what the runs that ended took: no more than twice
    /// and no less than half as many as before.
    #[test]
    fn the_runs_follow_the_time_of_the_runs_before() {
        let lp = divided(1, 1_000_000, 1, true, 1);
        let run = |lp: &Loop| lp.lock().run;
        let each = |micros: u64, ran: usize| Duration::from_micros(micros * ran as u64);
        // Turns of twenty microseconds: a hundred of them make a run.
        assert_eq!(RUN, Duration::from_millis(2));
        for expected in [2, 4, 8, 16, 32, 64, 100, 100] {
            let ran = run(&lp);
            lp.paced(&mut lp.lock(), ran, each(20, ran));
            assert_eq!(run(&lp), expected);
        }
        // The turns become ten times as long.
        for expected in [50, 25, 12, 10, 10] {
            let ran = run(&lp);
            lp.paced(&mut lp.lock(), ran, each(200, ran));
            assert_eq!(run(&lp), expected);
        }
        // A run that was cut short says the same of its turns.
        lp.paced(&mut lp.lock(), 3, each(200, 3));
        assert_eq!(run(&lp), 10);
        // Turns longer than a run is to be are taken one by one, and a
        // run that ran no turn says nothing.
        for ran in [10, 5, 2, 1] {
            lp.paced(&mut lp.lock(), ran, Duration::from_secs(1));
        }
        assert_eq!(run(&lp), 1);
        lp.paced(&mut lp.lock(), 0, Duration::ZERO);
        assert_eq!(run(&lp), 1);
        // A loop whose division was asked for whatever its turns do
        // keeps its runs of one turn.
        let asked = divided(0, 100, 1, false, 1);
        asked.paced(&mut asked.lock(), 1, Duration::from_nanos(1));
        assert_eq!(run(&asked), 1);
    }

    /// The turns of the runs are the turns of the loop from the first
    /// that is divided, each once, and no run is so long that the
    /// threads would not each get several of what is left.
    #[test]
    fn the_runs_cover_the_turns_once() {
        let lp = divided(7, 103, 10, false, 3);
        let mut spans = Vec::new();
        while let Some((run, span)) = lp.take(&mut lp.lock(), Slot::Running) {
            assert_eq!(run, spans.len());
            spans.push(span);
        }
        // Ninety-six turns for four threads: runs of six at first, and
        // of one turn at the end.
        assert_eq!(spans[0], 7..13);
        assert_eq!(spans[1], 13..18);
        assert_eq!(spans.last(), Some(&(102..103)));
        let turns: Vec<usize> = spans.iter().cloned().flatten().collect();
        assert_eq!(turns, (7..103).collect::<Vec<_>>());
        assert!(lp.take(&mut lp.lock(), Slot::Running).is_none());
        // With many turns left a run has the turns it is to have.
        let long = divided(0, 100_000, 10, false, 3);
        assert_eq!(long.take(&mut long.lock(), Slot::Running), Some((0, 0..10)));
        assert_eq!(
            long.take(&mut long.lock(), Slot::Running),
            Some((1, 10..20))
        );
        // Sixty-four turns may be begun and not handed on, and no fewer
        // runs than two for each thread.
        assert_eq!(Loop::window(&long.lock()), 8);
        long.lock().run = 4;
        assert_eq!(Loop::window(&long.lock()), 16);
        long.lock().helpers = 0;
        long.lock().run = 100;
        assert_eq!(Loop::window(&long.lock()), 2);
    }

    /// A front that would wait for a helper's run keeps the next run:
    /// the helper that ends its run does not take that one, so the
    /// front has a run of its own to compute when it has woken.
    #[test]
    fn the_front_keeps_a_run_where_it_would_wait() {
        let lp = divided(0, 6, 1, false, 1);
        let claim = |lp: &Loop| lp.claim().map(|(run, _)| run);
        // The helper is first at the loop, and the front comes to a run
        // that still runs.
        assert_eq!(lp.claim(), Some((0, 0..1)));
        lp.keep(&mut lp.lock());
        // The helper ends its run and takes the next but one.
        lp.done(
            0,
            Vec::new(),
            Ok(()),
            (1, 0),
            (Duration::ZERO, Duration::ZERO),
        );
        assert_eq!(lp.claim(), Some((2, 2..3)));
        {
            let turns = lp.lock();
            assert!(matches!(turns.slots[0], Slot::Done { .. }));
            assert!(matches!(turns.slots[1], Slot::Kept));
            assert!(matches!(turns.slots[2], Slot::Running));
            assert_eq!(turns.spans[1], 1..2);
            assert_eq!(turns.next, 3);
        }
        // A run named ahead of the helpers is passed over the same way.
        lp.lock().kept = Some(3);
        assert_eq!(claim(&lp), Some(4));
        assert!(matches!(lp.lock().slots[3], Slot::Kept));
        // After the last run nothing is kept, and nothing is left to
        // take.
        assert_eq!(claim(&lp), Some(5));
        lp.keep(&mut lp.lock());
        assert_eq!(lp.lock().slots.len(), 6);
        assert_eq!(claim(&lp), None);
    }

    /// A divided loop is timed, then tried on one thread, and goes on
    /// alone only if it was no faster divided before the trial and
    /// after it.
    #[test]
    fn a_divided_loop_is_tried_on_one_thread() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let at = |millis: u64| start + ms(millis);
        assert_eq!((WARMED, MEASURED), (ms(4), ms(32)));
        assert_eq!((TRIED, TRIED_TURNS, TRIED_MOST), (ms(2), 8, ms(12)));
        // Two threads, and turns that make nothing. Nothing is measured
        // while the threads warm up.
        let tried = |trial: &[(usize, u64, u64)]| {
            let mut judged = Judged::from(start);
            assert_eq!(judged.handed((10, 0), None, at(2), 2), None);
            assert!(matches!(judged, Judged::Warming { .. }));
            assert_eq!(judged.handed((10, 0), None, at(4), 2), None);
            // Both threads work all the time.
            assert!(judged.measures());
            judged.worked(ms(64));
            // Thirty-two milliseconds and sixty-four turns at least.
            assert_eq!(judged.handed((200, 0), None, at(20), 2), None);
            assert!(!judged.holds_back());
            assert_eq!(judged.handed((200, 0), None, at(36), 2), None);
            // The trial: 400 turns in 32 ms are to be beaten, 25 in
            // two. What the helpers still hand on does not count.
            assert!(judged.holds_back());
            assert_eq!(judged.handed((50, 0), None, at(36), 2), None);
            // The trial is timed from its first run in place, however
            // long the helpers' last runs took to hand on.
            assert!(!judged.tried_too_long(at(1000)));
            judged.begins_here(at(36));
            judged.begins_here(at(37));
            assert!(!judged.tried_too_long(at(47)));
            assert!(judged.tried_too_long(at(48)));
            for (ran, took, now) in trial {
                if let Some(found) = judged.handed((*ran, 0), Some(ms(*took)), at(*now), 2) {
                    assert_eq!(judged, Judged::Settled);
                    return Ok(found);
                }
            }
            Err(judged)
        };
        // One thread ran 20 turns in 2 ms.
        assert_eq!(tried(&[(10, 1, 37), (10, 1, 38)]), Ok(Found::Gains));
        // Turns too long for a trial: it is given up.
        assert_eq!(tried(&[(1, 5, 41), (1, 8, 49)]), Ok(Found::Gains));
        // One thread ran 27 turns in 2 ms, a little more than the two,
        // or 40. The helpers go on, and the loop is measured once more.
        let again = |alone: usize, turns: usize| {
            let trial = [(alone / 2, 1, 37), (alone - alone / 2, 1, 38)];
            let mut judged = tried(&trial).expect_err("measured once more");
            assert!(!judged.holds_back());
            assert_eq!(judged.handed((30, 0), None, at(40), 2), None);
            assert_eq!(judged.handed((30, 0), None, at(42), 2), None);
            judged.worked(ms(64));
            assert_eq!(judged.handed((turns / 2, 0), None, at(58), 2), None);
            judged.handed((turns / 2, 0), None, at(74), 2)
        };
        // 432 turns in 32 ms are as many as one thread ran: no faster.
        assert_eq!(again(27, 432), Some(Found::Alone));
        assert_eq!(again(27, 300), Some(Found::Alone));
        assert_eq!(again(40, 640), Some(Found::Alone));
        // The turns had only become shorter along the loop, or the
        // threads had each built in the first stretch what one thread
        // builds once.
        assert_eq!(again(27, 480), Some(Found::Gains));
        assert_eq!(again(40, 700), Some(Found::Gains));
    }

    /// A loop whose threads work one at a time goes on alone without a
    /// trial: what its helpers ran less what they waited, what the
    /// thread that came to the loop ran in place and its handing on
    /// come to less than five quarters of the stretch.
    #[test]
    fn a_loop_whose_threads_work_one_at_a_time_goes_on_alone() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let at = |millis: u64| start + ms(millis);
        assert!(one_at_a_time(ms(39), ms(32)));
        assert!(!one_at_a_time(ms(40), ms(32)));
        assert!(one_at_a_time(Duration::ZERO, ms(1)));
        let measured = |helpers: u64, in_place: u64| {
            let mut judged = Judged::from(start);
            // Not added up before the pace is measured, nor after.
            judged.worked(ms(1000));
            assert_eq!(judged.handed((10, 0), None, at(4), 4), None);
            assert!(judged.measures());
            judged.worked(ms(helpers));
            assert_eq!(judged.handed((100, 0), Some(ms(in_place)), at(20), 4), None);
            let found = judged.handed((100, 0), None, at(36), 4);
            assert!(!judged.measures());
            (found, judged)
        };
        // Four threads, 32 ms: the helpers worked for 30 ms between
        // them, each waiting for the front most of the time, and the
        // thread that came to the loop ran 8 ms of turns in place.
        assert_eq!(measured(30, 8), (Some(Found::Alone), Judged::Settled));
        assert_eq!(measured(0, 0), (Some(Found::Alone), Judged::Settled));
        // Threads that work at the same time are tried on one thread.
        let (found, judged) = measured(32, 8);
        assert_eq!(found, None);
        assert!(judged.holds_back());
        let (found, judged) = measured(90, 30);
        assert_eq!(found, None);
        assert!(judged.holds_back());
    }

    /// Few long turns are not slow for being few: a pace is also what
    /// the turns made, and a stretch is no faster than another only if
    /// it is neither by its turns nor by what they made.
    #[test]
    fn a_pace_is_turns_and_what_they_made() {
        let ms = Duration::from_millis;
        let pace = |turns, made, time| Pace::default().and((turns, made), ms(time));
        // Ten long turns that made 5,000 nodes in 32 ms, against eight
        // short ones that made 100 in 2 ms.
        let (divided, alone) = (pace(10, 5000, 32), pace(8, 100, 2));
        assert!(!divided.no_faster_than(alone));
        assert!(alone.no_faster_than(pace(160, 1600, 32)));
        // By both: 100 turns and 1,000 nodes in 32 ms against 8 and 80
        // in 2 ms.
        assert!(pace(100, 1000, 32).no_faster_than(alone));
        assert!(pace(128, 1600, 32).no_faster_than(alone));
        assert!(!pace(128, 1700, 32).no_faster_than(alone));
        // Turns that make nothing are held against each other as turns.
        assert!(pace(100, 0, 32).no_faster_than(pace(8, 0, 2)));
        assert!(pace(100, 0, 32).no_faster_than(alone));
        assert!(!pace(200, 0, 32).no_faster_than(alone));
    }

    /// A loop that was found no faster goes on alone: it gives its
    /// helpers no more runs and keeps none for the front. During the
    /// trial the helpers are held back, but not for longer than a trial
    /// may take.
    #[test]
    fn a_loop_that_is_no_faster_goes_on_alone() {
        let lp = divided(0, 1000, 1, true, 1);
        assert_eq!(lp.claim(), Some((0, 0..1)));
        lp.lock().kept = Some(3);
        lp.found(&mut lp.lock(), Found::Alone);
        assert_eq!(lp.lock().kept, None);
        assert_eq!(lp.claim(), None);
        // The thread that came to the loop still takes the runs.
        assert_eq!(lp.take(&mut lp.lock(), Slot::Here), Some((1, 1..2)));
        assert_eq!(lp.lock().found, Some(Found::Alone));
        // A trial that began longer ago than a trial may take.
        let lp = divided(0, 1000, 1, true, 1);
        let pace = Pace::default();
        let Some(began) = Instant::now().checked_sub(2 * TRIED_MOST) else {
            return;
        };
        lp.lock().judged = Judged::Alone {
            began: Some(began),
            ran: pace,
            divided: pace,
        };
        assert_eq!(lp.claim(), Some((0, 0..1)));
        assert_eq!(lp.lock().judged, Judged::Settled);
        assert_eq!(lp.lock().found, Some(Found::Gains));
    }
}
