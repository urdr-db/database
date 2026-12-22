//! The operators.
//!
//! Every operator is evaluated against a [`Cx`]: the query-wide state, the
//! focus (context item and position) and the local variables in scope.
//! Local variables live in an immutable linked list ([`Env`]); binding one
//! makes a new list that shares the old one, so a FLWOR tuple, a
//! quantifier's iteration or a closure can keep its bindings cheaply.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use std::iter;
use std::rc::Rc;
use std::sync::Arc;
use urdr_collation::Collation;

use urdr_xdm::{
    AtomicType, AtomicValue, Crossed, Item, NodeHandle, NodeKind, Payload, QName, Reading, Sending,
    SentItem, SentNode, SentSequence, Sequence, TreeId,
};
use urdr_xq_functions::ops;
use urdr_xq_plan::{
    Axis, Catch, Comparison, ContextItemDecl, ItemTest, NamedCases, NodeOrder, NodeTest, Op,
    OpKind, SeqType, SetOp, Span, StaticScope, TypeCase, VarName, VarSource,
};
use urdr_xq_update::PendingUpdates;
use urdr_xsd_types::NoPrefixes;

use crate::held::Held;
use crate::{
    DynamicContext, DynamicError, ERR_NAMESPACE, Items, LateItems, Reservation, axis, item_size,
};

pub(crate) type R<T> = Result<T, DynamicError>;

/// Collects `items`, counting each against the query's memory limit. The
/// items stay counted while the returned reservation lives.
pub(crate) fn collect(
    mut items: Items<'_>,
    ctx: &DynamicContext,
    span: Span,
) -> R<(Vec<Item>, Reservation)> {
    let mut held = reservation(&mut items, ctx, span)?;
    let mut out = Vec::new();
    for item in items {
        let item = item?;
        held.grow(item_size(&item), span)?;
        out.push(item);
    }
    Ok((out, held))
}

/// A reservation to count the items of `items` in, for an expression at
/// `span`. A stream is often made by running part of its expression at
/// once: a call runs before what it returned is handed on. If that
/// stopped the query (the memory limit, the time limit, a cancellation),
/// the stream begins with the error that says where, and that error is
/// the one to raise, not one at `span`.
#[inline]
fn reservation(items: &mut Items<'_>, ctx: &DynamicContext, span: Span) -> R<Reservation> {
    match ctx.interrupt.reserve(0, span) {
        Ok(held) => Ok(held),
        Err(stopped) => Err(first_stop(items, stopped)),
    }
}

/// The error to raise when the query was `stopped` before `items` were
/// collected: the one `items` begins with if it is the same stop.
#[cold]
#[inline(never)]
fn first_stop(items: &mut Items<'_>, stopped: DynamicError) -> DynamicError {
    match items.next() {
        Some(Err(first)) if first.namespace == stopped.namespace && first.code == stopped.code => {
            first
        }
        _ => stopped,
    }
}

/// Hands out collected items, keeping them counted until it is dropped.
pub(crate) fn held<'a>(
    items: impl Iterator<Item = Item> + 'a,
    reservation: Reservation,
) -> Items<'a> {
    Box::new(items.map(move |i| {
        let _ = &reservation;
        Ok(i)
    }))
}

/// State shared by every operator of one query run, as one program of
/// the run sees it.
/// A call of a `memo` function: its program, its index there, and the
/// items of each argument in one list, with [`MemoItem::End`] after
/// each argument.
pub(crate) type MemoKey = (usize, usize, Vec<MemoItem>);

/// An item of a `memo` function's argument: a node by identity, or an
/// atomic value by its type and value (`op:same-key`), so that
/// `1` and `1.0` stay apart.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) enum MemoItem<N = NodeHandle> {
    /// The end of one argument's items.
    End,
    Node(N),
    Atomic(
        urdr_xdm::AtomicType,
        Option<urdr_xdm::SchemaTypeId>,
        urdr_xdm::MapKey,
    ),
}

/// A [`MemoKey`] in the run's table, which every thread reads: its
/// nodes in the form that crosses threads.
type SentMemoKey = (usize, usize, Vec<MemoItem<SentNode>>);

/// Marks that every thread of a run sets and reads without a lock: a
/// bit for each thing marked, by a hash that is the same on every
/// thread. Two things may share a bit, so a mark says "perhaps", and no
/// mark says "no". Nothing is kept for the marks until the first is set:
/// a run on one thread sets none.
///
/// The run has them for the calls of `memo` functions that may have a
/// result in its table ([`Wide::memos`]): a thread that has no result
/// of its own for a call looks here before it takes the table's lock,
/// so the calls whose results the threads keep to themselves
/// ([`Shared::keep_memo`]) cost no lock and no key in the form that
/// crosses threads. And for the loops that went on alone when they
/// were divided, and for those that were found to gain
/// ([`Shared::goes_alone`], [`Shared::gains`]).
#[derive(Default)]
pub(crate) struct Marks(std::sync::OnceLock<Box<[std::sync::atomic::AtomicU64]>>);

impl Marks {
    const WORDS: usize = 1024;

    fn place<K: std::hash::Hash + ?Sized>(key: &K) -> (usize, u64) {
        use std::hash::Hasher;
        // The same for equal keys on every thread: a node's hash is
        // its tree's number and its key there.
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut hasher);
        let hash = hasher.finish();
        let word = usize::try_from(hash >> 6).unwrap_or(usize::MAX) % Self::WORDS;
        (word, 1 << (hash & 63))
    }

    fn set<K: std::hash::Hash + ?Sized>(&self, key: &K) {
        let (word, bit) = Self::place(key);
        let words = self
            .0
            .get_or_init(|| (0..Self::WORDS).map(|_| Default::default()).collect());
        if let Some(word) = words.get(word) {
            word.fetch_or(bit, std::sync::atomic::Ordering::Release);
        }
    }

    fn has<K: std::hash::Hash + ?Sized>(&self, key: &K) -> bool {
        let Some(words) = self.0.get() else {
            return false;
        };
        let (word, bit) = Self::place(key);
        words
            .get(word)
            .is_some_and(|word| word.load(std::sync::atomic::Ordering::Acquire) & bit != 0)
    }
}

/// The calls of `memo` functions the threads of a run are computing
/// right now. Threads that come to the same call at the same time would
/// each compute it, and the calls every turn of a loop makes are the
/// ones they come to together: the table of a key over a document, the
/// places of the nodes an `xsl:number` counts. One thread computes such
/// a table once; four computed it four times, each as long as the one.
///
/// So a thread *claims* a call before it computes it, and a thread that
/// finds the call claimed waits for the result
/// ([`Shared::claim_memo`]). A claim is the call's hash in a place of
/// its own: taking and giving one costs two writes there and no lock,
/// and only for a call whose result the thread does not have, which
/// costs it a computation anyway. Two calls may come to the same place;
/// the second is then not claimed, and may be computed twice as before.
/// Nothing is kept for the claims until the first is taken: a run on
/// one thread takes none.
///
/// A claim says who computes, never what the result is: a thread that
/// waited takes the result from the run's table as any thread does, and
/// computes the call itself when none came (the thread that had the
/// claim keeps a small result to itself, or failed, or gave the claim
/// up because it had to wait itself, [`Shared::release_claims`]).
#[derive(Default)]
pub(crate) struct Claims {
    /// The hash of the call claimed in each place, zero for none.
    places: std::sync::OnceLock<Box<[std::sync::atomic::AtomicU64]>>,
    /// How many threads sleep until a claim is given up.
    sleeping: std::sync::atomic::AtomicUsize,
    lock: std::sync::Mutex<()>,
    given_up: std::sync::Condvar,
}

impl Claims {
    const PLACES: usize = 256;
    /// How often a thread that finds a call claimed looks again before
    /// it sleeps: a small result is there, or kept by its thread, within
    /// microseconds, sooner than a sleeping thread is woken.
    const LOOKS: u32 = 400;
    /// How long a sleeping thread sleeps before it looks at the stop
    /// signal of its query, and how many times at most: after that it
    /// computes the call itself. Nothing should come to that (a thread
    /// that must wait gives its claims up first), but a query never
    /// hangs on a claim.
    const NAP: std::time::Duration = std::time::Duration::from_millis(20);
    const NAPS: u32 = 250;
    /// How many times a thread waits for the same call: when the claim
    /// was given up with no result in the run's table, another thread
    /// that waited may have taken it.
    const ROUNDS: u32 = 3;

    /// The place of the call `key` and what is written there for it:
    /// the same on every thread, and never zero.
    fn place(key: &MemoKey) -> (usize, u64) {
        use std::hash::Hash;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut hasher);
        let hash = hasher.finish();
        let place = usize::try_from(hash >> 8).unwrap_or(usize::MAX) % Self::PLACES;
        (place, hash | 1)
    }

    /// Gives up the claim `tag` in `place`, if it is still there, and
    /// wakes the threads that sleep until one is given up.
    fn give_up(&self, place: usize, tag: u64) {
        use std::sync::atomic::Ordering::SeqCst;
        if let Some(at) = self.places.get().and_then(|places| places.get(place)) {
            let _ = at.compare_exchange(tag, 0, SeqCst, SeqCst);
        }
        if self.sleeping.load(SeqCst) > 0 {
            // Under the lock: a thread that has seen the claim and not
            // yet slept sleeps before this is told.
            drop(self.lock.lock());
            self.given_up.notify_all();
        }
    }

    /// Waits until the claim `tag` is no longer in `at`, or long enough:
    /// `false` if it is still there.
    ///
    /// # Errors
    /// The stop error of the query.
    fn wait(
        &self,
        at: &std::sync::atomic::AtomicU64,
        tag: u64,
        interrupt: &crate::Interrupt,
        span: Span,
    ) -> R<bool> {
        use std::sync::atomic::Ordering::{Relaxed, SeqCst};
        for _ in 0..Self::LOOKS {
            if at.load(Relaxed) != tag {
                return Ok(true);
            }
            std::hint::spin_loop();
        }
        let mut lock = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.sleeping.fetch_add(1, SeqCst);
        let mut out = Ok(false);
        for _ in 0..Self::NAPS {
            if at.load(SeqCst) != tag {
                out = Ok(true);
                break;
            }
            lock = self
                .given_up
                .wait_timeout(lock, Self::NAP)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
            if let Err(stopped) = interrupt.look(span) {
                out = Err(stopped);
                break;
            }
        }
        self.sleeping.fetch_sub(1, SeqCst);
        out
    }
}

/// What a thread found when it came to a call of a `memo` function it
/// has no result for ([`Shared::claim_memo`]).
pub(crate) enum Claimed {
    /// Another thread computed the call meanwhile: this is its result.
    Found(Sequence),
    /// The call is this thread's to compute, until this is dropped.
    Mine(Claim),
    /// The thread computes the call without a claim: no other thread
    /// reads the run's tables, or the call's place is taken.
    Free,
}

/// A thread's claim to a call of a `memo` function, given up when this
/// is dropped: after the result is kept, or when the computation failed.
pub(crate) struct Claim {
    wide: Arc<Wide>,
    held: Rc<RefCell<Vec<(usize, u64)>>>,
    place: usize,
    tag: u64,
}

impl Drop for Claim {
    fn drop(&mut self) {
        // Not there when the thread gave its claims up meanwhile
        // ([`Shared::release_claims`]): another thread may have the
        // claim now.
        let at = {
            let mut held = self.held.borrow_mut();
            let at = held.iter().rposition(|c| *c == (self.place, self.tag));
            if let Some(at) = at {
                held.swap_remove(at);
            }
            at
        };
        if at.is_some() {
            self.wide.claims.give_up(self.place, self.tag);
        }
    }
}

fn sent_memo_key(key: &MemoKey) -> SentMemoKey {
    let items = key.2.iter().map(|item| match item {
        MemoItem::End => MemoItem::End,
        MemoItem::Node(n) => MemoItem::Node(n.to_sent()),
        MemoItem::Atomic(ty, schema, value) => MemoItem::Atomic(*ty, *schema, value.clone()),
    });
    (key.0, key.1, items.collect())
}

pub(crate) struct Query<'a> {
    pub(crate) ctx: &'a DynamicContext,
    /// Values of global variables this thread has read so far, as they
    /// are in `known`. A read finds the value here without a lock.
    globals: Rc<RefCell<HashMap<VarName, Sequence>>>,
    /// Values of global variables computed so far, for every thread of
    /// the run: each is evaluated once, so a constructed node keeps its
    /// identity. Filled once the run is open ([`Wide::open`]).
    known: Arc<Held<HashMap<VarName, SentSequence>>>,
    /// Filters this program answers from indexes of their input
    /// ([`crate::keyed`]).
    pub(crate) keyed: Rc<RefCell<crate::keyed::KeyedCache>>,
    /// The functions the program declares.
    pub(crate) functions: Arc<[urdr_xq_plan::UserFunction]>,
    /// What those functions do ([`urdr_xq_plan::FunctionFacts`]), worked
    /// out when a thread first asks and then the same for every thread:
    /// finding out reads every function of the program.
    pub(crate) facts: Arc<std::sync::OnceLock<urdr_xq_plan::FunctionFacts>>,
    /// The main module's namespaces and decimal formats.
    pub(crate) scope: Arc<StaticScope>,
    /// The static base URI.
    pub(crate) base_uri: Option<Arc<str>>,
    /// The default collation (`declare default collation`).
    pub(crate) collation: Collation,
    /// Collations the host defines, as `(uri, known)`.
    collations: Collations,
    /// The initial context item, as this thread has it: the caller's,
    /// or the one the program declares. `None` until the program has
    /// set it, or this thread has read it from the run's.
    context_item: Rc<RefCell<Option<Option<Item>>>>,
    /// [`Program::context_item`].
    run_context_item: Arc<Held<Option<Option<SentItem>>>>,
    /// Global variables whose values are being computed, to find one
    /// that depends on itself through a function call (`XQDY0054`).
    evaluating: Rc<RefCell<Vec<VarName>>>,
    /// Which program of the run this is: 0 for the query itself, then one
    /// for each module `fn:load-xquery-module` loads. Function items keep
    /// the number, since a function index means something only within its
    /// own program.
    pub(crate) program: usize,
    /// What the program was started with.
    given: Rc<Given>,
    /// For an expression `xpath:evaluate` compiled: what
    /// `fn:function-lookup` asks when it finds no function itself (the
    /// `function-lookup` option of the latest call).
    pub(crate) lookup: Rc<RefCell<Option<Item>>>,
    /// What every program of the run shares.
    shared: Shared,
}

impl std::ops::Deref for Query<'_> {
    type Target = Shared;

    fn deref(&self) -> &Shared {
        &self.shared
    }
}

/// What every thread of one run shares: the tables that a value put in
/// by one part of the query must be found in by every other part. Each
/// is behind a lock ([`Held`]), and none is on a path a query takes for
/// every item: what is read that often is in [`Shared`], which one thread
/// has to itself.
pub(crate) struct Wide {
    /// Whether another thread than the one that began the run may read
    /// these tables: from when the first loop of the run is divided
    /// ([`crate::division`]), or the run has ended and is kept
    /// ([`Kept`]).
    ///
    /// What a table holds is in the form that crosses threads
    /// (decision `values-per-thread`), and making that form of a value
    /// reads all of it. So until the run is open the thread that began
    /// it keeps the values of its variables, the results of its `memo`
    /// functions and what its programs were started with to itself
    /// ([`Shared`], [`Local`]), and a run that one thread works on from
    /// beginning to end never makes the form. [`Shared::open`] writes
    /// what the thread has into the tables; from then on every thread
    /// writes there what it keeps.
    open: std::sync::atomic::AtomicBool,
    /// The current date and time, fixed for the whole run. Read on first
    /// use, so a query that never asks for it never reads the clock.
    now: std::sync::OnceLock<urdr_xdm::DateTime>,
    /// The best score `ft:search` gave each node it found, for
    /// `ft:score`.
    pub(crate) scores: Held<HashMap<SentNode, f64>>,
    /// The accumulators applicable to a tree, for the trees whose
    /// accumulators `urdr:use-accumulators` restricted; every
    /// accumulator applies to the others.
    pub(crate) accumulators: Held<HashMap<urdr_xdm::TreeId, Arc<[String]>>>,
    /// Copies that keep the accumulator values of their originals
    /// (`urdr:copy-accumulators`): each copied node, by the node it was
    /// copied from.
    pub(crate) copies: Held<HashMap<SentNode, SentNode>>,
    /// Which run of the process this is. Function items keep the number
    /// too, since a program number means something only within its own
    /// run: an item can outlive the run that made it, as a value the host
    /// passes on to another evaluation ([`Home`]).
    pub(crate) run: u64,
    /// Every program of the run, by number.
    programs: Held<Vec<Program>>,
    /// Expressions `xpath:evaluate` has compiled, as function items, by
    /// expression and static context; shared by every program of the
    /// run. Filled once the run is open.
    compiled: Held<HashMap<String, SentItem>>,
    /// Thesauri and stop-word lists read by `contains text`, shared by
    /// every program of the run.
    pub(crate) ft: crate::xqft::FtCache,
    /// Results of functions declared with `memo`
    /// ([`urdr_xq_plan::UserFunction::memo`]), by program, function and
    /// arguments: the first result kept for a call is its result for
    /// every thread, so a node it holds has one identity. Filled once
    /// the run is open. A result that could not be told from another
    /// computation of it and was quick to compute is not here: the
    /// thread that computed it keeps it to itself
    /// ([`Shared::keep_memo`]).
    memos: Held<HashMap<SentMemoKey, SentSequence>>,
    /// The calls that may have a result in `memos`.
    memo_marks: Marks,
    /// The calls of `memo` functions being computed right now.
    claims: Claims,
    /// The loops that went on alone when they were divided, and those
    /// that were found to gain, by where their turns are kept
    /// ([`Shared::goes_alone`], [`Shared::gains`]).
    alone: Marks,
    gains: Marks,
    /// The result documents finished so far in this run
    /// (`urdr:result-document`), shared by every program of the run.
    pub(crate) result_documents: Held<ResultDocuments>,
    /// The runs that ended and are kept for this one: those of the
    /// transformations `fn:transform` ran for it
    /// ([`crate::Transformer::transform_kept`]). Their function items can
    /// be called as long as this run's state lives.
    pub(crate) kept: Held<Vec<crate::KeptRun>>,
    /// How many more threads may work on the run right now
    /// ([`DynamicContext::cores`]).
    permits: Arc<crate::division::Permits>,
    /// The threads that help with the run's divided loops, from the
    /// first such loop until no evaluation is in the run any more
    /// ([`crate::division::Using`]).
    helpers: Arc<crate::division::Helpers>,
    /// The dynamic context of the run in the form that crosses threads,
    /// from when its first loop is divided: a helper reads it once, as
    /// a context of its own for all the loops it helps with.
    context: std::sync::OnceLock<crate::sent::SentContext>,
    /// The indexes the threads of the run have built for its filters
    /// ([`crate::keyed`]), for the threads that have not: a thread
    /// started for a loop would otherwise build each again.
    pub(crate) indexes: Held<crate::keyed::SharedIndexes>,
}

/// What one thread keeps for one program of its run: what is read too
/// often to be behind a lock, or belongs to the call that is running.
#[derive(Clone, Default)]
struct Local {
    /// [`Query::globals`].
    globals: Rc<RefCell<HashMap<VarName, Sequence>>>,
    /// [`Query::keyed`].
    keyed: Rc<RefCell<crate::keyed::KeyedCache>>,
    /// [`Query::evaluating`].
    evaluating: Rc<RefCell<Vec<VarName>>>,
    /// [`Query::lookup`].
    lookup: Rc<RefCell<Option<Item>>>,
    /// [`Query::context_item`].
    context_item: Rc<RefCell<Option<Option<Item>>>>,
    /// [`Query::given`]: set by the thread that starts the program, read
    /// from the run's by any other when it first looks at the program.
    given: Rc<std::cell::OnceCell<Rc<Given>>>,
}

/// What a program was started with, as one thread has it.
#[derive(Default)]
struct Given {
    /// The context item the caller gives: the host's for the query, the
    /// `context-item` option for a loaded module.
    host_item: Option<Item>,
    /// For a loaded module, the values of its external variables (the
    /// `variables` option); `None` reads the host's.
    externals: Option<HashMap<VarName, Sequence>>,
}

/// [`Given`], in the form that crosses threads.
struct SentGiven {
    host_item: Option<SentItem>,
    externals: Option<Vec<(VarName, SentSequence)>>,
}

impl Given {
    fn to_sent<'a>(&'a self, sending: &mut Sending<'a>) -> SentGiven {
        SentGiven {
            host_item: self.host_item.as_ref().map(|i| i.to_sent_in(sending)),
            externals: self.externals.as_ref().map(|all| {
                all.iter()
                    .map(|(name, value)| (name.clone(), value.to_sent_in(sending)))
                    .collect()
            }),
        }
    }
}

impl SentGiven {
    fn to_local<'a>(&'a self, reading: &mut Reading<'a>) -> Given {
        Given {
            host_item: self.host_item.as_ref().map(|i| i.to_local_in(reading)),
            externals: self.externals.as_ref().map(|all| {
                all.iter()
                    .map(|(name, value)| (name.clone(), value.to_local_in(reading)))
                    .collect()
            }),
        }
    }
}

/// The state of one run as one thread sees it: the caches and counters
/// the thread has to itself, and what it shares with every other thread
/// of the run ([`Wide`]). None of it borrows from the plan or the dynamic
/// context, so it can outlive the evaluation that made it ([`Kept`]).
/// Cheap to clone; the clones share everything.
#[derive(Clone)]
pub(crate) struct Shared {
    /// What every thread of the run shares.
    wide: Arc<Wide>,
    /// What this thread keeps for each program of the run, by number.
    locals: Rc<RefCell<Vec<Local>>>,
    /// How deeply function calls are nested right now, counted across
    /// every program of the run.
    depth: Rc<std::cell::Cell<usize>>,
    /// The keys of the `urdr:guard` calls being evaluated, to find a
    /// circularity such as an accumulator rule that reads its own
    /// accumulator.
    pub(crate) guards: Rc<RefCell<HashSet<String>>>,
    /// Results of `memo` functions this thread has kept or read so far.
    /// A call finds its result here without a lock. With each, whether
    /// the thread keeps it to itself: if not, it is as it is in the
    /// run's table ([`Wide::memos`]), or will be once the run is open.
    memo: Rc<RefCell<HashMap<MemoKey, (Sequence, bool)>>>,
    /// The claims this thread has to calls of `memo` functions it is
    /// computing ([`Claims`]): the place and the hash of each.
    claimed: Rc<RefCell<Vec<(usize, u64)>>>,
    /// The expressions `xpath:evaluate` compiled that this thread has
    /// kept or read so far ([`Wide::compiled`]).
    compiled: Rc<RefCell<HashMap<String, Item>>>,
    /// The long sequences this thread has sent to the other threads of
    /// the run or read from them, each with its sent form: a sequence
    /// crosses once however often it is handed over, and is the same
    /// sequence each time it is read.
    pub(crate) crossed: Rc<RefCell<Crossed>>,
    /// How many times `fn:trace` has written so far in this run, for
    /// [`urdr_xq_plan::Memo::Unobserved`]. A call of
    /// `urdr:result-document` counts too.
    pub(crate) traces: Rc<std::cell::Cell<u64>>,
    /// Whether each operator a focus is made for reads the context size,
    /// by the operator's address: finding out walks the operator's whole
    /// tree, and a predicate or a path step is given a focus each time it
    /// runs. The operators are borrowed for `'a`, so no address is reused
    /// by another operator while the run can read this table.
    pub(crate) reads_size: Rc<RefCell<HashMap<usize, bool, BuildHasherDefault<AddressHasher>>>>,
    /// The pending update list the run's updating expressions add to
    /// (XQuery Update), shared by every program of the run.
    pub(crate) pending: Rc<RefCell<PendingUpdates>>,
    /// The lists of frames of calls that have ended, for the calls to
    /// come.
    pub(crate) spare: crate::prepared::Spare,
    /// The turn of a divided loop this thread runs apart, if it runs
    /// one, and what the turn has given so far ([`crate::division`]).
    apart: Rc<crate::division::Apart>,
    /// For the thread that began the run: that its evaluation is in the
    /// run, until the last clone of this state is dropped or the run
    /// has ended and is kept. The run's helper threads end when no
    /// evaluation is in it.
    using: Option<Rc<crate::division::Using>>,
}

impl std::ops::Deref for Shared {
    type Target = Wide;

    fn deref(&self) -> &Wide {
        &self.wide
    }
}

/// The result documents a run has finished: what `urdr:result-document`
/// was given, in the order of the calls. A caught error does not take
/// an entry away, so a result document that was finished inside a
/// `try` stays known after its `catch`.
#[derive(Default)]
pub(crate) struct ResultDocuments {
    /// The URIs that are taken.
    pub(crate) uris: HashSet<String>,
    /// What each call was given.
    pub(crate) finished: Vec<SentItem>,
}

/// One program of a run: what [`Query`] holds that differs between
/// programs and is the same for every thread of the run. Cheap to clone;
/// the clones share the values of the program's variables.
#[derive(Clone)]
pub(crate) struct Program {
    globals: Arc<Held<HashMap<VarName, SentSequence>>>,
    functions: Arc<[urdr_xq_plan::UserFunction]>,
    facts: Arc<std::sync::OnceLock<urdr_xq_plan::FunctionFacts>>,
    scope: Arc<StaticScope>,
    base_uri: Option<Arc<str>>,
    collation: Collation,
    collations: Collations,
    /// The initial context item, once the program has set it and the
    /// run is open.
    context_item: Arc<Held<Option<Option<SentItem>>>>,
    /// What the program was started with, once the run is open.
    given: Arc<std::sync::OnceLock<SentGiven>>,
}

impl Program {
    fn new(parts: &Parts<'_>) -> Self {
        Program {
            globals: Arc::default(),
            functions: Arc::clone(&parts.functions),
            facts: Arc::default(),
            scope: Arc::clone(&parts.scope),
            base_uri: parts.base_uri.clone(),
            collation: parts.collation.clone().unwrap_or_else(Collation::codepoint),
            collations: Arc::clone(&parts.collations),
            context_item: Arc::default(),
            given: Arc::default(),
        }
    }
}

impl<'a> Query<'a> {
    /// Program `p` of the run, seen with this query's dynamic context.
    fn view(&self, p: usize, program: Program) -> Query<'a> {
        self.shared.query(self.ctx, p, program)
    }

    /// The collations the host defines, as `(uri, known)`.
    pub(crate) fn host_collations(&self) -> &[(Arc<str>, Arc<str>)] {
        &self.collations
    }
}

/// Collations a host defines under its own URIs, as `(uri, known)`.
type Collations = Arc<[(Arc<str>, Arc<str>)]>;

/// The collation `uri` names: one the host defines in `collations` (under
/// its own URI), or one Urdr knows.
pub(crate) fn find_collation(
    collations: &[(Arc<str>, Arc<str>)],
    uri: &str,
) -> Result<Collation, urdr_collation::CollationError> {
    match collations.iter().find(|(u, _)| &**u == uri) {
        Some((u, known)) => Collation::from_uri(known).map(|c| c.with_uri(u)),
        None => Collation::from_uri(uri),
    }
}

impl Shared {
    /// The state of a new run, whose first program is `program`,
    /// started with `given`.
    fn new(
        program: Program,
        given: Given,
        pending: Rc<RefCell<PendingUpdates>>,
        ctx: &DynamicContext,
    ) -> Shared {
        let wide = Arc::new(Wide {
            open: std::sync::atomic::AtomicBool::new(false),
            now: std::sync::OnceLock::new(),
            scores: Held::default(),
            accumulators: Held::default(),
            copies: Held::default(),
            run: next_run(),
            programs: Held::new(vec![program]),
            compiled: Held::default(),
            ft: Held::default(),
            memos: Held::default(),
            memo_marks: Marks::default(),
            claims: Claims::default(),
            alone: Marks::default(),
            gains: Marks::default(),
            result_documents: Held::default(),
            kept: Held::default(),
            permits: Arc::new(crate::division::Permits::new(
                ctx.cores,
                ctx.shared_cores.clone(),
            )),
            helpers: Arc::default(),
            context: std::sync::OnceLock::new(),
            indexes: Held::default(),
        });
        let mut shared = Shared::of(wide, pending);
        // The evaluation that begins the run is in it until the last of
        // this state is dropped.
        shared.using = Some(Rc::new(shared.wide.helpers.enter()));
        shared.begin(0, given);
        shared
    }

    /// Says what program `p`, which this thread starts, was started
    /// with.
    fn begin(&self, p: usize, given: Given) {
        if self.is_open()
            && let Some(program) = self.program(p)
        {
            let sent = given.to_sent(&mut Sending::with(&self.crossed));
            let _ = program.given.set(sent);
        }
        let _ = self.local(p).given.set(Rc::new(given));
    }

    /// Whether another thread may read the run's tables
    /// ([`Wide::open`]).
    #[inline]
    pub(crate) fn is_open(&self) -> bool {
        self.wide.open.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Opens the run to other threads: writes into its tables what this
    /// thread, the only one so far, has kept to itself. Nothing to do
    /// for a run that is open.
    pub(crate) fn open(&self) {
        if self.is_open() {
            return;
        }
        let locals = self.locals.borrow().clone();
        let globals: Vec<_> = locals.iter().map(|l| l.globals.borrow()).collect();
        let context_items: Vec<_> = locals.iter().map(|l| l.context_item.borrow()).collect();
        let (memo, compiled) = (self.memo.borrow(), self.compiled.borrow());
        // One sending, so that what two variables share is shared in
        // the tables too.
        let mut sending = Sending::with(&self.crossed);
        for (p, local) in locals.iter().enumerate() {
            let Some(program) = self.program(p) else {
                continue;
            };
            if let Some(given) = local.given.get() {
                let sent = given.to_sent(&mut sending);
                let _ = program.given.set(sent);
            }
            if let Some(item) = &*context_items[p] {
                let sent = item.as_ref().map(|i| i.to_sent_in(&mut sending));
                program.context_item.lock().get_or_insert(sent);
            }
            let mut known = program.globals.lock();
            for (name, value) in globals[p].iter() {
                if !known.contains_key(name) {
                    known.insert(name.clone(), value.to_sent_in(&mut sending));
                }
            }
        }
        {
            let mut memos = self.memos.lock();
            for (key, (result, own)) in memo.iter() {
                if *own {
                    continue;
                }
                self.memo_marks.set(key);
                memos
                    .entry(sent_memo_key(key))
                    .or_insert_with(|| result.to_sent_in(&mut sending));
            }
        }
        {
            let mut all = self.wide.compiled.lock();
            for (key, f) in compiled.iter() {
                if !all.contains_key(key) {
                    all.insert(key.clone(), f.to_sent_in(&mut sending));
                }
            }
        }
        self.wide
            .open
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// A sending by this thread, which keeps what it sends of the run's
    /// long sequences.
    pub(crate) fn sending(&self) -> Sending<'_> {
        Sending::with(&self.crossed)
    }

    /// A reading by this thread, which keeps what it reads of the run's
    /// long sequences.
    pub(crate) fn reading(&self) -> Reading<'_> {
        Reading::with(&self.crossed)
    }

    /// The expression `xpath:evaluate` compiled for `key`, if the run
    /// has it.
    pub(crate) fn compiled(&self, key: &str) -> Option<Item> {
        if let Some(found) = self.compiled.borrow().get(key) {
            return Some(found.clone());
        }
        if !self.is_open() {
            return None;
        }
        let sent = self.wide.compiled.lock().get(key).cloned()?;
        let found = sent.to_local_in(&mut self.reading());
        self.compiled
            .borrow_mut()
            .insert(key.to_owned(), found.clone());
        Some(found)
    }

    /// Keeps `f` as what `xpath:evaluate` compiled for `key`, unless
    /// `limit` expressions are kept already.
    pub(crate) fn keep_compiled(&self, key: String, f: &Item, limit: usize) {
        if self.compiled.borrow().len() >= limit {
            return;
        }
        if self.is_open() {
            let sent = f.to_sent_in(&mut self.sending());
            let mut all = self.wide.compiled.lock();
            if all.len() < limit {
                all.insert(key.clone(), sent);
            }
        }
        self.compiled.borrow_mut().insert(key, f.clone());
    }

    /// The state of the run `wide` for a thread that has none yet: it
    /// shares what the run shares, and has read and counted nothing.
    fn of(wide: Arc<Wide>, pending: Rc<RefCell<PendingUpdates>>) -> Shared {
        Shared {
            wide,
            locals: Rc::default(),
            depth: Rc::default(),
            guards: Rc::default(),
            memo: Rc::default(),
            claimed: Rc::default(),
            compiled: Rc::default(),
            crossed: Rc::default(),
            traces: Rc::default(),
            reads_size: Rc::default(),
            pending,
            spare: crate::prepared::Spare::default(),
            apart: Rc::default(),
            using: None,
        }
    }

    /// How many more threads may work on the run right now.
    pub(crate) fn permits(&self) -> &Arc<crate::division::Permits> {
        &self.wide.permits
    }

    /// The threads that help with the run's divided loops.
    pub(crate) fn helpers(&self) -> &Arc<crate::division::Helpers> {
        &self.wide.helpers
    }

    /// The loop whose turns are `turn` was divided between threads
    /// that were no faster than one, and went on alone
    /// (`division::Judged`): it is not divided again in this run
    /// ([`Self::went_alone`]). A loop is known by where its turns are
    /// kept, which is one place for the run and all its threads.
    pub(crate) fn goes_alone(&self, turn: &Arc<crate::steps::Turn>) {
        self.wide.alone.set(&Arc::as_ptr(turn).addr());
    }

    /// Whether the loop whose turns are `turn` went on alone earlier in
    /// the run ([`Self::goes_alone`]), or shares its mark with one that
    /// did.
    pub(crate) fn went_alone(&self, turn: &Arc<crate::steps::Turn>) -> bool {
        self.wide.alone.has(&Arc::as_ptr(turn).addr())
    }

    /// The loop whose turns are `turn` was divided between threads
    /// that were faster than one when it was tried: it is not tried
    /// again in this run ([`Self::gained`]).
    pub(crate) fn gains(&self, turn: &Arc<crate::steps::Turn>) {
        self.wide.gains.set(&Arc::as_ptr(turn).addr());
    }

    /// Whether the loop whose turns are `turn` was found to gain
    /// earlier in the run ([`Self::gains`]), or shares its mark with
    /// one that was.
    pub(crate) fn gained(&self, turn: &Arc<crate::steps::Turn>) -> bool {
        self.wide.gains.has(&Arc::as_ptr(turn).addr())
    }

    /// The turn of a divided loop this thread runs apart, if it runs
    /// one.
    pub(crate) fn apart(&self) -> &Rc<crate::division::Apart> {
        &self.apart
    }

    /// The result kept for the call `key` of a `memo` function, if there
    /// is one. A result this thread has kept or read before is found
    /// without a lock, and so is that the run's table has none
    /// ([`Marks`]).
    pub(crate) fn memo(&self, key: &MemoKey) -> Option<Sequence> {
        if let Some((found, _)) = self.memo.borrow().get(key) {
            return Some(found.clone());
        }
        if !self.is_open() || !self.memo_marks.has(key) {
            return None;
        }
        let sent = self.memos.lock().get(&sent_memo_key(key)).cloned()?;
        let found = sent.to_local_in(&mut self.reading());
        self.memo
            .borrow_mut()
            .insert(key.clone(), (found.clone(), false));
        Some(found)
    }

    /// Keeps `result` as the result of the call `key` of a `memo`
    /// function. `None` when it is the call's result from now on; when
    /// another thread kept one first, that one, which every thread
    /// returns, so a node the result holds has one identity for the run.
    ///
    /// With `own` the thread keeps the result to itself: the caller says
    /// so of a result that cannot be told from another computation of
    /// it (it holds no node the call made, and the call wrote nothing)
    /// and that was quick to compute. Another thread that makes the
    /// call computes it again, which costs it less than the run's table
    /// costs both: a lock, the key and the result in the form that
    /// crosses threads, and reading them back. A stylesheet that numbers
    /// its paragraphs keeps a small table for every parent, tens of
    /// thousands of them.
    pub(crate) fn keep_memo(&self, key: MemoKey, result: Sequence, own: bool) -> Option<Sequence> {
        if own || !self.is_open() {
            // No other thread is given the result, or none has made
            // the call: the first result this thread kept is its result.
            return match self.memo.borrow_mut().entry(key) {
                std::collections::hash_map::Entry::Occupied(kept) => Some(kept.get().0.clone()),
                std::collections::hash_map::Entry::Vacant(free) => {
                    free.insert((result, own));
                    None
                }
            };
        }
        // Marked before the result is in the table, so that no thread
        // passes the table by once it is.
        self.memo_marks.set(&key);
        // Made before the table is locked: it reads all of the result.
        let sent = result.to_sent_in(&mut self.sending());
        let first = match self.memos.lock().entry(sent_memo_key(&key)) {
            std::collections::hash_map::Entry::Occupied(kept) => Some(kept.get().clone()),
            std::collections::hash_map::Entry::Vacant(free) => {
                free.insert(sent);
                None
            }
        };
        let other = first.map(|first| first.to_local_in(&mut self.reading()));
        let kept = other.clone().unwrap_or(result);
        self.memo.borrow_mut().insert(key, (kept, false));
        other
    }

    /// Before this thread computes the call `key` of a `memo` function
    /// it has no result for: claims the call, or waits for the thread
    /// that has claimed it and takes its result ([`Claims`]). Nothing to
    /// do in a run no other thread reads.
    ///
    /// # Errors
    /// The stop error of the query, for a thread that waited.
    pub(crate) fn claim_memo(
        &self,
        key: &MemoKey,
        interrupt: &crate::Interrupt,
        span: Span,
    ) -> R<Claimed> {
        use std::sync::atomic::Ordering::SeqCst;
        if !self.is_open() {
            return Ok(Claimed::Free);
        }
        let claims = &self.wide.claims;
        let places = claims
            .places
            .get_or_init(|| (0..Claims::PLACES).map(|_| Default::default()).collect());
        let (place, tag) = Claims::place(key);
        let Some(at) = places.get(place) else {
            return Ok(Claimed::Free);
        };
        for round in 0..=Claims::ROUNDS {
            match at.compare_exchange(0, tag, SeqCst, SeqCst) {
                Ok(_) => {
                    // The thread that had the claim may have kept its
                    // result since this one last looked.
                    if round > 0
                        && let Some(found) = self.memo(key)
                    {
                        claims.give_up(place, tag);
                        return Ok(Claimed::Found(found));
                    }
                    self.claimed.borrow_mut().push((place, tag));
                    return Ok(Claimed::Mine(Claim {
                        wide: Arc::clone(&self.wide),
                        held: Rc::clone(&self.claimed),
                        place,
                        tag,
                    }));
                }
                // Another call is there, or this thread's own claim: a
                // call inside a computation of the same call never
                // ends, and is not waited for either.
                Err(other)
                    if other != tag
                        || round == Claims::ROUNDS
                        || self.claimed.borrow().contains(&(place, tag)) =>
                {
                    return Ok(Claimed::Free);
                }
                Err(_) => {}
            }
            let given_up = claims.wait(at, tag, interrupt, span)?;
            if let Some(found) = self.memo(key) {
                return Ok(Claimed::Found(found));
            }
            if !given_up {
                // Waited long enough.
                break;
            }
        }
        Ok(Claimed::Free)
    }

    /// Gives up the claims this thread has, before it waits for another
    /// thread: the thread it waits for may itself be waiting for one of
    /// the calls. The computations go on when the wait is over, and
    /// their results are kept as ever; a thread that waited for one
    /// computes the call itself.
    pub(crate) fn release_claims(&self) {
        if self.claimed.borrow().is_empty() {
            return;
        }
        let held = std::mem::take(&mut *self.claimed.borrow_mut());
        for (place, tag) in held {
            self.wide.claims.give_up(place, tag);
        }
    }

    /// What this thread keeps for program `p` of the run.
    fn local(&self, p: usize) -> Local {
        let mut locals = self.locals.borrow_mut();
        if locals.len() <= p {
            locals.resize_with(p + 1, Local::default);
        }
        locals[p].clone()
    }

    /// Program `p` of the run, if it has one.
    fn program(&self, p: usize) -> Option<Program> {
        self.programs.lock().get(p).cloned()
    }

    /// Program `p` of the run, which is `program`, seen with the dynamic
    /// context `ctx`.
    fn query<'a>(&self, ctx: &'a DynamicContext, p: usize, program: Program) -> Query<'a> {
        let local = self.local(p);
        // A thread that did not start the program reads what it was
        // started with from the run, which is open then.
        let given = Rc::clone(local.given.get_or_init(|| {
            let sent = program.given.get();
            Rc::new(sent.map_or_else(Given::default, |sent| sent.to_local(&mut self.reading())))
        }));
        Query {
            ctx,
            globals: local.globals,
            known: program.globals,
            keyed: local.keyed,
            functions: program.functions,
            facts: program.facts,
            scope: program.scope,
            base_uri: program.base_uri,
            collation: program.collation,
            collations: program.collations,
            context_item: local.context_item,
            run_context_item: program.context_item,
            evaluating: local.evaluating,
            program: p,
            given,
            lookup: local.lookup,
            shared: self.clone(),
        }
    }
}

impl Query<'_> {
    /// Before a step that writes to what the whole run shares, or
    /// outside the run: waits until this thread is where one thread
    /// would be when it takes that step
    /// ([`crate::division::Apart::come_to_front`]). The caller then looks
    /// again whether the step is still to be done. On a thread that runs
    /// no turn of a divided loop apart this is one read.
    ///
    /// # Errors
    /// The stop error of the query, or of a turn no longer wanted.
    #[inline]
    pub(crate) fn come_to_front(&self, span: Span) -> R<()> {
        if !self.apart.records() {
            return Ok(());
        }
        if self.apart.is_behind() {
            // The thread at the front may be waiting for a call this
            // thread has claimed.
            self.release_claims();
        }
        self.apart.come_to_front(self.ctx, span)
    }

    /// Whether this thread runs a turn of a divided loop apart and
    /// [`Self::come_to_front`] would wait for the turns before it.
    #[inline]
    pub(crate) fn is_behind(&self) -> bool {
        self.apart.is_behind()
    }

    /// Writes what `fn:trace` was given: to the host
    /// ([`DynamicContext::trace`]), or, in a turn of a divided loop that
    /// runs apart, onto the turn's tape, from which it reaches the host
    /// in the order one thread would have written.
    pub(crate) fn trace(&self, label: &str, value: &Sequence) {
        self.traces.set(self.traces.get() + 1);
        if self.apart.records() {
            self.apart.trace(label, value);
        } else if let Some(t) = &self.ctx.trace {
            t.trace(label, value);
        }
    }

    /// The value of the global variable `name`, if it was computed. A
    /// value this thread has read before is found without a lock; one
    /// that another thread computed is found once in the run's table and
    /// then kept by this thread too.
    #[inline]
    fn global(&self, name: &VarName) -> Option<Sequence> {
        if let Some(v) = self.globals.borrow().get(name) {
            return Some(v.clone());
        }
        self.global_of_run(name)
    }

    /// [`Self::global`] for a value this thread has not read yet.
    #[inline(never)]
    fn global_of_run(&self, name: &VarName) -> Option<Sequence> {
        if !self.is_open() {
            return None;
        }
        let sent = self.known.lock().get(name).cloned()?;
        let value = sent.to_local_in(&mut self.reading());
        self.globals
            .borrow_mut()
            .insert(name.clone(), value.clone());
        Some(value)
    }

    /// Keeps `value` as the value of the global variable `name` and
    /// returns the value the variable has from now on: `value`, unless
    /// another thread kept one first. Every thread then reads that one,
    /// so a node the value holds has one identity for the whole run.
    fn keep_global(&self, name: &VarName, value: Sequence) -> Sequence {
        if !self.is_open() {
            // No other thread has the variable: the first value this
            // thread kept is its value.
            let mut globals = self.globals.borrow_mut();
            return globals.entry(name.clone()).or_insert(value).clone();
        }
        let kept = {
            // Made before the table is locked: it reads all of the
            // value.
            let sent = value.to_sent_in(&mut self.sending());
            let first = match self.known.lock().entry(name.clone()) {
                std::collections::hash_map::Entry::Occupied(kept) => Some(kept.get().clone()),
                std::collections::hash_map::Entry::Vacant(free) => {
                    free.insert(sent);
                    None
                }
            };
            match first {
                Some(first) => first.to_local_in(&mut self.reading()),
                None => value,
            }
        };
        self.globals.borrow_mut().insert(name.clone(), kept.clone());
        kept
    }

    /// The program's initial context item.
    pub(crate) fn context_item(&self) -> Option<Item> {
        if let Some(item) = &*self.context_item.borrow() {
            return item.clone();
        }
        // The program has not set it yet, or another thread did: then
        // the run is open and has it.
        let sent = self.run_context_item.lock().clone()?;
        let item = sent.map(|i| i.to_local_in(&mut self.reading()));
        *self.context_item.borrow_mut() = Some(item.clone());
        item
    }

    /// Sets the program's initial context item.
    fn set_context_item(&self, item: Option<Item>) {
        if self.is_open() {
            let sent = item.as_ref().map(|i| i.to_sent_in(&mut self.sending()));
            *self.run_context_item.lock() = Some(sent);
        }
        *self.context_item.borrow_mut() = Some(item);
    }

    /// The context item the program's caller gave.
    pub(crate) fn host_item(&self) -> Option<&Item> {
        self.given.host_item.as_ref()
    }

    /// For a loaded module, the values of its external variables.
    pub(crate) fn externals(&self) -> Option<&HashMap<VarName, Sequence>> {
        self.given.externals.as_ref()
    }

    /// The collation `uri` names (see [`find_collation`]).
    pub(crate) fn find_collation(
        &self,
        uri: &str,
    ) -> Result<Collation, urdr_collation::CollationError> {
        find_collation(&self.collations, uri)
    }
}

/// What a thread needs to go on with the work of another at one place of
/// a query, for the turns of a divided loop ([`crate::division`]): the
/// run, the program whose code runs, the context and the variables of the
/// call the loop is in, and what the other thread counts for itself.
pub(crate) struct Seed {
    wide: Arc<Wide>,
    program: usize,
    /// Whether the code is not the run's own, so that it has tables of
    /// its own where the run knows things by the address of an operator
    /// ([`Cx::apart`]).
    apart: bool,
    focus: Option<crate::sent::SentFocus>,
    env: crate::sent::SentEnv,
    scope: Option<Arc<StaticScope>>,
    xpath1: Option<bool>,
    collation: Option<Collation>,
    /// How deeply the calls are nested.
    depth: usize,
    /// [`Shared::guards`].
    guards: Vec<String>,
    /// For each program of the run, the variables being computed
    /// ([`Query::evaluating`]) and [`Query::lookup`].
    locals: Vec<(Vec<VarName>, Option<SentItem>)>,
    /// The frame of the call the loop is in.
    frame: Vec<SentSequence>,
    /// How much of its stack the thread has in use.
    stack: Option<crate::stack::Used>,
    /// The place of the loop, under which each turn makes its trees.
    under: urdr_xdm::Place,
}

impl Seed {
    /// How much of its stack the other thread had in use.
    pub(crate) fn stack(&self) -> Option<crate::stack::Used> {
        self.stack
    }

    /// The place of the loop.
    pub(crate) fn under(&self) -> &urdr_xdm::Place {
        &self.under
    }

    /// A state of the run for this thread to go on with, which has read
    /// nothing yet, and the run's dynamic context as a context of this
    /// thread: what a helper keeps from the first loop it helps with to
    /// the last. `None` before a loop of the run was divided.
    pub(crate) fn begin(&self) -> Option<(Shared, DynamicContext)> {
        let shared = Shared::of(Arc::clone(&self.wide), Rc::default());
        let context = self.wide.context.get()?.to_local(&mut shared.reading());
        Some((shared, context))
    }

    /// The context and the frame for this thread to go on with, in its
    /// own state of the run `shared` and under its own dynamic context
    /// `ctx` ([`Self::begin`]): the state counts its calls on from the
    /// other thread's, and knows which variables and guards that thread
    /// is in the middle of. What the state knew of those from an earlier
    /// loop is replaced; what the thread has read and built stays. `None`
    /// if the program is gone, which it is not while the other thread
    /// runs it.
    pub(crate) fn grow<'h, 's>(
        &'s self,
        shared: &Shared,
        ctx: &'h DynamicContext,
        reading: &mut Reading<'s>,
    ) -> Option<(Cx<'h>, Vec<Sequence>)> {
        shared.depth.set(self.depth);
        {
            let mut guards = shared.guards.borrow_mut();
            guards.clear();
            guards.extend(self.guards.iter().cloned());
        }
        for (p, (evaluating, lookup)) in self.locals.iter().enumerate() {
            let local = shared.local(p);
            local.evaluating.borrow_mut().clone_from(evaluating);
            *local.lookup.borrow_mut() = lookup.as_ref().map(|item| item.to_local_in(reading));
        }
        let program = shared.program(self.program)?;
        let cx = Cx {
            q: Rc::new(shared.query(ctx, self.program, program)),
            focus: self.focus.as_ref().map(|focus| focus.to_local(reading)),
            env: self.env.to_local(reading),
            scope: self.scope.clone(),
            xpath1: self.xpath1,
            collation: self.collation.clone(),
        };
        let frame = self.frame.iter().map(|v| v.to_local_in(reading)).collect();
        Some((if self.apart { cx.apart() } else { cx }, frame))
    }
}

impl Cx<'_> {
    /// What another thread needs to go on from here, in a call whose
    /// frame is `frame`, with the turns of the loop at `under`, which
    /// read the places `reads` of the frame and no other that is filled
    /// yet ([`crate::steps::Turn::reads`]). The values are sent as part
    /// of `sending`; a variable the turns do not read is not sent, and
    /// is empty for the other thread: the call may hold sequences as
    /// long as its whole input, and every thread would read each.
    pub(crate) fn seed<'s>(
        &'s self,
        frame: &'s [Sequence],
        reads: &[usize],
        under: urdr_xdm::Place,
        sending: &mut Sending<'s>,
    ) -> Seed {
        let q = &self.q;
        // Read by every helper once, from the run.
        q.shared
            .wide
            .context
            .get_or_init(|| crate::sent::SentContext::of(q.ctx, sending));
        Seed {
            wide: Arc::clone(&q.shared.wide),
            program: q.program,
            apart: !Rc::ptr_eq(&q.keyed, &q.shared.local(q.program).keyed),
            focus: self.focus.as_ref().map(|focus| focus.to_sent(sending)),
            env: self.env.to_sent(sending),
            scope: self.scope.clone(),
            xpath1: self.xpath1,
            collation: self.collation.clone(),
            depth: q.depth.get(),
            guards: q.guards.borrow().iter().cloned().collect(),
            locals: q
                .shared
                .locals
                .borrow()
                .iter()
                .map(|local| {
                    (
                        local.evaluating.borrow().clone(),
                        local.lookup.borrow().as_ref().map(Item::to_sent),
                    )
                })
                .collect(),
            frame: frame
                .iter()
                .enumerate()
                .map(|(place, v)| {
                    if reads.binary_search(&place).is_ok() {
                        v.to_sent_in(sending)
                    } else {
                        SentSequence::empty()
                    }
                })
                .collect(),
            stack: crate::stack::used(),
            under,
        }
    }
}

/// The parts of a planned program the evaluator needs.
struct Parts<'o> {
    functions: Arc<[urdr_xq_plan::UserFunction]>,
    collation: Option<Collation>,
    collations: Collations,
    scope: Arc<StaticScope>,
    base_uri: Option<Arc<str>>,
    context_item: Option<&'o ContextItemDecl>,
    body: &'o Op,
}

impl<'o> Parts<'o> {
    fn of(op: &'o Op) -> Self {
        match &op.kind {
            OpKind::Program {
                functions,
                default_collation,
                scope,
                base_uri,
                collations,
                context_item,
                body,
            } => Parts {
                functions: Arc::clone(functions),
                // The planner checked the URI.
                collation: default_collation
                    .as_deref()
                    .and_then(|u| find_collation(collations, u).ok()),
                collations: Arc::clone(collations),
                scope: Arc::clone(scope),
                base_uri: base_uri.clone(),
                context_item: context_item.as_ref(),
                body,
            },
            _ => Parts {
                functions: Arc::from(Vec::new()),
                collation: None,
                collations: Arc::from(Vec::new()),
                scope: Arc::new(StaticScope::predeclared()),
                base_uri: None,
                context_item: None,
                body: op,
            },
        }
    }
}

impl Query<'_> {
    /// The current date and time of the run: the host's value, or the
    /// system clock read on the first call, as local time in the implicit
    /// timezone. Every later call returns the same value.
    ///
    /// # Errors
    /// `urdr:NIMP0001` on a platform with no clock (WebAssembly in a
    /// browser) when the host gives no `current_datetime`.
    pub(crate) fn now(&self) -> urdr_xdm::XdmResult<urdr_xdm::DateTime> {
        if let Some(now) = self.now.get() {
            return Ok(*now);
        }
        let now = match self.ctx.current_datetime {
            Some(now) => now,
            None => system_now(self.ctx.implicit_timezone)?,
        };
        Ok(*self.now.get_or_init(|| now))
    }
}

/// The system clock as local time in `timezone`.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
fn system_now(timezone: i16) -> urdr_xdm::XdmResult<urdr_xdm::DateTime> {
    let since_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i128::try_from(d.as_nanos()).unwrap_or(0));
    Ok(
        urdr_xq_functions::builtins::datetime_from_unix_nanos(since_epoch, timezone)
            .unwrap_or(urdr_xdm::DateTime::REFERENCE),
    )
}

/// WebAssembly without an operating system has no clock, and
/// `SystemTime::now` panics there: the host must give the time.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
fn system_now(_timezone: i16) -> urdr_xdm::XdmResult<urdr_xdm::DateTime> {
    Err(urdr_xdm::XdmError::new(
        "urdr:NIMP0001",
        "this platform has no clock: the host must supply the current date and time",
    ))
}

/// The default of [`DynamicContext::max_call_depth`] on a thread that
/// has not said how much stack it has ([`crate::set_thread_stack`]).
pub(crate) const DEFAULT_CALL_DEPTH: usize = 200;

/// Marks one level of function call nesting until dropped.
pub(crate) struct Depth<'q>(&'q std::cell::Cell<usize>);

impl Drop for Depth<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl Query<'_> {
    /// Enters a function call: `urdr:LIMT0002` if the calls are nested
    /// too deeply. On a thread that has said how much stack it has
    /// ([`crate::set_thread_stack`]) that is when the stack is used up to
    /// its reserve; on any other thread it is a count.
    pub(crate) fn enter(&self, span: Span) -> R<Depth<'_>> {
        let depth = self.depth.get() + 1;
        let too_deep = match (self.ctx.max_call_depth, crate::stack::spent()) {
            (Some(most), spent) => depth > most || spent == Some(true),
            (None, Some(spent)) => spent,
            (None, None) => depth > DEFAULT_CALL_DEPTH,
        };
        if too_deep {
            return Err(nested_too_deeply(span));
        }
        self.depth.set(depth);
        Ok(Depth(&self.depth))
    }
}

/// `urdr:LIMT0002`.
#[cold]
fn nested_too_deeply(span: Span) -> DynamicError {
    DynamicError {
        namespace: crate::URDR_NAMESPACE,
        code: "LIMT0002",
        message: "function calls are nested too deeply".into(),
        span,
        raised: None,
        global: false,
        module: None,
    }
}

/// The focus: the context item and its position (from 1) in the sequence
/// being processed.
#[derive(Clone)]
pub(crate) struct Focus {
    pub(crate) item: Item,
    pub(crate) position: usize,
    /// The context size, known only where an expression that reads it
    /// (`fn:last()`) is evaluated against this focus.
    pub(crate) size: Option<usize>,
}

impl Focus {
    pub(crate) fn new(item: Item, position: usize) -> Self {
        Self {
            item,
            position,
            size: None,
        }
    }

    pub(crate) fn sized(item: Item, position: usize, size: usize) -> Self {
        Self {
            item,
            position,
            size: Some(size),
        }
    }
}

/// Hashes the address of an operator for [`Query::reads_size`], which is
/// asked each time a predicate or a path step starts: one multiplication
/// where the standard hasher, made to withstand keys an attacker chooses,
/// takes over a hundred instructions. The keys here are addresses of the
/// plan's operators, which nobody chooses.
#[derive(Default)]
pub(crate) struct AddressHasher(u64);

impl AddressHasher {
    /// 2^64 divided by the golden ratio: an odd number whose multiples
    /// spread over the whole range.
    const SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;

    fn add(&mut self, word: u64) {
        // An address ends in zero bits, and so does its product: the
        // rotation moves well-mixed bits to the low end, which a hash
        // table reads first.
        self.0 = (self.0 ^ word).wrapping_mul(Self::SPREAD).rotate_left(26);
    }
}

impl Hasher for AddressHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.add(u64::from(*b));
        }
    }

    fn write_usize(&mut self, n: usize) {
        // `usize` is at most 64 bits wide on every target Rust has.
        self.add(n as u64);
    }
}

/// Whether evaluating `op` against a focus may read the context size.
pub(crate) fn reads_size(op: &Op) -> bool {
    urdr_xq_plan::any_operator(op, &|o| match &o.kind {
        OpKind::Last => true,
        OpKind::FunctionRef(urdr_xq_plan::FunctionRef::Focused(f, 0)) => f.local == "last",
        // `function-lookup(xs:QName('fn:last'), 0)` cannot be seen statically.
        OpKind::Call { function, .. } => function.local == "function-lookup",
        _ => false,
    })
}

/// Items paired with the focus each gives the expression `inner`: the
/// input is collected first when `inner` reads the context size.
pub(crate) fn focuses<'a>(
    items: Items<'a>,
    inner: &'a Op,
    cx: &Cx<'a>,
    span: Span,
) -> R<FocusIter<'a>> {
    let key = std::ptr::from_ref(inner) as usize;
    let known = cx.q.reads_size.borrow().get(&key).copied();
    let sized = known.unwrap_or_else(|| {
        let r = reads_size(inner);
        cx.q.reads_size.borrow_mut().insert(key, r);
        r
    });
    if sized {
        let (v, reservation) = collect(items, cx.ctx(), span)?;
        let size = v.len();
        return Ok(Box::new(v.into_iter().enumerate().map(move |(i, item)| {
            let _ = &reservation;
            Ok(Focus::sized(item, i + 1, size))
        })));
    }
    let mut position = 0;
    Ok(Box::new(items.map(move |r| {
        position += 1;
        r.map(|item| Focus::new(item, position))
    })))
}

pub(crate) type FocusIter<'a> = Box<dyn Iterator<Item = R<Focus>> + 'a>;

/// The dynamic context as built-in functions see it.
/// The base URI is the static base URI of the module whose code runs.
/// The third field is the default collation where the call is made.
pub(crate) struct FunctionContext<'a>(
    pub(crate) &'a Query<'a>,
    pub(crate) Option<Arc<str>>,
    pub(crate) &'a Collation,
);

impl urdr_xq_functions::builtins::Context for FunctionContext<'_> {
    fn implicit_timezone(&self) -> i16 {
        self.0.ctx.implicit_timezone
    }

    fn current_datetime(&self) -> urdr_xdm::XdmResult<urdr_xdm::DateTime> {
        self.0.now()
    }

    fn default_collation(&self) -> Collation {
        self.2.clone()
    }

    fn static_base_uri(&self) -> Option<Arc<str>> {
        self.1.clone()
    }

    fn collation(&self, uri: &str) -> Result<Collation, urdr_collation::CollationError> {
        self.0.find_collation(uri)
    }

    fn default_language(&self) -> &str {
        self.0.ctx.default_language.as_deref().unwrap_or("en")
    }

    fn xml11(&self) -> bool {
        self.0.ctx.xml11
    }

    fn trace(&self, label: &str, value: &Sequence) {
        self.0.trace(label, value);
    }

    fn resource_bytes(&self, uri: &str) -> Option<Vec<u8>> {
        self.0.ctx.documents.as_deref()?.resource_bytes(uri).ok()
    }
}

/// Local variable bindings: an immutable list, innermost first.
#[derive(Clone, Default)]
pub(crate) struct Env(pub(crate) Option<Rc<Frame>>);

pub(crate) struct Frame {
    pub(crate) id: u32,
    pub(crate) value: Sequence,
    pub(crate) next: Env,
}

impl Env {
    /// A list with `id` bound to `value` in front of this one.
    pub(crate) fn bind(&self, id: u32, value: Sequence) -> Env {
        Env(Some(Rc::new(Frame {
            id,
            value,
            next: self.clone(),
        })))
    }

    pub(crate) fn get(&self, id: u32) -> Option<&Sequence> {
        let mut cur = self.0.as_deref();
        while let Some(f) = cur {
            if f.id == id {
                return Some(&f.value);
            }
            cur = f.next.0.as_deref();
        }
        None
    }
}

/// Everything an operator is evaluated against.
#[derive(Clone)]
pub(crate) struct Cx<'a> {
    pub(crate) q: Rc<Query<'a>>,
    pub(crate) focus: Option<Focus>,
    pub(crate) env: Env,
    /// The static context of the library module whose code runs, inside
    /// an [`OpKind::Scope`]; `None` in the main module's.
    pub(crate) scope: Option<Arc<StaticScope>>,
    /// XPath 1.0 compatibility mode inside an [`OpKind::Compat`]; `None`
    /// follows [`DynamicContext::xpath1_compatibility`].
    pub(crate) xpath1: Option<bool>,
    /// The default collation inside an [`OpKind::Collation`]; `None`
    /// follows the query's.
    pub(crate) collation: Option<Collation>,
}

impl<'a> Cx<'a> {
    fn ctx(&self) -> &'a DynamicContext {
        self.q.ctx
    }

    /// Whether XPath 1.0 compatibility mode is on where the code runs.
    pub(crate) fn xpath1(&self) -> bool {
        self.xpath1.unwrap_or(self.q.ctx.xpath1_compatibility)
    }

    /// The default collation where the code runs.
    pub(crate) fn default_collation(&self) -> &Collation {
        self.collation.as_ref().unwrap_or(&self.q.collation)
    }

    /// The static context of the module whose code runs.
    pub(crate) fn scope(&self) -> &StaticScope {
        self.scope.as_deref().unwrap_or(&self.q.scope)
    }

    /// The static base URI of the module whose code runs.
    pub(crate) fn base_uri(&self) -> Option<&Arc<str>> {
        match &self.scope {
            Some(s) => s.base_uri.as_ref(),
            None => self.q.base_uri.as_ref(),
        }
    }

    /// The prefixes of the module whose code runs, for a value cast to
    /// `xs:QName` at run time.
    pub(crate) fn prefixes(&self) -> Prefixes<'_> {
        Prefixes(&self.scope().namespaces)
    }

    pub(crate) fn with_focus(&self, focus: Focus) -> Cx<'a> {
        Cx {
            q: Rc::clone(&self.q),
            focus: Some(focus),
            env: self.env.clone(),
            scope: self.scope.clone(),
            xpath1: self.xpath1,
            collation: self.collation.clone(),
        }
    }

    pub(crate) fn with_env(&self, env: Env) -> Cx<'a> {
        Cx {
            q: Rc::clone(&self.q),
            focus: self.focus.clone(),
            env,
            scope: self.scope.clone(),
            xpath1: self.xpath1,
            collation: self.collation.clone(),
        }
    }

    /// The query's initial focus and no local variables, for global
    /// variable initializers.
    fn initial(&self) -> Cx<'a> {
        Cx {
            q: Rc::clone(&self.q),
            focus: self.q.context_item().map(|i| Focus::sized(i, 1, 1)),
            env: Env::default(),
            scope: None,
            xpath1: None,
            collation: None,
        }
    }
}

pub(crate) fn run<'a>(op: &'a Op, ctx: &'a DynamicContext) -> Items<'a> {
    run_updating(op, ctx, Rc::default())
}

/// Runs the plan `op` to completion, with updating expressions adding to
/// `pending`: the items of its result, counted against the memory limit
/// at the place of the plan for as long as the reservation is held, as
/// [`collect`] counts the stream of [`run_updating`]. The body runs from
/// prepared steps where a run under `ctx` does ([`collected_body`]).
pub(crate) fn run_collected(
    op: &Op,
    ctx: &DynamicContext,
    pending: Rc<RefCell<PendingUpdates>>,
) -> R<(Vec<Item>, Reservation)> {
    match start(op, ctx, pending) {
        Ok((body, cx)) => collected_body(op, body, cx, ctx),
        Err(e) => collect(fail(e), ctx, op.span),
    }
}

/// The items of the body `body` of the plan `op`, started in `cx`. The
/// body runs from prepared steps ([`crate::prepared`]) where a run under
/// `ctx` does and its outermost operator has one. The steps are made for
/// this run: a host copies a plan it has kept before it runs it, so
/// steps kept with the plan would not be found again.
fn collected_body<'a>(
    op: &'a Op,
    body: &'a Op,
    cx: Cx<'a>,
    ctx: &'a DynamicContext,
) -> R<(Vec<Item>, Reservation)> {
    let Some(steps) = crate::prepared::main(body, &cx.q.functions, ctx) else {
        return collect(eval(body, cx), ctx, op.span);
    };
    let frames = cx.q.spare.frames(Vec::new(), steps.places);
    crate::prepared::Run::new(cx, frames).collect(&steps.root, op.span)
}

/// Like [`run`], with updating expressions adding to `pending`.
pub(crate) fn run_updating<'a>(
    op: &'a Op,
    ctx: &'a DynamicContext,
    pending: Rc<RefCell<PendingUpdates>>,
) -> Items<'a> {
    match start(op, ctx, pending) {
        Ok((body, cx)) => eval(body, cx),
        Err(e) => fail(e),
    }
}

/// Like [`run`], with the result built into a new document node whose
/// base URI is `base_uri` ([`crate::construct::result_document`]).
pub(crate) fn run_document(op: &Op, ctx: &DynamicContext, base_uri: Option<&str>) -> R<Item> {
    let (body, cx) = start(op, ctx, Rc::default())?;
    crate::construct::result_document(body, &cx, base_uri)
}

/// Starts a run of the plan `op`: its body, and the context to evaluate
/// the body in.
fn start<'a>(
    op: &'a Op,
    ctx: &'a DynamicContext,
    pending: Rc<RefCell<PendingUpdates>>,
) -> R<(&'a Op, Cx<'a>)> {
    forget_gone_runs();
    let parts = Parts::of(op);
    let program = Program::new(&parts);
    let given = Given {
        host_item: ctx.context_item.clone(),
        externals: None,
    };
    let shared = Shared::new(program.clone(), given, pending, ctx);
    let cx = Cx {
        q: Rc::new(shared.query(ctx, 0, program)),
        focus: None,
        env: Env::default(),
        scope: None,
        xpath1: None,
        collation: None,
    };
    set_context_item(parts.context_item, &cx, parts.body.span)?;
    Ok((parts.body, cx.initial()))
}

/// Sets a program's initial context item: the caller's, or the one its
/// prolog declares.
fn set_context_item(decl: Option<&ContextItemDecl>, cx: &Cx<'_>, span: Span) -> R<()> {
    let item = match decl {
        Some(decl) => initial_context_item(decl, cx, span)?,
        None => cx.q.host_item().cloned(),
    };
    cx.q.set_context_item(item);
    Ok(())
}

/// Starts a module `fn:load-xquery-module` loaded, as a new program of
/// the run: `plan` is its lowered main module, `host_item` and
/// `externals` the options the caller gave. Returns a context for it in
/// which the plan's body may be evaluated.
pub(crate) fn start_program<'a>(
    plan: &Op,
    host_item: Option<Item>,
    externals: HashMap<VarName, Sequence>,
    cx: &Cx<'a>,
    span: Span,
) -> R<Cx<'a>> {
    let parts = Parts::of(plan);
    let program = Program::new(&parts);
    let p = {
        let mut programs = cx.q.programs.lock();
        programs.push(program.clone());
        programs.len() - 1
    };
    let given = Given {
        host_item,
        externals: Some(externals),
    };
    cx.q.shared.begin(p, given);
    let inner = Cx {
        q: Rc::new(cx.q.view(p, program)),
        focus: None,
        env: Env::default(),
        scope: None,
        xpath1: None,
        collation: None,
    };
    set_context_item(parts.context_item, &inner, span)?;
    Ok(inner.initial())
}

/// Sets what `fn:function-lookup` asks, in the program at `home` of
/// this run, when it finds no function itself: the `function-lookup`
/// option of `xpath:evaluate`, for the expression compiled into that
/// program. It stays until the next call sets another.
pub(crate) fn set_lookup(home: Home, more: Item, cx: &Cx<'_>) {
    if home.run == cx.q.run && home.program < cx.q.programs.lock().len() {
        *cx.q.local(home.program).lookup.borrow_mut() = Some(more);
    }
}

/// A number for a new run, which no other run of the process has.
fn next_run() -> u64 {
    static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Where a function item that runs a program's code was made: the run,
/// and the program of that run (0 for the query, then the modules
/// `fn:load-xquery-module` loads and the expressions evaluated from a
/// string). A function index, a global variable and a static context
/// mean something only there. A function item is a value like any other,
/// so a host can hand one to another run: the result of one evaluation
/// as a variable of the next, or what `fn:transform` returns with raw
/// delivery.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Home {
    /// The run ([`Query::run`]).
    pub(crate) run: u64,
    /// The program of that run ([`Query::program`]).
    pub(crate) program: usize,
}

impl Home {
    /// The running program.
    pub(crate) fn of(cx: &Cx<'_>) -> Home {
        Home {
            run: cx.q.run,
            program: cx.q.program,
        }
    }

    /// Whether this is the running program.
    pub(crate) fn is(self, cx: &Cx<'_>) -> bool {
        self.run == cx.q.run && self.program == cx.q.program
    }

    /// Whether this is a program of the run.
    pub(crate) fn is_of_run(self, cx: &Cx<'_>) -> bool {
        self.run == cx.q.run
    }
}

/// The result `r` of a call at `span` into the program at `home`. An
/// error that leaves a program other than the caller's becomes an error
/// of the call: its own span is one of that program's text (a module
/// `fn:load-xquery-module` loaded, an expression evaluated from a
/// string, another run's query), which means nothing in the caller's. An
/// error of a library module with a place keeps its span, which goes
/// with the place.
pub(crate) fn out_of_program<T>(home: Home, cx: &Cx<'_>, span: Span, r: R<T>) -> R<T> {
    if home.is(cx) {
        return r;
    }
    r.map_err(|mut e| {
        if e.module().is_none() {
            e.span = span;
        }
        e
    })
}

/// A run that has ended and is kept ([`crate::evaluate_kept`]): what a
/// call of one of its function items needs after the evaluation that made
/// them returned.
pub(crate) struct Kept {
    /// The plan. A call needs none of it (a program holds its functions
    /// itself), but the run keeps tables by the address of an operator
    /// ([`Shared::reads_size`], [`crate::keyed`]), which stay true only
    /// while no operator of the plan gives its place to another.
    _plan: Arc<Op>,
    /// The dynamic context the run had, in the form that crosses
    /// threads: each thread that calls into the run has it as a context
    /// of its own ([`Here::context`]).
    context: crate::sent::SentContext,
    /// What every thread shares of the run's state. What a thread has to
    /// itself of it is in the thread's own table ([`HERE`]).
    wide: Arc<Wide>,
}

/// The kept runs of the process, by their number ([`Wide::run`]). A
/// function item holds only the number of its run, so that keeping a run
/// and holding its items never form a ring; whoever holds the
/// [`crate::KeptRun`] decides how long the run lives.
static KEPT: Held<std::collections::BTreeMap<u64, std::sync::Weak<Kept>>> =
    Held::new(std::collections::BTreeMap::new());

/// What one thread has to itself of a kept run: the state it ended the
/// run with, or began when it first called into it.
struct Here {
    /// The run, to tell when it is gone.
    kept: std::sync::Weak<Kept>,
    shared: Shared,
    /// The run's dynamic context.
    context: Rc<DynamicContext>,
}

thread_local! {
    /// This thread's own state of the kept runs it ran or called into,
    /// by their number, so that a later call goes on where the last one
    /// stopped: with the tables it built and the variables it has read.
    static HERE: RefCell<HashMap<u64, Here>> = RefCell::default();
}

/// Lets go of what this thread kept for runs that are gone. A run can be
/// dropped on another thread than one that called into it, which then
/// still has its own state of it; it looks here whenever it starts a
/// run or enters a kept one.
fn forget_gone_runs() {
    // Nothing to do where the thread's table is already gone, or in use.
    // What is let go is dropped outside the table: it may hold the last
    // of a run that the gone run kept, which then looks here itself.
    let gone: Vec<Here> = HERE
        .try_with(|here| {
            let mut here = here.try_borrow_mut().ok()?;
            if here.is_empty() {
                return None;
            }
            Some(
                here.extract_if(|_, own| own.kept.strong_count() == 0)
                    .map(|(_, own)| own)
                    .collect(),
            )
        })
        .ok()
        .flatten()
        .unwrap_or_default();
    drop(gone);
}

impl Drop for Kept {
    fn drop(&mut self) {
        KEPT.lock().remove(&self.wide.run);
        // The thread's own state of the run holds what the run shares
        // and does not own the run, so it is taken out before it is
        // dropped: dropping it inside the table would find the table in
        // use if it held the last of a run that this run keeps.
        let own = HERE
            .try_with(|here| here.try_borrow_mut().ok()?.remove(&self.wide.run))
            .ok()
            .flatten();
        drop(own);
    }
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptRun")
            .field("run", &self.wide.run)
            .finish_non_exhaustive()
    }
}

/// The kept run with the number `run`, if there is one.
fn kept(run: u64) -> Option<Arc<Kept>> {
    KEPT.lock().get(&run)?.upgrade()
}

impl Kept {
    /// This thread's own state of the run and its dynamic context: the
    /// ones it has, or new ones for a thread that calls into the run for
    /// the first time.
    fn here(self: &Arc<Kept>) -> (Shared, Rc<DynamicContext>) {
        forget_gone_runs();
        let run = self.wide.run;
        let known = HERE
            .try_with(|here| {
                let here = here.try_borrow().ok()?;
                let own = here.get(&run)?;
                Some((own.shared.clone(), Rc::clone(&own.context)))
            })
            .ok()
            .flatten();
        if let Some(own) = known {
            return own;
        }
        let shared = Shared::of(Arc::clone(&self.wide), Rc::default());
        let context = Rc::new(self.context.to_local(&mut shared.reading()));
        // Where the thread's table is gone the call runs all the same,
        // with a state that ends with it.
        let _ = HERE.try_with(|here| {
            if let Ok(mut here) = here.try_borrow_mut() {
                here.insert(
                    run,
                    Here {
                        kept: Arc::downgrade(self),
                        shared: shared.clone(),
                        context: Rc::clone(&context),
                    },
                );
            }
        });
        (shared, context)
    }
}

/// Runs the plan to completion and keeps the run
/// ([`crate::evaluate_kept`]).
pub(crate) fn run_kept(plan: Arc<Op>, context: DynamicContext) -> R<(Sequence, crate::KeptRun)> {
    let context = Rc::new(context);
    let (items, mut shared) = {
        let (body, cx) = start(&plan, &context, Rc::default())?;
        let shared = cx.q.shared.clone();
        let (items, _held) = collected_body(&plan, body, cx, &context)?;
        (items, shared)
    };
    // The evaluation has ended, and its helper threads with it: a call
    // into the kept run is in it for as long as the call lasts
    // ([`Entered`]).
    shared.using = None;
    // From now on any thread may call into the run.
    shared.open();
    let kept = Arc::new(Kept {
        _plan: plan,
        context: crate::sent::SentContext::of(&context, &mut shared.sending()),
        wide: Arc::clone(&shared.wide),
    });
    KEPT.lock().insert(kept.wide.run, Arc::downgrade(&kept));
    // The thread goes on with the state it ended the run with. Where its
    // table is gone the run is kept all the same, and a call into it
    // begins a state of its own.
    let _ = HERE.try_with(|here| {
        if let Ok(mut here) = here.try_borrow_mut() {
            here.insert(
                kept.wide.run,
                Here {
                    kept: Arc::downgrade(&kept),
                    shared,
                    context,
                },
            );
        }
    });
    Ok((Sequence::from(items), crate::KeptRun(kept)))
}

/// A program a call goes into ([`in_program`]): one of the caller's run,
/// or one of a run that has ended and is kept.
pub(crate) enum Within<'a> {
    /// A program of the caller's run, with a context for it.
    Run(Cx<'a>),
    /// A program of a kept run.
    Kept(Entered),
}

/// A call into a kept run, from where it is entered to where it is left.
pub(crate) struct Entered {
    /// Holds the run for as long as the call is in it.
    _kept: Arc<Kept>,
    /// The calling thread's own state of the kept run, and the run's
    /// dynamic context as that thread has it.
    shared: Shared,
    context: Rc<DynamicContext>,
    /// The program of the kept run, and its number there.
    program: Program,
    p: usize,
    /// How deeply the kept run's calls were nested when this one came
    /// in, to which the count returns when it leaves.
    depth: usize,
    /// The call is in the kept run: the run's helper threads end when no
    /// call is.
    _using: crate::division::Using,
}

impl Drop for Entered {
    fn drop(&mut self) {
        self.shared.depth.set(self.depth);
    }
}

impl Within<'_> {
    /// A context to evaluate the program's code in.
    pub(crate) fn cx(&self) -> Cx<'_> {
        match self {
            Within::Run(cx) => cx.clone(),
            Within::Kept(entered) => Cx {
                q: Rc::new(entered.shared.query(
                    &entered.context,
                    entered.p,
                    entered.program.clone(),
                )),
                focus: None,
                env: Env::default(),
                scope: None,
                xpath1: None,
                collation: None,
            },
        }
    }
}

impl<'a> Cx<'a> {
    /// This context with tables of its own where the run keeps what it
    /// knows by the address of an operator ([`Shared::reads_size`],
    /// [`crate::keyed`]), for code that does not belong to the run: an
    /// inline function of a run that is gone. Its operators live as long
    /// as the function item does, which may be shorter than the run, and
    /// another function's operators may then take their places.
    pub(crate) fn apart(&self) -> Cx<'a> {
        let q = &self.q;
        let shared = Shared {
            reads_size: Rc::default(),
            ..q.shared.clone()
        };
        Cx {
            q: Rc::new(Query {
                ctx: q.ctx,
                globals: Rc::clone(&q.globals),
                known: Arc::clone(&q.known),
                keyed: Rc::default(),
                functions: Arc::clone(&q.functions),
                facts: Arc::clone(&q.facts),
                scope: Arc::clone(&q.scope),
                base_uri: q.base_uri.clone(),
                collation: q.collation.clone(),
                collations: Arc::clone(&q.collations),
                context_item: Rc::clone(&q.context_item),
                run_context_item: Arc::clone(&q.run_context_item),
                evaluating: Rc::clone(&q.evaluating),
                program: q.program,
                given: Rc::clone(&q.given),
                lookup: Rc::clone(&q.lookup),
                shared,
            }),
            ..self.clone()
        }
    }
}

/// The program at `home`, to call into.
///
/// A program of another run can be called into while that run is kept
/// ([`crate::evaluate_kept`]), from any thread. The call then runs inside
/// the kept run: with its dynamic context, the values of its variables as
/// they are, and the thread's count of nested calls there going on from
/// the caller's.
///
/// # Errors
/// `XPTY0004` for a program of a run that is not kept: its programs, with
/// their functions and the values of their variables, are gone or out of
/// reach, and the number would find a program of this run in their
/// place. The caller's stop errors, before a kept run is entered.
pub(crate) fn in_program<'a>(home: Home, cx: &Cx<'a>, span: Span) -> R<Within<'a>> {
    if home.is(cx) {
        return Ok(Within::Run(cx.clone()));
    }
    let other_query = || {
        DynamicError::w3c(
            "XPTY0004",
            "the function item belongs to another query",
            span,
        )
    };
    if !home.is_of_run(cx) {
        let kept = kept(home.run).ok_or_else(other_query)?;
        // The kept run records nothing for a divided loop of this one:
        // a turn that runs apart goes into it where one thread would.
        cx.q.come_to_front(span)?;
        let (shared, context) = kept.here();
        let program = shared.program(home.program).ok_or_else(other_query)?;
        // The kept run has a context of its own, and with it a stop
        // signal of its own, which the caller's host may not hold.
        cx.q.ctx.interrupt.check(span)?;
        let depth = shared.depth.get();
        shared.depth.set(depth.max(cx.q.depth.get()));
        let using = shared.helpers().enter();
        return Ok(Within::Kept(Entered {
            _kept: kept,
            shared,
            context,
            program,
            p: home.program,
            depth,
            _using: using,
        }));
    }
    let program = cx.q.program(home.program).ok_or_else(other_query)?;
    Ok(Within::Run(Cx {
        q: Rc::new(cx.q.view(home.program, program)),
        focus: None,
        env: Env::default(),
        scope: None,
        xpath1: None,
        collation: None,
    }))
}

/// The initial context item of a query with `declare context item`
/// (XQuery 3.1, section 4.17): the declared value, or the host's item for
/// an `external` declaration, or its default when the host gives none. It
/// must match the type every declaration names. The value is computed
/// with no context item, so an expression that needs one raises
/// `XPDY0002`.
fn initial_context_item(decl: &ContextItemDecl, cx: &Cx<'_>, span: Span) -> R<Option<Item>> {
    let host = if decl.external {
        cx.q.host_item().cloned()
    } else {
        None
    };
    let from_host = host.is_some();
    let item = match (host, &decl.value) {
        (Some(item), _) => Some(item),
        (None, Some(value)) => {
            let mut items = values(value, cx)?;
            if items.len() != 1 {
                return Err(type_error(
                    format!(
                        "the declared context item must be one item, not {}",
                        items.len()
                    ),
                    value.span,
                ));
            }
            items.pop()
        }
        (None, None) => None,
    };
    if let Some(item) = &item {
        if !decl.types.iter().all(|t| matches_item(item, t)) {
            let message = "the context item does not match its declared type";
            // A loaded module's caller gave the wrong item (F&O 3.1,
            // section 16.3.2).
            if from_host && cx.q.externals().is_some() {
                return Err(DynamicError::w3c("FOQM0005", message, span));
            }
            return Err(type_error(message, span));
        }
    }
    Ok(item)
}

fn fail<'a>(e: DynamicError) -> Items<'a> {
    Box::new(iter::once(Err(e)))
}

fn one<'a>(item: Item) -> Items<'a> {
    Box::new(iter::once(Ok(item)))
}

fn empty<'a>() -> Items<'a> {
    Box::new(iter::empty())
}

/// The value of `op`, if it is one the host reads as the query comes to
/// it ([`LateItems`]): the nodes of a scan from a document function, or a
/// call of `fn:collection`. Only a call the host can know before the
/// query runs is asked about, whose argument is a literal or an external
/// variable: anything else would be computed here and once more by the
/// call.
pub(crate) fn late(op: &Op, cx: &Cx<'_>) -> Option<Arc<dyn LateItems>> {
    match &op.kind {
        OpKind::IndexScan {
            id,
            source: Some(_),
            ..
        } => cx.ctx().index.as_ref()?.scan_late(*id),
        OpKind::Call { function, args }
            if function.namespace == urdr_xq_functions::Namespace::Fn
                && function.local == "collection"
                && args
                    .iter()
                    .all(|a| matches!(a.kind, OpKind::Literal(_) | OpKind::Variable { .. })) =>
        {
            let args = args
                .iter()
                .map(|a| values(a, cx))
                .collect::<R<Vec<_>>>()
                .ok()?;
            crate::documents::collection_late(&args, cx, op.span)
        }
        _ => None,
    }
}

/// The nodes of `items`, one after the other: each document is let go
/// when the next is asked for, as far as this is concerned.
fn late_items<'a>(items: Arc<dyn LateItems>, ctx: &'a DynamicContext, span: Span) -> Items<'a> {
    /// How many nodes of one document are worked out at a time: few at
    /// first, as whoever takes them may stop soon.
    const FIRST: usize = 16;
    const MOST: usize = 1024;
    let (mut at, mut most) = (0usize, FIRST);
    let mut ready = Vec::new().into_iter();
    let mut failed = false;
    Box::new(iter::from_fn(move || {
        if failed {
            return None;
        }
        // Scanned nodes are visited nodes too: each is a chance to stop.
        let next = ctx.interrupt.check(span).and_then(|()| {
            if let Some(node) = ready.next() {
                return Ok(Some(Item::Node(node)));
            }
            if at >= items.len() {
                return Ok(None);
            }
            ready = items
                .read(at, most)
                .map_err(|mut e| {
                    e.span = span;
                    e
                })?
                .into_iter();
            at += ready.len();
            most = (most * 4).min(MOST);
            Ok(ready.next().map(Item::Node))
        });
        failed = next.is_err();
        next.transpose()
    }))
}

fn from_vec<'a>(items: Vec<Item>) -> Items<'a> {
    Box::new(items.into_iter().map(Ok))
}

/// The empty result of an updating expression, or its error.
fn vacuous<'a>(r: R<()>) -> Items<'a> {
    match r {
        Ok(()) => empty(),
        Err(e) => fail(e),
    }
}

fn result<'a>(r: R<Vec<Item>>) -> Items<'a> {
    match r {
        Ok(v) => from_vec(v),
        Err(e) => fail(e),
    }
}

pub(crate) fn absent(span: Span) -> DynamicError {
    DynamicError::w3c("XPDY0002", "the context item is absent", span)
}

pub(crate) fn type_error(message: impl Into<String>, span: Span) -> DynamicError {
    DynamicError::w3c("XPTY0004", message, span)
}

/// A data model error raised by the expression at `span`. `NIMP0001`
/// from a library marks a feature that is not implemented yet.
pub(crate) fn xdm_error(e: &urdr_xdm::XdmError, span: Span) -> DynamicError {
    if e.code() == "NIMP0001" {
        DynamicError {
            namespace: crate::URDR_NAMESPACE,
            code: "NIMP0001",
            message: e.message().to_owned(),
            span,
            raised: None,
            global: false,
            module: None,
        }
    } else {
        DynamicError::from_xdm(e, span)
    }
}

pub(crate) fn context_node(focus: Option<&Focus>, span: Span) -> R<NodeHandle> {
    match focus.map(|f| &f.item) {
        None => Err(absent(span)),
        Some(Item::Node(n)) => Ok(n.clone()),
        Some(_) => Err(DynamicError::w3c(
            "XPTY0020",
            "the context item of an axis step is not a node",
            span,
        )),
    }
}

/// Evaluates `op` to a vector.
///
/// The items count against the query's memory limit while they are
/// collected, so a runaway value stops the query instead of the process.
pub(crate) fn values(op: &Op, cx: &Cx<'_>) -> R<Vec<Item>> {
    collect(eval(op, cx.clone()), cx.ctx(), op.span).map(|(v, _)| v)
}

/// The value of an operator, held without a list when it is no item or
/// one ([`few`]).
pub(crate) enum Few {
    /// The empty sequence.
    None,
    /// One item.
    One(Item),
    /// Two items or more.
    Many(Vec<Item>),
}

impl Few {
    /// The items as a list.
    pub(crate) fn into_vec(self) -> Vec<Item> {
        match self {
            Few::None => Vec::new(),
            Few::One(item) => vec![item],
            Few::Many(v) => v,
        }
    }
}

impl From<Vec<Item>> for Few {
    fn from(mut items: Vec<Item>) -> Few {
        match (items.len(), items.pop()) {
            (1, Some(item)) => Few::One(item),
            (_, Some(last)) => {
                items.push(last);
                Few::Many(items)
            }
            (_, None) => Few::None,
        }
    }
}

impl From<Sequence> for Few {
    fn from(sequence: Sequence) -> Few {
        match sequence.as_slice() {
            [] => Few::None,
            [item] => Few::One(item.clone()),
            items => Few::Many(items.to_vec()),
        }
    }
}

impl From<Few> for Sequence {
    fn from(few: Few) -> Sequence {
        match few {
            Few::None => Sequence::empty(),
            Few::One(item) => Sequence::one(item),
            Few::Many(v) => Sequence::from(v),
        }
    }
}

/// [`values`] without a list for no item or one: most values are that
/// short, and a list costs an allocation that a caller who wants a
/// sequence drops at once. What is evaluated, the errors, and how the
/// items count against the memory limit are those of [`values`].
///
/// No stream is made either where the value is at hand without one: an
/// operator of [`single`] gives its item, and an operator whose value is
/// the value of one of its parts (a conditional, the body of `try`, the
/// code of a module) asks that part the same way, so a single value at
/// the end of such a chain comes back as it is. [`eval`] gives each of
/// them a boxed iterator, at every link of the chain.
pub(crate) fn few(op: &Op, cx: &Cx<'_>) -> R<Few> {
    few_unless(false, op, cx)
}

/// [`few`] for a caller that has asked [`single`] for the value of `op`
/// itself and got no answer, so that it is not asked twice.
pub(crate) fn few_asked(op: &Op, cx: &Cx<'_>) -> R<Few> {
    few_unless(true, op, cx)
}

/// [`few`]; `asked` says that [`single`] gave no answer for `op` itself.
fn few_unless(asked: bool, op: &Op, cx: &Cx<'_>) -> R<Few> {
    match &op.kind {
        // The value of the branch taken is the value of the whole.
        OpKind::If {
            cond,
            then,
            otherwise,
        } => few(if truth(cond, cx)? { then } else { otherwise }, cx),
        OpKind::Program { body, .. } => few(body, cx),
        OpKind::Scope { scope, body } => few_in_scope(scope, body, cx),
        OpKind::TryCatch { body, catches } => match few(body, cx) {
            Err(e) => collect_few(caught(e, catches, cx.clone()), cx.ctx(), op.span),
            value => value,
        },
        _ => few_of(asked, op, cx),
    }
}

/// [`few`] for the code of a library module, as [`eval`] evaluates an
/// [`OpKind::Scope`]: an error that leaves it is marked with the module.
#[inline(never)]
fn few_in_scope(scope: &Arc<StaticScope>, body: &Op, cx: &Cx<'_>) -> R<Few> {
    let inner = Cx {
        scope: Some(Arc::clone(scope)),
        ..cx.clone()
    };
    few(body, &inner).map_err(|e| e.raised_in(scope.module.as_ref()))
}

/// [`few`] for an operator that passes no other's value on: its one item
/// if [`single`] has it, counted against the memory limit as an item
/// collected from a stream is, or its stream collected.
#[inline(never)]
fn few_of(asked: bool, op: &Op, cx: &Cx<'_>) -> R<Few> {
    if !asked
        && may_be_single(op)
        && let Some(value) = single(op, cx)
    {
        return Ok(match value? {
            None => Few::None,
            Some(item) => {
                let _held = cx.ctx().interrupt.reserve(item_size(&item), op.span)?;
                Few::One(item)
            }
        });
    }
    // The loop is a function of its own, as `collect` is for `values`:
    // while the operator is evaluated, which is where calls nest, only
    // this small frame is on the stack.
    collect_few(eval(op, cx.clone()), cx.ctx(), op.span)
}

/// [`collect`] for [`few`].
fn collect_few(mut items: Items<'_>, ctx: &DynamicContext, span: Span) -> R<Few> {
    let mut held = reservation(&mut items, ctx, span)?;
    let mut one = None;
    let mut out = Vec::new();
    for item in items {
        let item = item?;
        held.grow(item_size(&item), span)?;
        if !out.is_empty() {
            out.push(item);
        } else if let Some(first) = one.take() {
            out.extend([first, item]);
        } else {
            one = Some(item);
        }
    }
    Ok(match one {
        Some(item) => Few::One(item),
        None if out.is_empty() => Few::None,
        None => Few::Many(out),
    })
}

/// The value of an operator that gives at most one item, computed
/// directly: [`eval`] answers every operator with a boxed iterator, which
/// costs an allocation each time, and a loop body such as `$i + 1` asks
/// for three values.
///
/// `None` for every other operator, for a variable bound to more than
/// one item, and for a call of a declared function that may give several
/// items; nothing was evaluated then, and the caller asks [`eval`].
/// What is computed, in which order, and the errors raised are those of
/// [`eval`], which shares the code of each operator listed here.
pub(crate) fn single(op: &Op, cx: &Cx<'_>) -> Option<R<Option<Item>>> {
    let span = op.span;
    Some(match &op.kind {
        OpKind::Empty => Ok(None),
        OpKind::Literal(v) => Ok(Some(Item::Atomic(v.clone()))),
        // An unbound variable is reported by `eval`.
        OpKind::LocalVariable(v) => match cx.env.get(v.id)?.as_slice() {
            [] => Ok(None),
            [item] => Ok(Some(item.clone())),
            _ => return None,
        },
        OpKind::ContextItem => match &cx.focus {
            Some(f) => Ok(Some(f.item.clone())),
            None => Err(absent(span)),
        },
        OpKind::Arithmetic { op: o, lhs, rhs } => {
            arithmetic(*o, lhs, rhs, cx, span).map(|v| v.map(Item::Atomic))
        }
        OpKind::Unary { negate, operand } => {
            unary(*negate, operand, cx, span).map(|v| v.map(Item::Atomic))
        }
        OpKind::UserCall { function, args } => return single_call(*function, args, cx, span),
        OpKind::Call { function, args } => {
            return crate::functions::library_single(function, args, cx, span);
        }
        _ => return single_more(op, cx),
    })
}

/// [`single`] for the operators that are not the small ones of a loop
/// body: those that always give one boolean or none, a map constructor,
/// a concatenation, the position and the size of the focus, and a global
/// variable bound to one item or none. Kept out of `single`, which runs
/// on every turn of a loop and stays small.
#[inline(never)]
fn single_more(op: &Op, cx: &Cx<'_>) -> Option<R<Option<Item>>> {
    let span = op.span;
    let boolean = |b: bool| Some(Item::Atomic(AtomicValue::boolean(b)));
    Some(match &op.kind {
        OpKind::GeneralComparison { op: c, lhs, rhs } => {
            general_comparison(*c, lhs, rhs, cx, span).map(boolean)
        }
        OpKind::ValueComparison { op: c, lhs, rhs } => {
            value_comparison(*c, lhs, rhs, cx, span).map(|b| b.and_then(boolean))
        }
        OpKind::NodeComparison { op: o, lhs, rhs } => {
            node_comparison(*o, lhs, rhs, cx, span).map(|b| b.and_then(boolean))
        }
        OpKind::And(..) | OpKind::Or(..) => truth(op, cx).map(boolean),
        OpKind::Quantified {
            every,
            bindings,
            satisfies,
        } => quantified(*every, bindings, satisfies, cx).map(boolean),
        OpKind::InstanceOf { input, ty } => instance_of(input, ty, cx).map(boolean),
        OpKind::Concat(parts) => {
            concat(parts, cx).map(|s| Some(Item::Atomic(AtomicValue::string(s))))
        }
        OpKind::MapConstructor(entries) => crate::functions::map_constructor(entries, cx).map(Some),
        OpKind::Position | OpKind::Last => positional(op, cx).map(Some),
        // The global's value is computed once and kept, so asking for it
        // here and again in `eval`, when it has more than one item,
        // computes nothing twice.
        OpKind::Variable { name, source } => match global_sequence(name, source, cx, span) {
            Ok(value) => match value.as_slice() {
                [] => Ok(None),
                [item] => Ok(Some(item.clone())),
                _ => return None,
            },
            Err(e) => Err(e),
        },
        _ => return None,
    })
}

/// `position()` and `last()`.
fn positional(op: &Op, cx: &Cx<'_>) -> R<Item> {
    let span = op.span;
    let Some(f) = &cx.focus else {
        return Err(absent(span));
    };
    let n = match op.kind {
        OpKind::Position => f.position,
        _ => f.size.ok_or_else(|| {
            DynamicError::w3c("XPDY0002", "the context size is not known here", span)
        })?,
    };
    Ok(Item::Atomic(AtomicValue::integer(
        i64::try_from(n).unwrap_or(i64::MAX),
    )))
}

/// A call that [`streamed_call`] answers with one item from what is at
/// hand: `fn:not` and `fn:boolean`, which ask the truth of their
/// argument, and `fn:exists`, `fn:empty` and `fn:count` of a local
/// variable, whose value says so without being read. `None`, with
/// nothing evaluated, for every other call, and in XPath 1.0
/// compatibility mode, which leaves every call to the general way.
pub(crate) fn call_at_hand(
    function: &urdr_xq_functions::BuiltinFunction,
    args: &[Op],
    cx: &Cx<'_>,
    span: Span,
) -> Option<R<Option<Item>>> {
    let [input] = args else {
        return None;
    };
    if function.namespace != urdr_xq_functions::Namespace::Fn || cx.xpath1() {
        return None;
    }
    let item = match function.local {
        "not" | "boolean" => {
            return Some(truth_at(input, cx, span).map(|b| {
                Some(Item::Atomic(AtomicValue::boolean(
                    b == (function.local == "boolean"),
                )))
            }));
        }
        "exists" | "empty" | "count" => {
            let OpKind::LocalVariable(v) = &input.kind else {
                return None;
            };
            let value = cx.env.get(v.id)?;
            match function.local {
                "count" => AtomicValue::integer(i64::try_from(value.len()).unwrap_or(i64::MAX)),
                local => AtomicValue::boolean(value.is_empty() == (local == "empty")),
            }
        }
        _ => return None,
    };
    Some(Ok(Some(Item::Atomic(item))))
}

/// What a node constructor gives: its node, and after it the maps that
/// rose out of an element's content
/// ([`urdr_xq_plan::StaticScope::rising_maps`]). Kept out of `eval`: what
/// `eval` holds is on the stack at every level of nested calls, and the
/// list of risen maps is one thing more to hold.
#[inline(never)]
fn constructed<'a>(op: &Op, cx: &Cx<'_>) -> Items<'a> {
    let mut risen = Vec::new();
    match crate::construct::construct(op, cx, &mut risen) {
        Ok(Some(node)) if risen.is_empty() => one(node),
        Ok(Some(node)) => from_vec(std::iter::once(node).chain(risen).collect()),
        Ok(None) => empty(),
        Err(e) => fail(e),
    }
}

/// [`single`] for a call of a declared function: its one item or none,
/// when the function can give no more. Kept out of `single` itself, whose
/// other operators are small and run on every turn of a loop: with the
/// call written there, `for $i in 1 to N return $i + 1` took 8% longer.
#[inline(never)]
fn single_call(function: usize, args: &[Op], cx: &Cx<'_>, span: Span) -> Option<R<Option<Item>>> {
    if !gives_at_most_one(cx.q.functions.get(function)?) {
        return None;
    }
    Some(
        declared_call(function, args, cx, span).and_then(|returned| {
            use crate::functions::Returned;
            match returned {
                Returned::Single(item) => Ok(item),
                Returned::List(items) => {
                    let mut items = items.into_iter();
                    match (items.next(), items.next()) {
                        (item, None) => Ok(item),
                        _ => Err(type_error(
                            "the function gave more than the one item of its type",
                            span,
                        )),
                    }
                }
            }
        }),
    )
}

/// Whether a declared function gives at most one item whatever it is
/// called with: its declared result type says so, which the call checks,
/// or its body is an operator that never gives more. A call of such a
/// function is one of the values [`single`] computes.
pub(crate) fn gives_at_most_one(f: &urdr_xq_plan::UserFunction) -> bool {
    if f.updating {
        return false;
    }
    match &f.ret {
        Some(ty) => {
            ty.item.is_none()
                || matches!(
                    ty.occurrence,
                    urdr_xq_plan::Occurrence::One | urdr_xq_plan::Occurrence::Optional
                )
        }
        None => f.body.as_ref().is_some_and(|body| {
            matches!(
                body.kind,
                OpKind::Empty
                    | OpKind::Literal(_)
                    | OpKind::Arithmetic { .. }
                    | OpKind::Unary { .. }
            )
        }),
    }
}

/// Calls the declared function number `function`: the arguments in
/// order, each computed before the body runs.
fn declared_call(
    function: usize,
    args: &[Op],
    cx: &Cx<'_>,
    span: Span,
) -> R<crate::functions::Returned> {
    let args = args
        .iter()
        .map(|a| argument(a, cx))
        .collect::<R<Vec<_>>>()?;
    crate::functions::call_declared(function, args, cx, span)
}

/// The effective boolean value of `op` (XPath 3.1, section 2.4.3),
/// without a stream of items where the operator has none to give: a
/// comparison, `and` and `or` give one boolean, a step is true once it
/// finds a node, the operators of [`single`] give one item, and `fn:not`
/// and `fn:boolean` ask the same of their argument. What is computed, in
/// which order, and the errors raised are those of [`ebv`] over [`eval`].
pub(crate) fn truth(op: &Op, cx: &Cx<'_>) -> R<bool> {
    truth_at(op, cx, op.span)
}

/// [`truth`], with the place to name when the value of `op` has no
/// effective boolean value: `op` itself, or the call of `fn:not` or
/// `fn:boolean` that asks. Errors of `op`'s own keep their places.
pub(crate) fn truth_at(op: &Op, cx: &Cx<'_>, at: Span) -> R<bool> {
    let span = op.span;
    match &op.kind {
        OpKind::GeneralComparison { op: c, lhs, rhs } => general_comparison(*c, lhs, rhs, cx, span),
        // No value on one side gives the empty sequence, which is false.
        OpKind::ValueComparison { op: c, lhs, rhs } => {
            Ok(value_comparison(*c, lhs, rhs, cx, span)?.unwrap_or(false))
        }
        OpKind::And(a, b) => Ok(truth(a, cx)? && truth(b, cx)?),
        OpKind::Or(a, b) => Ok(truth(a, cx)? || truth(b, cx)?),
        OpKind::Call { function, args } if asks_truth(function, args, cx) => {
            Ok(truth_at(&args[0], cx, span)? == (function.local == "boolean"))
        }
        OpKind::Call { function, args } => match holds_items(function, args, cx) {
            Some(answer) => Ok(answer),
            // A call that gives one item, such as `contains($a, $b)`.
            None => match single(op, cx) {
                Some(value) => match value? {
                    None => Ok(false),
                    Some(item) => item_truth(&item, at),
                },
                None => ebv(eval(op, cx.clone()), at),
            },
        },
        // What a declared function returned, without a stream for it.
        OpKind::UserCall { function, args } => match single_call(*function, args, cx, span) {
            Some(value) => match value? {
                None => Ok(false),
                Some(item) => item_truth(&item, at),
            },
            None => {
                use crate::functions::Returned;
                match declared_call(*function, args, cx, span)? {
                    Returned::Single(None) => Ok(false),
                    Returned::Single(Some(item)) => item_truth(&item, at),
                    Returned::List(items) => ebv(from_vec(items), at),
                }
            }
        },
        OpKind::InstanceOf { input, ty } => instance_of(input, ty, cx),
        // The value of the branch taken is the value of the whole.
        OpKind::If {
            cond,
            then,
            otherwise,
        } => truth_at(if truth(cond, cx)? { then } else { otherwise }, cx, at),
        OpKind::AxisStep {
            axis,
            test,
            predicates,
        } if finds_first(*axis, predicates) => {
            let node = context_node(cx.focus.as_ref(), span)?;
            step_exists(&node, *axis, test, cx.ctx(), span)
        }
        _ => {
            if may_be_single(op)
                && let Some(value) = single(op, cx)
            {
                return match value? {
                    None => Ok(false),
                    Some(item) => item_truth(&item, at),
                };
            }
            ebv(eval(op, cx.clone()), at)
        }
    }
}

/// Whether a call is `fn:not` or `fn:boolean`: the effective boolean value
/// of the argument, or its opposite. The argument is read as far as a
/// condition reads it (a node first is true whatever follows), where a
/// built-in function is otherwise given its arguments whole. XPath 1.0
/// compatibility mode leaves every call to the general way.
fn asks_truth(function: &urdr_xq_functions::BuiltinFunction, args: &[Op], cx: &Cx<'_>) -> bool {
    function.namespace == urdr_xq_functions::Namespace::Fn
        && args.len() == 1
        && matches!(function.local, "not" | "boolean")
        && !cx.xpath1()
}

/// `fn:exists($v)` and `fn:empty($v)` of a local variable: its value is
/// at hand, and says so without a stream. `None` for every other call,
/// and in XPath 1.0 compatibility mode, which leaves every call to the
/// general way.
fn holds_items(
    function: &urdr_xq_functions::BuiltinFunction,
    args: &[Op],
    cx: &Cx<'_>,
) -> Option<bool> {
    let [
        Op {
            kind: OpKind::LocalVariable(v),
            ..
        },
    ] = args
    else {
        return None;
    };
    if function.namespace != urdr_xq_functions::Namespace::Fn
        || !matches!(function.local, "exists" | "empty")
        || cx.xpath1()
    {
        return None;
    }
    let value = cx.env.get(v.id)?;
    Some(value.is_empty() == (function.local == "empty"))
}

/// `input instance of ty`. The value of a local variable and the context
/// item are looked at where they are, without a copy in a list.
pub(crate) fn instance_of(input: &Op, ty: &SeqType, cx: &Cx<'_>) -> R<bool> {
    match &input.kind {
        OpKind::LocalVariable(v) => {
            if let Some(value) = cx.env.get(v.id) {
                return Ok(matches_type(value.as_slice(), ty));
            }
        }
        OpKind::ContextItem => {
            if let Some(f) = &cx.focus {
                return Ok(matches_type(std::slice::from_ref(&f.item), ty));
            }
        }
        _ => {}
    }
    values(input, cx).map(|v| matches_type(&v, ty))
}

/// Whether `op` never gives a number: always one boolean, or only nodes.
/// As a predicate it then keeps or drops an item by its effective boolean
/// value alone, whatever the position, and a filter asks [`truth`].
///
/// Asked each time a filter starts, so it looks at the kind and no
/// further: of the built-in functions that give a boolean
/// ([`OpKind::is_boolean`] knows them all, at a comparison of names
/// each) only the two [`truth`] answers for are counted.
pub(crate) fn never_a_number(op: &Op) -> bool {
    match &op.kind {
        OpKind::GeneralComparison { .. }
        | OpKind::ValueComparison { .. }
        | OpKind::And(..)
        | OpKind::Or(..)
        | OpKind::Quantified { .. }
        | OpKind::InstanceOf { .. }
        | OpKind::NodeComparison { .. }
        | OpKind::AxisStep { .. }
        | OpKind::Root => true,
        OpKind::Path { step, .. } => never_a_number_step(step),
        OpKind::Call { function, args } => {
            function.namespace == urdr_xq_functions::Namespace::Fn
                && args.len() == 1
                && matches!(function.local, "not" | "boolean")
        }
        _ => false,
    }
}

/// Whether the last step of a path gives only nodes.
fn never_a_number_step(step: &Op) -> bool {
    match &step.kind {
        OpKind::AxisStep { .. } | OpKind::Root => true,
        OpKind::Path { step, .. } => never_a_number_step(step),
        _ => false,
    }
}

/// Whether a step's truth is known at the first node that passes its
/// test, reading the axis no further: a forward step without predicates.
/// A reverse step is collected whole before its first node is given.
fn finds_first(axis: Axis, predicates: &[Op]) -> bool {
    predicates.is_empty() && !axis.is_reverse()
}

/// Whether `axis` from `node` holds a node that passes `test`. Every node
/// visited is a chance to stop the query, as in [`axis_step_counted`].
fn step_exists(
    node: &NodeHandle,
    axis: Axis,
    test: &NodeTest,
    ctx: &DynamicContext,
    span: Span,
) -> R<bool> {
    if let Some(found) = axis::scan(node, axis, test) {
        for n in found {
            ctx.interrupt.check(span)?;
            if n.is_some() {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    for n in axis::axis(node, axis) {
        ctx.interrupt.check(span)?;
        if matches(&n, test) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether [`single`] may answer for `op`: it never does for an operator
/// of another kind. A loop asks this once instead of asking `single` on
/// every turn.
pub(crate) fn may_be_single(op: &Op) -> bool {
    matches!(
        op.kind,
        OpKind::Empty
            | OpKind::Literal(_)
            | OpKind::LocalVariable(_)
            | OpKind::ContextItem
            | OpKind::Arithmetic { .. }
            | OpKind::Unary { .. }
            | OpKind::UserCall { .. }
            | OpKind::Call { .. }
            | OpKind::GeneralComparison { .. }
            | OpKind::ValueComparison { .. }
            | OpKind::NodeComparison { .. }
            | OpKind::And(..)
            | OpKind::Or(..)
            | OpKind::Quantified { .. }
            | OpKind::InstanceOf { .. }
            | OpKind::Concat(_)
            | OpKind::MapConstructor(_)
            | OpKind::Position
            | OpKind::Last
            | OpKind::Variable { .. }
    )
}

/// The value of the two commonest operands, a literal and a variable
/// bound to one atomic value, without an item in between. `None` for
/// anything else.
fn atom_at_hand(op: &Op, cx: &Cx<'_>) -> Option<AtomicValue> {
    match &op.kind {
        OpKind::Literal(v) => Some(v.clone()),
        OpKind::LocalVariable(v) => match cx.env.get(v.id)?.as_slice() {
            [Item::Atomic(a)] => Some(a.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// The single atomic value of the operand `op`, if any; more than one is
/// an error.
pub(crate) fn operand_atom(op: &Op, cx: &Cx<'_>) -> R<Option<AtomicValue>> {
    // The two commonest operands, without an item in between: written
    // out here, where a call of `atom_at_hand` costs a loop turn 2%.
    match &op.kind {
        OpKind::Literal(v) => return Ok(Some(v.clone())),
        OpKind::LocalVariable(v) => {
            if let Some([Item::Atomic(a)]) = cx.env.get(v.id).map(Sequence::as_slice) {
                return Ok(Some(a.clone()));
            }
        }
        _ => {}
    }
    match single(op, cx) {
        Some(value) => match value? {
            None => Ok(None),
            Some(Item::Atomic(a)) => Ok(Some(a)),
            // A node or an array may hold any number of values.
            Some(item) => single_atom(one(item), op.span),
        },
        None => single_atom(eval(op, cx.clone()), op.span),
    }
}

#[allow(clippy::too_many_lines)] // One arm per operator.
pub(crate) fn eval<'a>(op: &'a Op, cx: Cx<'a>) -> Items<'a> {
    let span = op.span;
    let ctx = cx.ctx();
    match &op.kind {
        OpKind::Empty => empty(),
        OpKind::Literal(v) => one(Item::Atomic(v.clone())),
        OpKind::Sequence(ops) => Box::new(ops.iter().flat_map(move |o| eval(o, cx.clone()))),
        OpKind::ContextItem => match cx.focus {
            Some(f) => one(f.item),
            None => fail(absent(span)),
        },
        OpKind::Position | OpKind::Last => match positional(op, &cx) {
            Ok(item) => one(item),
            Err(e) => fail(e),
        },
        OpKind::Call { function, args } => match streamed_call(function, args, &cx, span) {
            Some(items) => items,
            None if let Some(items) = late(op, &cx) => late_items(items, ctx, span),
            None => match call(function, args, &cx, span) {
                Ok(Few::None) => empty(),
                Ok(Few::One(item)) => one(item),
                Ok(Few::Many(items)) => from_vec(items),
                Err(e) => fail(e),
            },
        },
        OpKind::Program { body, .. } => eval(body, cx),
        OpKind::FtContains {
            expr,
            selection,
            ignore,
        } => boolean(crate::xqft::contains(
            expr,
            selection,
            ignore.as_deref(),
            &cx,
            span,
        )),
        OpKind::FtScore(e) => {
            result(crate::xqft::score(e, &cx).map(|s| vec![Item::Atomic(AtomicValue::double(s))]))
        }
        // An error leaving a module's code is marked with the module, so
        // the host can say where its span is.
        OpKind::Scope { scope, body } => Box::new(
            eval(
                body,
                Cx {
                    scope: Some(Arc::clone(scope)),
                    ..cx
                },
            )
            .map(|r| r.map_err(|e| e.raised_in(scope.module.as_ref()))),
        ),
        OpKind::Compat { xpath1, body } => eval(
            body,
            Cx {
                xpath1: Some(*xpath1),
                ..cx
            },
        ),
        OpKind::Collation { uri, body } => {
            let collation = match collation_named(uri.as_deref(), &cx, span) {
                Ok(c) => c,
                Err(e) => return fail(e),
            };
            eval(
                body,
                Cx {
                    collation: Some(collation),
                    ..cx
                },
            )
        }
        OpKind::UserCall { function, args } => {
            use crate::functions::Returned;
            match declared_call(*function, args, &cx, span) {
                Ok(Returned::Single(None)) => empty(),
                Ok(Returned::Single(Some(item))) => one(item),
                Ok(Returned::List(items)) => from_vec(items),
                Err(e) => fail(e),
            }
        }
        OpKind::FunctionRef(r) => one(crate::functions::reference(r.clone(), &cx)),
        OpKind::InlineFunction(f) => one(crate::functions::closure(f, &cx)),
        OpKind::MapConstructor(entries) => match crate::functions::map_constructor(entries, &cx) {
            Ok(map) => one(map),
            Err(e) => fail(e),
        },
        OpKind::ArrayConstructor { members, curly } => {
            result(crate::functions::array_constructor(members, *curly, &cx))
        }
        OpKind::Lookup { base, key } => {
            let bases = match base {
                Some(b) => values(b, &cx),
                None => match &cx.focus {
                    Some(f) => Ok(vec![f.item.clone()]),
                    None => Err(absent(span)),
                },
            };
            result(bases.and_then(|b| crate::functions::lookup(&b, key, &cx, span)))
        }
        OpKind::DynamicCall { function, args } => {
            result(crate::functions::dynamic_call(function, args, &cx, span))
        }
        OpKind::Insert {
            source,
            position,
            target,
            copy,
        } => vacuous(crate::update::insert(
            source, *position, target, *copy, &cx, span,
        )),
        OpKind::Delete(target) => vacuous(crate::update::delete(target, &cx)),
        OpKind::ReplaceNode {
            target,
            replacement,
            copy,
        } => vacuous(crate::update::replace_node(
            target,
            replacement,
            *copy,
            &cx,
            span,
        )),
        OpKind::ReplaceValue { target, value } => {
            vacuous(crate::update::replace_value(target, value, &cx, span))
        }
        OpKind::Rename {
            target,
            name,
            namespaces,
            copy,
        } => vacuous(crate::update::rename(
            target, name, namespaces, *copy, &cx, span,
        )),
        OpKind::CopyModify {
            copies,
            modify,
            ret,
            copy,
        } => match crate::update::copy_modify(copies, modify, *copy, &cx, span) {
            Ok(env) => eval(ret, cx.with_env(env)),
            Err(e) => fail(e),
        },
        OpKind::TransformWith { base, modify, copy } => result(crate::update::transform_with(
            base, modify, *copy, &cx, span,
        )),
        OpKind::InvokeUpdating { function, args } => {
            result(crate::update::invoke_updating(function, args, &cx, span))
        }
        OpKind::Put { node, uri } => vacuous(crate::update::put(node, uri, &cx, span)),
        OpKind::DeleteDocument { uri } => vacuous(crate::update::delete_document(uri, &cx, span)),
        OpKind::RenameDocument { uri, to } => {
            vacuous(crate::update::rename_document(uri, to, &cx, span))
        }
        OpKind::PartialApply { function, args } => {
            match crate::functions::partial(function, args, &cx, span) {
                Ok(f) => one(f),
                Err(e) => fail(e),
            }
        }
        OpKind::ElementConstructor { .. }
        | OpKind::AttributeConstructor { .. }
        | OpKind::DocumentConstructor { .. }
        | OpKind::TextConstructor(_)
        | OpKind::CommentConstructor(_)
        | OpKind::PiConstructor { .. }
        | OpKind::NamespaceConstructor { .. } => constructed(op, &cx),
        OpKind::Root => match context_node(cx.focus.as_ref(), span) {
            Ok(n) => {
                let root = n.root();
                if root.kind() == NodeKind::Document {
                    one(Item::Node(root))
                } else {
                    fail(DynamicError::w3c(
                        "XPDY0050",
                        "the root of the context node is not a document node",
                        span,
                    ))
                }
            }
            Err(e) => fail(e),
        },
        OpKind::IndexScan {
            id,
            source: Some(_),
            fallback,
            ..
        } => {
            if let Some(items) = late(op, &cx) {
                return late_items(items, ctx, span);
            }
            if let Some(index) = &ctx.index
                && let Some(nodes) = index.scan_source(*id)
            {
                return Box::new(
                    nodes.map(move |n| ctx.interrupt.check(span).map(|()| Item::Node(n))),
                );
            }
            eval(fallback, cx)
        }
        OpKind::FullTextScan {
            id,
            query,
            options,
            fallback,
            ..
        } => {
            if let Some(index) = &ctx.index
                && let Some(hits) = index.fulltext(*id)
            {
                let found = crate::fulltext::indexed(
                    hits.map_err(|mut e| {
                        e.span = span;
                        e
                    }),
                    query,
                    options.as_deref(),
                    &cx,
                    span,
                );
                return match found {
                    // Asking for a hit past the last tells the host, which
                    // may have given only the best few.
                    Ok((items, true)) => {
                        let id = *id;
                        let ran_out = iter::from_fn(move || {
                            index.fulltext_ran_out(id);
                            None
                        });
                        Box::new(items.into_iter().map(Ok).chain(ran_out))
                    }
                    Ok((items, false)) => from_vec(items),
                    Err(e) => fail(e),
                };
            }
            eval(fallback, cx)
        }
        OpKind::IndexScan { id, fallback, .. } | OpKind::RangeScan { id, fallback, .. } => {
            let root = match context_node(cx.focus.as_ref(), span) {
                Ok(n) => n.root(),
                Err(e) => return fail(e),
            };
            if root.kind() == NodeKind::Document
                && let Some(index) = &ctx.index
                && let Some(nodes) = index.scan(*id, &root)
            {
                // Scanned nodes are visited nodes too: each is a chance to stop.
                return Box::new(
                    nodes.map(move |n| ctx.interrupt.check(span).map(|()| Item::Node(n))),
                );
            }
            eval(fallback, cx)
        }
        OpKind::AxisStep {
            axis,
            test,
            predicates,
        } => match context_node(cx.focus.as_ref(), span) {
            Ok(n) => axis_step(&n, *axis, test, predicates, &cx, span),
            Err(e) => fail(e),
        },
        OpKind::Path { input, step } => path(input, step, cx, span),
        OpKind::Filter { input, predicate } => {
            if let Some(items) = indexed(input, predicate, &cx) {
                return items;
            }
            let work = match crate::keyed::filter(op, input, predicate, &cx) {
                crate::keyed::Answer::Found(items) => return items,
                crate::keyed::Answer::Plain => None,
                crate::keyed::Answer::Watch(work) => Some(work),
            };
            let mut items = eval(input, cx.clone());
            if let Some(work) = work {
                if computed_whole(input) {
                    work.set(usize::MAX);
                } else {
                    items = crate::keyed::counted(items, work);
                }
            }
            filter(items, predicate, cx)
        }
        OpKind::GeneralComparison { op: c, lhs, rhs } => {
            boolean(general_comparison(*c, lhs, rhs, &cx, span))
        }
        OpKind::ValueComparison { op: c, lhs, rhs } => {
            match value_comparison(*c, lhs, rhs, &cx, span) {
                Ok(Some(b)) => one(Item::Atomic(AtomicValue::boolean(b))),
                Ok(None) => empty(),
                Err(e) => fail(e),
            }
        }
        OpKind::And(..) | OpKind::Or(..) => boolean(truth(op, &cx)),
        // The global's value is shared, not copied on every reference.
        OpKind::Variable { name, source } => match global_sequence(name, source, &cx, span) {
            Ok(value) => {
                Box::new((0..value.len()).filter_map(move |i| value.get(i).cloned().map(Ok)))
            }
            Err(e) => fail(e),
        },
        OpKind::LocalVariable(v) => match cx.env.get(v.id) {
            Some(value) => {
                let value = value.clone();
                Box::new((0..value.len()).filter_map(move |i| value.get(i).cloned().map(Ok)))
            }
            None => fail(DynamicError::w3c(
                "XPST0008",
                format!("the variable {} is not bound", v.name),
                span,
            )),
        },
        OpKind::If {
            cond,
            then,
            otherwise,
        } => match truth(cond, &cx) {
            Ok(true) => eval(then, cx),
            Ok(false) => eval(otherwise, cx),
            Err(e) => fail(e),
        },
        OpKind::Flwor { clauses, ret } => crate::flwor::flwor(clauses, ret, cx),
        OpKind::Quantified {
            every,
            bindings,
            satisfies,
        } => boolean(quantified(*every, bindings, satisfies, &cx)),
        OpKind::Arithmetic { op: o, lhs, rhs } => match arithmetic(*o, lhs, rhs, &cx, span) {
            Ok(Some(v)) => one(Item::Atomic(v)),
            Ok(None) => empty(),
            Err(e) => fail(e),
        },
        OpKind::Unary { negate, operand } => match unary(*negate, operand, &cx, span) {
            Ok(Some(v)) => one(Item::Atomic(v)),
            Ok(None) => empty(),
            Err(e) => fail(e),
        },
        OpKind::Range(lhs, rhs) => range(lhs, rhs, &cx, span),
        OpKind::Concat(parts) => match concat(parts, &cx) {
            Ok(s) => one(Item::Atomic(AtomicValue::string(s))),
            Err(e) => fail(e),
        },
        OpKind::SetOperation { op: o, lhs, rhs } => result(set_operation(*o, lhs, rhs, &cx, span)),
        OpKind::NodeComparison { op: o, lhs, rhs } => {
            match node_comparison(*o, lhs, rhs, &cx, span) {
                Ok(Some(b)) => one(Item::Atomic(AtomicValue::boolean(b))),
                Ok(None) => empty(),
                Err(e) => fail(e),
            }
        }
        OpKind::SimpleMap { input, mapping } => {
            let inner = cx.clone();
            match focuses(eval(input, cx), mapping, &inner, span) {
                Ok(fs) => Box::new(fs.flat_map(move |r| -> Items<'a> {
                    match r {
                        Ok(focus) => eval(mapping, inner.with_focus(focus)),
                        Err(e) => fail(e),
                    }
                })),
                Err(e) => fail(e),
            }
        }
        OpKind::InstanceOf { input, ty } => boolean(instance_of(input, ty, &cx)),
        OpKind::TreatAs { input, ty } => match values(input, &cx) {
            Ok(v) if matches_type(&v, ty) => from_vec(v),
            Ok(_) => fail(DynamicError::w3c(
                "XPDY0050",
                "the value does not match the type of 'treat as'",
                span,
            )),
            Err(e) => fail(e),
        },
        OpKind::Cast {
            input,
            target,
            optional,
            castable,
            list: false,
            namespaces,
        } => {
            let prefixes = Prefixes(namespaces.as_deref().unwrap_or_default());
            cast(input, *target, *optional, *castable, &prefixes, &cx, span)
        }
        OpKind::Cast {
            input,
            target,
            optional,
            castable,
            list: true,
            ..
        } => match cast_list(input, *target, *optional, *castable, &cx, span) {
            Ok(items) => from_vec(items),
            Err(e) => fail(e),
        },
        OpKind::Validate {
            input,
            mode,
            schemas,
        } => match crate::validate::validate(input, mode, schemas, &cx, span) {
            Ok(items) => from_vec(items),
            Err(e) => fail(e),
        },
        OpKind::CastSchema {
            input,
            target,
            optional,
            castable,
            namespaces,
        } => match cast_schema(
            input,
            target,
            *optional,
            *castable,
            &Prefixes(namespaces),
            &cx,
            span,
        ) {
            Ok(items) => from_vec(items),
            Err(e) => fail(e),
        },
        OpKind::CastNumeric {
            input,
            optional,
            castable,
        } => cast_numeric(input, *optional, *castable, &cx, span),
        OpKind::CastError {
            input,
            optional,
            castable,
        } => match cast_error(input, *optional, *castable, &cx, span) {
            Ok(items) => from_vec(items),
            Err(e) => fail(e),
        },
        OpKind::Switch {
            operand,
            cases,
            default,
        } => switch(operand, cases, default, cx, span),
        OpKind::Typeswitch {
            operand,
            cases,
            named,
            default_var,
            default,
        } => match type_case(
            operand,
            cases,
            named.as_deref(),
            (default_var.as_ref(), default),
            &cx,
        ) {
            Ok((cx, ret)) => eval(ret, cx),
            Err(e) => fail(e),
        },
        OpKind::TryCatch { body, catches } => try_catch(body, catches, cx),
    }
}

/// The value of a global variable, computed once per query with the
/// initial context item as focus.
fn variable(name: &VarName, source: &VarSource, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    if let Some(v) = cx.q.global(name) {
        return Ok(v.iter().cloned().collect());
    }
    if cx.q.evaluating.borrow().contains(name) {
        return Err(DynamicError::w3c(
            "XQDY0054",
            format!("the value of {name} depends on itself"),
            span,
        ));
    }
    // In a turn of a divided loop the variable is computed by the turn
    // one thread would compute it in: an earlier turn may have done so
    // by the time this one has come to the front.
    cx.q.come_to_front(span)?;
    if let Some(v) = cx.q.global(name) {
        return Ok(v.iter().cloned().collect());
    }
    cx.q.evaluating.borrow_mut().push(name.clone());
    let value = global_value(name, source, cx, span);
    cx.q.evaluating.borrow_mut().pop();
    let value = value.map_err(|mut e| {
        e.global = true;
        e
    })?;
    let kept = cx.q.keep_global(name, Sequence::from(value));
    Ok(kept.iter().cloned().collect())
}

/// An argument of a call of a declared function. A variable passes its
/// sequence itself, so the items are not copied and the function sees
/// the same sequence on every call.
pub(crate) fn argument(op: &Op, cx: &Cx<'_>) -> R<Sequence> {
    match &op.kind {
        OpKind::LocalVariable(v) => match cx.env.get(v.id) {
            Some(value) => Ok(value.clone()),
            None => few(op, cx).map(Sequence::from),
        },
        OpKind::Variable { name, source } => global_sequence(name, source, cx, op.span),
        _ => {
            // One value, such as `$i + 1`, without a stream and a list.
            if may_be_single(op)
                && let Some(value) = single(op, cx)
            {
                return Ok(match value? {
                    None => Sequence::empty(),
                    Some(item) => {
                        let _held = cx
                            .ctx()
                            .interrupt
                            .reserve(crate::item_size(&item), op.span)?;
                        Sequence::one(item)
                    }
                });
            }
            argument_of(op, cx)
        }
    }
}

/// [`argument`] for an operator [`single`] gave no answer for, or was
/// not asked about. Kept out of `argument`, which every call runs for
/// each of its arguments and which stays small.
#[inline(never)]
fn argument_of(op: &Op, cx: &Cx<'_>) -> R<Sequence> {
    if may_be_single(op) {
        few_asked(op, cx).map(Sequence::from)
    } else {
        few(op, cx).map(Sequence::from)
    }
}

/// The value of a global variable as one shared sequence, computed if
/// it was not yet.
pub(crate) fn global_sequence(
    name: &VarName,
    source: &VarSource,
    cx: &Cx<'_>,
    span: Span,
) -> R<Sequence> {
    if let Some(v) = cx.q.global(name) {
        return Ok(v);
    }
    let value = variable(name, source, cx, span)?;
    Ok(cx.q.global(name).unwrap_or_else(|| Sequence::from(value)))
}

/// Computes a global variable's value and checks its type.
fn global_value(name: &VarName, source: &VarSource, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let supplied = match cx.q.externals() {
        Some(values) => values.get(name),
        None => cx.ctx().variables.get(name),
    };
    let (ty, value) = match source {
        VarSource::External { ty, default } => match (supplied, default) {
            (Some(v), _) => {
                let value: Vec<Item> = v.iter().cloned().collect();
                // A loaded module's caller gave a value of the wrong type
                // (F&O 3.1, section 16.3.2).
                if cx.q.externals().is_some()
                    && let Some(ty) = ty
                    && !matches_type(&value, ty)
                {
                    return Err(DynamicError::w3c(
                        "FOQM0005",
                        format!("the value given for {name} does not match its declared type"),
                        span,
                    ));
                }
                (ty, value)
            }
            (None, Some(d)) => (ty, values(d, &cx.initial())?),
            (None, None) => {
                return Err(DynamicError::w3c(
                    "XPDY0002",
                    format!("no value was supplied for the external variable {name}"),
                    span,
                ));
            }
        },
        VarSource::Declared { ty, value } => (ty, values(value, &cx.initial())?),
    };
    if let Some(ty) = ty {
        if !matches_type(&value, ty) {
            return Err(type_error(
                format!("the value of {name} does not match its declared type"),
                span,
            ));
        }
    }
    Ok(value)
}

/// SequenceType matching.
pub(crate) fn matches_type(items: &[Item], ty: &SeqType) -> bool {
    let Some(test) = &ty.item else {
        return items.is_empty();
    };
    ty.occurrence.allows(items.len()) && items.iter().all(|i| matches_item(i, test))
}

pub(crate) fn matches_item(item: &Item, test: &ItemTest) -> bool {
    match (test, item) {
        (ItemTest::Any, _) => true,
        (ItemTest::Atomic(t), Item::Atomic(a)) => a.type_annotation().is_subtype_of(*t),
        (ItemTest::Numeric, Item::Atomic(a)) => a.is_numeric(),
        (ItemTest::Schema(t), Item::Atomic(a)) => t.matches_value(a),
        (ItemTest::Node(t), Item::Node(n)) => matches(n, t),
        (ItemTest::AnyMap, Item::Map(_)) | (ItemTest::AnyArray, Item::Array(_)) => true,
        // Maps and arrays are functions too.
        (ItemTest::AnyFunction, i) => i.is_function(),
        (ItemTest::Function { params, ret }, Item::Function(f)) => {
            f.arity() == params.len() && {
                let (fp, fr) = crate::functions::signature(f);
                params
                    .iter()
                    .zip(&fp)
                    .all(|(t, p)| urdr_xq_plan::is_subtype(t, p))
                    && urdr_xq_plan::is_subtype(&fr, ret)
            }
        }
        // A map is a function from an atomic key to its value or nothing,
        // an array one from an integer position to its member.
        (ItemTest::Function { params, ret }, Item::Map(m)) => {
            let [key] = params.as_slice() else {
                return false;
            };
            urdr_xq_plan::is_subtype(key, &one_atomic(AtomicType::AnyAtomicType))
                && ret.occurrence.allows(0)
                && m.iter()
                    .all(|(_, v)| matches_type(&v.iter().cloned().collect::<Vec<_>>(), ret))
        }
        (ItemTest::Function { params, ret }, Item::Array(a)) => {
            let [key] = params.as_slice() else {
                return false;
            };
            urdr_xq_plan::is_subtype(key, &one_atomic(AtomicType::Integer))
                && a.members()
                    .iter()
                    .all(|m| matches_type(&m.iter().cloned().collect::<Vec<_>>(), ret))
        }
        (ItemTest::Map(k, v), Item::Map(m)) => m.iter().all(|(key, value)| {
            key.type_annotation().is_subtype_of(*k)
                && matches_type(&value.iter().cloned().collect::<Vec<_>>(), v)
        }),
        (ItemTest::Array(t), Item::Array(a)) => a
            .members()
            .iter()
            .all(|m| matches_type(&m.iter().cloned().collect::<Vec<_>>(), t)),
        _ => false,
    }
}

/// The sequence type of exactly one value of type `t`.
fn one_atomic(t: AtomicType) -> SeqType {
    SeqType {
        item: Some(ItemTest::Atomic(t)),
        occurrence: urdr_xq_plan::Occurrence::One,
    }
}

fn boolean<'a>(r: R<bool>) -> Items<'a> {
    match r {
        Ok(b) => one(Item::Atomic(AtomicValue::boolean(b))),
        Err(e) => fail(e),
    }
}

pub(crate) fn matches(node: &NodeHandle, test: &NodeTest) -> bool {
    match test {
        NodeTest::AnyKind => true,
        NodeTest::Kind(k) => node.kind() == *k,
        NodeTest::Pi(target) => {
            node.kind() == NodeKind::ProcessingInstruction
                && node.name().is_some_and(|n| n.local_name() == &**target)
        }
        NodeTest::Name {
            kind,
            namespace,
            local,
        } => {
            if node.kind() != *kind {
                return false;
            }
            // The namespace node of the default namespace has no name: only
            // the wildcard `*` matches it.
            let Some(name) = node.name() else {
                return *kind == NodeKind::Namespace && namespace.is_none() && local.is_none();
            };
            local.as_deref().is_none_or(|l| l == name.local_name())
                && namespace.as_deref().is_none_or(|ns| name.in_namespace(ns))
        }
        NodeTest::Document(inner) => {
            if node.kind() != NodeKind::Document {
                return false;
            }
            let mut elements = 0;
            for child in node.children() {
                match child.kind() {
                    NodeKind::Element if matches(&child, inner) => elements += 1,
                    NodeKind::Comment | NodeKind::ProcessingInstruction => {}
                    _ => return false,
                }
            }
            elements == 1
        }
        NodeTest::Typed {
            test,
            namespace,
            local,
            nillable,
            ty,
        } => {
            matches(node, test)
                && (*nillable || node.nilled() != Some(true))
                && (has_type(node, namespace, local)
                    // A pure union also admits its member types.
                    || ty.as_ref().is_some_and(|d| {
                        node.type_annotation().is_some_and(|a| d.derives(&a))
                    }))
        }
        NodeTest::Schema { kind, decls } => {
            node.kind() == *kind && {
                let name = node.name();
                let (ns, local) = name
                    .as_ref()
                    .map(|n| (n.namespace().unwrap_or(""), n.local_name()))
                    .unwrap_or_default();
                decls.iter().any(|d| {
                    &*d.namespace == ns
                        && &*d.local == local
                        && (d.nillable || node.nilled() != Some(true))
                        && node.type_annotation().is_some_and(|a| d.ty.derives(&a))
                })
            }
        }
    }
}

/// The XML Schema namespace.
const XS_NS: &str = "http://www.w3.org/2001/XMLSchema";

/// Whether a node's type annotation is the named type or derives from
/// it. Types are compared by name along the chain of base types, since a
/// built-in list type such as `xs:IDREFS` is a schema object of its own in
/// each schema.
fn has_type(node: &NodeHandle, namespace: &str, local: &str) -> bool {
    if namespace == XS_NS && local == "numeric" {
        return ["double", "float", "decimal"]
            .iter()
            .any(|member| has_type(node, namespace, member));
    }
    let mut ty = node.type_annotation();
    while let Some(t) = ty {
        if t.name()
            .is_some_and(|n| n.local_name() == local && n.in_namespace(namespace))
        {
            return true;
        }
        ty = t.base();
    }
    false
}

pub(crate) fn axis_step<'a>(
    node: &NodeHandle,
    ax: Axis,
    test: &'a NodeTest,
    predicates: &'a [Op],
    cx: &Cx<'a>,
    span: Span,
) -> Items<'a> {
    axis_step_counted(node, ax, test, predicates, cx, span, None)
}

/// [`axis_step`], counting in `tested` the nodes that pass the node test,
/// before any predicate, and stopping at its limit.
pub(crate) fn axis_step_counted<'a>(
    node: &NodeHandle,
    ax: Axis,
    test: &'a NodeTest,
    predicates: &'a [Op],
    cx: &Cx<'a>,
    span: Span,
    tested: Option<crate::keyed::Tested>,
) -> Items<'a> {
    let ctx = cx.ctx();
    // A tree that keeps its nodes in document order finds the
    // descendants of a kind or a name itself. Each node it finds is a
    // chance to stop, and so is each time it has read `axis::SCAN` nodes
    // without one.
    if let Some(found) = axis::scan(node, ax, test) {
        let nodes = found.filter_map(move |n| match ctx.interrupt.check(span) {
            Ok(()) => n.map(Ok),
            Err(e) => Some(Err(e)),
        });
        return step_items(nodes, predicates, cx, tested);
    }
    // Every node visited is a chance to stop: a cancelled or timed-out
    // query ends here, whatever operator is pulling.
    let nodes = axis::axis(node, ax)
        .map(move |n| ctx.interrupt.check(span).map(|()| n))
        .filter(move |r| r.as_ref().is_ok_and(|n| matches(n, test)) || r.is_err());
    let items = step_items(nodes, predicates, cx, tested);
    if ax.is_reverse() {
        // Predicates number reverse axes backwards; results are in document order.
        match collect(items, ctx, span) {
            Ok((mut v, reservation)) => {
                v.reverse();
                held(v.into_iter(), reservation)
            }
            Err(e) => fail(e),
        }
    } else {
        items
    }
}

/// The nodes an axis gave that passed the step's test, counted in
/// `tested` and filtered by the step's predicates.
fn step_items<'a>(
    nodes: impl Iterator<Item = R<NodeHandle>> + 'a,
    predicates: &'a [Op],
    cx: &Cx<'a>,
    tested: Option<crate::keyed::Tested>,
) -> Items<'a> {
    let mut items: Items<'a> = match tested {
        None => Box::new(nodes.map(|r| r.map(Item::Node))),
        Some(tested) => Box::new(
            nodes
                .map_while(move |r| (r.is_err() || tested.one()).then_some(r))
                .map(|r| r.map(Item::Node)),
        ),
    };
    for p in predicates {
        items = filter(items, p, cx.clone());
    }
    items
}

/// Whether evaluating `step` from a single node gives results that are
/// already in document order without duplicates.
pub(crate) fn streams(input: &Op, step: &Op) -> bool {
    let single = matches!(input.kind, OpKind::Root | OpKind::ContextItem);
    let forward = matches!(&step.kind, OpKind::AxisStep { axis, .. } if !axis.is_reverse());
    single && forward
}

/// Whether `op` gives nodes document after document, in document order,
/// and reads each document when it comes to it: a value the host reads
/// late ([`late`]), some of its nodes, or axis steps from them, which
/// never leave the document. A path over such nodes sorts the nodes of
/// one document at a time ([`by_document`]), so it needs one document
/// for each of its steps in memory, and not all of them.
pub(crate) fn comes_by_document(op: &Op, cx: &Cx<'_>) -> bool {
    match &op.kind {
        OpKind::Path { input, step } => {
            matches!(step.kind, OpKind::AxisStep { .. }) && comes_by_document(input, cx)
        }
        OpKind::Filter { input, .. } => comes_by_document(input, cx),
        _ => late(op, cx).is_some(),
    }
}

/// What `step` gives for each focus of `focuses`, for an input that
/// [`comes_by_document`]: in document order without duplicates, put so
/// for one document after the other. `done` is called when the last was
/// read.
fn by_document<'a>(
    mut focuses: FocusIter<'a>,
    step: impl Fn(Focus) -> Items<'a> + 'a,
    done: impl Fn() + 'a,
    ctx: &'a DynamicContext,
    span: Span,
) -> Items<'a> {
    // The first focus of the next document, read to see that the one
    // before has ended.
    let mut next: Option<(TreeId, Focus)> = None;
    let mut ready = Vec::new().into_iter();
    let mut held: Option<Reservation> = None;
    let mut ended = false;
    let tree_of = move |focus: &Focus| match &focus.item {
        Item::Node(node) => Ok(node.tree().tree_id()),
        _ => Err(not_a_node(span)),
    };
    Box::new(iter::from_fn(move || {
        loop {
            if let Some(node) = ready.next() {
                return Some(Ok(Item::Node(node)));
            }
            if ended {
                return None;
            }
            let mut document = || -> R<Vec<NodeHandle>> {
                held = None;
                let mut counted = ctx.interrupt.reserve(0, span)?;
                let mut items = Vec::new();
                let mut at = next.as_ref().map(|(tree, _)| *tree);
                loop {
                    let focus = match next.take() {
                        Some((_, focus)) => focus,
                        None => match focuses.next().transpose()? {
                            None => {
                                ended = true;
                                done();
                                break;
                            }
                            Some(focus) => {
                                let tree = tree_of(&focus)?;
                                if at.is_some_and(|at| at != tree) {
                                    next = Some((tree, focus));
                                    break;
                                }
                                at = Some(tree);
                                focus
                            }
                        },
                    };
                    for item in step(focus) {
                        let item = item?;
                        counted.grow(item_size(&item), span)?;
                        items.push(item);
                    }
                }
                held = Some(counted);
                Ok(sorted_nodes(items))
            };
            match document() {
                Ok(nodes) => ready = nodes.into_iter(),
                Err(e) => {
                    ended = true;
                    return Some(Err(e));
                }
            }
        }
    }))
}

/// Whether evaluating `op` computes all of its items before the first is
/// read, as a path does that has to sort its nodes.
fn computed_whole(op: &Op) -> bool {
    matches!(&op.kind, OpKind::Path { input, step } if !streams(input, step))
}

fn path<'a>(input: &'a Op, step: &'a Op, cx: Cx<'a>, span: Span) -> Items<'a> {
    path_of(input, step, cx, span, false)
}

/// `input/step`; `left` when the path is itself the left side of a `/`.
/// Then a last step that returns both nodes and other items raises
/// `XPTY0019` rather than `XPTY0018`: the outer `/` would raise it for
/// those items anyway, and it is the error of the expression as a whole.
fn path_of<'a>(input: &'a Op, step: &'a Op, cx: Cx<'a>, span: Span, left: bool) -> Items<'a> {
    // `work` counts the nodes the step tests
    // ([`crate::keyed::Answer::Watch`]).
    let work = match crate::keyed::step(input, step, &cx, span) {
        crate::keyed::Answer::Found(items) => return items,
        crate::keyed::Answer::Plain => None,
        crate::keyed::Answer::Watch(work) => Some(work),
    };
    let ctx = cx.ctx();
    let inner = cx.clone();
    let by_documents =
        matches!(step.kind, OpKind::AxisStep { .. }) && comes_by_document(input, &cx);
    let source = match &input.kind {
        OpKind::Path {
            input: first,
            step: second,
        } => path_of(first, second, cx, input.span, true),
        _ => eval(input, cx),
    };
    let fs = match focuses(source, step, &inner, span) {
        Ok(fs) => fs,
        Err(e) => return fail(e),
    };
    if by_documents {
        let counting = work.clone();
        return by_document(
            fs,
            move |focus| match &counting {
                None => eval(step, inner.with_focus(focus)),
                Some(count) => counted_step(step, inner.with_focus(focus), count),
            },
            move || {
                if let Some(work) = &work {
                    work.set(usize::MAX);
                }
            },
            ctx,
            span,
        );
    }
    let streams = streams(input, step);
    // A streamed step is read as far as the caller reads: count as it goes.
    let counting = work.clone().filter(|_| streams);
    let results = fs.flat_map(move |r| -> Items<'a> {
        match r {
            Ok(
                focus @ Focus {
                    item: Item::Node(_),
                    ..
                },
            ) => match &counting {
                None => eval(step, inner.with_focus(focus)),
                Some(count) => counted_step(step, inner.with_focus(focus), count),
            },
            Ok(_) => fail(not_a_node(span)),
            Err(e) => fail(e),
        }
    });
    if streams {
        return Box::new(results);
    }
    // Node results must come out in document order without duplicates.
    let (items, reservation) = match collect(Box::new(results), ctx, span) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    // Every node is here, however many the caller goes on to read.
    if let Some(work) = work {
        work.set(usize::MAX);
    }
    let nodes = items.iter().filter(|i| matches!(i, Item::Node(_))).count();
    if nodes == 0 {
        return held(items.into_iter(), reservation);
    }
    if nodes != items.len() {
        return fail(mixed_step(left, step.span));
    }
    held(sorted_nodes(items).into_iter().map(Item::Node), reservation)
}

/// The error of a path whose left side, at `span`, gave an item that is
/// not a node.
pub(crate) fn not_a_node(span: Span) -> DynamicError {
    DynamicError::w3c(
        "XPTY0019",
        "the left side of '/' contains an item that is not a node",
        span,
    )
}

/// The error of a path whose step, at `span`, gave both nodes and other
/// items; `left` when the path is itself the left side of a `/`
/// ([`path_of`]).
pub(crate) fn mixed_step(left: bool, span: Span) -> DynamicError {
    if left {
        not_a_node(span)
    } else {
        DynamicError::w3c(
            "XPTY0018",
            "the last step of a path returns both nodes and other items",
            span,
        )
    }
}

/// `eval(step, cx)` for an axis step, counting in `count` the nodes that
/// pass its node test.
fn counted_step<'a>(step: &'a Op, cx: Cx<'a>, count: &crate::keyed::Work) -> Items<'a> {
    let (
        OpKind::AxisStep {
            axis,
            test,
            predicates,
        },
        Some(Item::Node(node)),
    ) = (&step.kind, cx.focus.as_ref().map(|f| &f.item))
    else {
        return eval(step, cx);
    };
    let tested = crate::keyed::Tested {
        count: Rc::clone(count),
        limit: None,
    };
    axis_step_counted(
        &node.clone(),
        *axis,
        test,
        predicates,
        &cx,
        step.span,
        Some(tested),
    )
}

/// Nodes in document order without duplicates.
pub(crate) fn sorted_nodes(items: Vec<Item>) -> Vec<NodeHandle> {
    let mut nodes: Vec<NodeHandle> = items
        .into_iter()
        .filter_map(|i| match i {
            Item::Node(n) => Some(n),
            _ => None,
        })
        .collect();
    nodes.sort();
    nodes.dedup();
    nodes
}

/// A positional predicate written as an integer literal: `[3]`.
pub(crate) fn literal_position(p: &Op) -> Option<usize> {
    match &p.kind {
        OpKind::Literal(v) => match v.payload() {
            Payload::Integer(i) => i.to_string().parse().ok(),
            _ => None,
        },
        _ => None,
    }
}

/// The value of a variable reference, local or global, as the shared
/// sequence it is bound to; `None` for other expressions, and for a local
/// variable that is not bound (the general case reports it).
fn bound_value(op: &Op, cx: &Cx<'_>) -> Option<R<Sequence>> {
    match &op.kind {
        OpKind::LocalVariable(v) => cx.env.get(v.id).cloned().map(Ok),
        OpKind::Variable { name, source } => Some(global_sequence(name, source, cx, op.span)),
        _ => None,
    }
}

/// `$s[$i]`, `$s[$i - 1]`, `$s[$t[$j]]`, `$s[last()]`: a predicate made
/// only of variables, numeric literals, arithmetic and `last()` does not
/// depend on the item tested, so it is evaluated once, with the length of
/// the sequence as the context size; when it is one number, the item at
/// that position of a bound sequence, local or global, is taken directly
/// instead of testing every item (which makes a loop over positions
/// quadratic). `None` when the filter is not of this kind.
fn indexed<'a>(input: &'a Op, predicate: &'a Op, cx: &Cx<'a>) -> Option<Items<'a>> {
    if !matches!(
        input.kind,
        OpKind::LocalVariable(_) | OpKind::Variable { .. }
    ) || !focus_free_number(predicate, true)
    {
        return None;
    }
    let values = match bound_value(input, cx)? {
        Ok(v) => v,
        Err(e) => return Some(fail(e)),
    };
    let first = values.get(0)?.clone();
    let mut inner = cx.clone();
    inner.focus = Some(Focus::sized(first, 1, values.len()));
    let mut index = eval(predicate, inner);
    let first = match index.next() {
        None => return Some(empty()),
        Some(Ok(Item::Atomic(a))) => a,
        // Not one number: the general case decides (truth value, errors).
        Some(_) => return None,
    };
    if index.next().is_some() {
        return None;
    }
    let n = numeric_value(&first)?;
    #[allow(clippy::cast_precision_loss)] // Positions beyond 2^53 are unreachable.
    let item = if n >= 1.0 && n.fract() == 0.0 && n <= values.len() as f64 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Checked above.
        values.get(n as usize - 1).cloned()
    } else {
        None
    };
    Some(match item {
        Some(item) => one(item),
        None => empty(),
    })
}

/// Whether `op` is built only from variables, numeric literals,
/// arithmetic and filters of a variable by such a predicate (`$s[$j]`),
/// and, when `size` allows it, `last()`: it reads nothing of the focus
/// but its size and calls nothing, so it has the same value for every
/// item a predicate tests. A conditional between two such values is
/// one too when its condition reads nothing of the focus
/// ([`focus_free`]), and so is a call of `fn:error` in a branch, which
/// has no value: `current()` in XSLT is written as
/// `if (exists($c)) then $c else error(…)`.
fn focus_free_number(op: &Op, size: bool) -> bool {
    match &op.kind {
        OpKind::LocalVariable(_) | OpKind::Variable { .. } => true,
        OpKind::Last => size,
        OpKind::Filter { input, predicate } => {
            matches!(
                input.kind,
                OpKind::LocalVariable(_) | OpKind::Variable { .. }
            ) && focus_free_number(predicate, true)
        }
        OpKind::Literal(v) => numeric_value(v).is_some(),
        OpKind::Arithmetic { lhs, rhs, .. } => {
            focus_free_number(lhs, size) && focus_free_number(rhs, size)
        }
        OpKind::Unary { operand, .. } => focus_free_number(operand, size),
        OpKind::If {
            cond,
            then,
            otherwise,
        } => {
            focus_free(cond) && focus_free_number(then, size) && focus_free_number(otherwise, size)
        }
        OpKind::Call { function, args } => {
            function.namespace == urdr_xq_functions::Namespace::Fn
                && function.local == "error"
                && args.iter().all(focus_free)
        }
        _ => false,
    }
}

/// Whether `op` reads nothing of the focus and has the same value each
/// time it is evaluated: variables, literals, comparisons, `and`, `or`,
/// conditionals, a few built-in functions that read their arguments
/// alone, and what [`focus_free_number`] takes without `last()`.
fn focus_free(op: &Op) -> bool {
    match &op.kind {
        OpKind::Literal(_) => true,
        OpKind::GeneralComparison { lhs, rhs, .. }
        | OpKind::ValueComparison { lhs, rhs, .. }
        | OpKind::And(lhs, rhs)
        | OpKind::Or(lhs, rhs) => focus_free(lhs) && focus_free(rhs),
        OpKind::If {
            cond,
            then,
            otherwise,
        } => focus_free(cond) && focus_free(then) && focus_free(otherwise),
        OpKind::Call { function, args } => {
            function.namespace == urdr_xq_functions::Namespace::Fn
                && (matches!(
                    function.local,
                    "exists" | "empty" | "not" | "boolean" | "count" | "QName"
                ) && !args.is_empty()
                    || function.local == "error")
                && args.iter().all(focus_free)
        }
        _ => focus_free_number(op, false),
    }
}

/// Whether `input[predicate]` is answered by [`filter`] alone: neither
/// [`indexed`] nor an index of the values compared
/// ([`crate::keyed::filter`]) is asked first.
pub(crate) fn filters_plainly(input: &Op, predicate: &Op) -> bool {
    !crate::keyed::is_equality(predicate)
        && !(matches!(
            input.kind,
            OpKind::LocalVariable(_) | OpKind::Variable { .. }
        ) && focus_free_number(predicate, true))
}

pub(crate) fn filter<'a>(items: Items<'a>, predicate: &'a Op, cx: Cx<'a>) -> Items<'a> {
    if let Some(k) = literal_position(predicate) {
        // Stop pulling input once position k has been seen.
        if k == 0 {
            return empty();
        }
        // An error before position k is still an error.
        let mut seen = 0;
        return Box::new(
            items
                .filter_map(move |r| match r {
                    Ok(item) => {
                        seen += 1;
                        (seen == k).then_some(Ok(item))
                    }
                    Err(e) => Some(Err(e)),
                })
                .take(1),
        );
    }
    if let Some(n) = urdr_xq_plan::position_limit(predicate) {
        // `[position() le n]`: every item after the first n fails, so
        // stop pulling input there. Pulling one more could make the input
        // do work for an item that is dropped (search further hits,
        // evaluate further filters). An error before the n-th item is
        // still an error.
        let mut items = items;
        let mut seen = 0;
        return Box::new(iter::from_fn(move || {
            if seen >= n {
                return None;
            }
            let r = items.next()?;
            if r.is_ok() {
                seen += 1;
            }
            Some(r)
        }));
    }
    let span = predicate.span;
    let fs = match focuses(items, predicate, &cx, span) {
        Ok(fs) => fs,
        Err(e) => return fail(e),
    };
    // A predicate that is never a number is asked for its truth alone,
    // against one context that takes each item in turn as its focus.
    let mut inner = never_a_number(predicate).then(|| cx.clone());
    Box::new(fs.filter_map(move |r| {
        let focus = match r {
            Ok(f) => f,
            Err(e) => return Some(Err(e)),
        };
        let (item, position) = (focus.item.clone(), focus.position);
        let keep = if let Some(inner) = &mut inner {
            inner.focus = Some(focus);
            truth(predicate, inner)
        } else {
            predicate_truth(
                eval(predicate, cx.with_focus(focus)),
                position,
                predicate.span,
            )
        };
        match keep {
            Ok(true) => Some(Ok(item)),
            Ok(false) => None,
            Err(e) => Some(Err(e)),
        }
    }))
}

pub(crate) fn numeric_value(v: &AtomicValue) -> Option<f64> {
    match v.payload() {
        Payload::Integer(_) | Payload::Decimal(_) | Payload::Float(_) | Payload::Double(_) => {
            urdr_xsd_types::cast(v, AtomicType::Double, &NoPrefixes)
                .ok()
                .and_then(|d| match d.payload() {
                    Payload::Double(d) => Some(*d),
                    _ => None,
                })
        }
        _ => None,
    }
}

/// A predicate's value: a single number selects by position, anything else
/// by its effective boolean value.
fn predicate_truth(mut items: Items<'_>, position: usize, span: Span) -> R<bool> {
    let first = match items.next() {
        None => return Ok(false),
        Some(r) => r?,
    };
    if let Item::Atomic(a) = &first
        && let Some(n) = numeric_value(a)
    {
        if items.next().is_some() {
            return Err(ebv_error(span));
        }
        #[allow(clippy::cast_precision_loss)] // Positions beyond 2^53 are unreachable.
        return Ok(n == position as f64);
    }
    ebv(Box::new(iter::once(Ok(first)).chain(items)), span)
}

pub(crate) fn ebv_error(span: Span) -> DynamicError {
    DynamicError::w3c(
        "FORG0006",
        "the effective boolean value is not defined for this sequence",
        span,
    )
}

/// The effective boolean value of a sequence (XPath 3.1, section 2.4.3).
pub(crate) fn ebv(mut items: Items<'_>, span: Span) -> R<bool> {
    let first = match items.next() {
        None => return Ok(false),
        Some(r) => r?,
    };
    if matches!(first, Item::Atomic(_)) && items.next().is_some() {
        return Err(ebv_error(span));
    }
    item_truth(&first, span)
}

/// The effective boolean value of a sequence of one item.
#[inline]
pub(crate) fn item_truth(item: &Item, span: Span) -> R<bool> {
    let a = match item {
        Item::Node(_) => return Ok(true),
        Item::Atomic(a) => a,
        _ => return Err(ebv_error(span)),
    };
    match a.payload() {
        Payload::Boolean(b) => Ok(*b),
        Payload::String(s) => Ok(!s.is_empty()),
        _ => match numeric_value(a) {
            Some(n) => Ok(n != 0.0 && !n.is_nan()),
            None => Err(ebv_error(span)),
        },
    }
}

/// Atomizes one item. A node gives its typed value: `xs:untypedAtomic`
/// in an untyped tree, the values of its type in a validated one.
pub(crate) fn atomize(item: Item, out: &mut Vec<AtomicValue>, span: Span) -> R<()> {
    match item {
        Item::Atomic(a) => out.push(a),
        Item::Node(n) => match n.typed_value() {
            Some(values) => out.extend(values),
            None => {
                return Err(DynamicError::w3c(
                    "FOTY0012",
                    format!(
                        "the element {} has no typed value: its type allows only child elements",
                        n.name().map(|q| q.to_string()).unwrap_or_default()
                    ),
                    span,
                ));
            }
        },
        Item::Array(a) => {
            for member in a.members() {
                for i in member.iter() {
                    atomize(i.clone(), out, span)?;
                }
            }
        }
        Item::Map(_) | Item::Function(_) => {
            return Err(DynamicError::w3c(
                "FOTY0013",
                "a function item or map cannot be atomized",
                span,
            ));
        }
    }
    Ok(())
}

pub(crate) fn atomize_all(items: Items<'_>, span: Span) -> R<Vec<AtomicValue>> {
    let mut out = Vec::new();
    for i in items {
        atomize(i?, &mut out, span)?;
    }
    Ok(out)
}

fn is_untyped(a: &AtomicValue) -> bool {
    a.type_annotation() == AtomicType::UntypedAtomic
}

fn is_stringish(a: &AtomicValue) -> bool {
    matches!(
        a.type_annotation().primitive(),
        AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyUri
    )
}

/// Converts an `xs:untypedAtomic` operand of a general comparison to the
/// type it is compared with (XPath 3.1, section 3.7.2). A prefix, for a
/// comparison with an `xs:QName`, resolves with the module's namespaces.
fn convert_untyped<'v>(
    a: &'v AtomicValue,
    other: &AtomicValue,
    cx: &Cx<'_>,
    span: Span,
) -> R<Cow<'v, AtomicValue>> {
    if !is_untyped(a) || is_stringish(other) {
        return Ok(Cow::Borrowed(a));
    }
    let target = if other.is_numeric() {
        AtomicType::Double
    } else {
        other.type_annotation().primitive()
    };
    urdr_xsd_types::cast(a, target, &ComparisonPrefixes { cx, span })
        .map(Cow::Owned)
        .map_err(|e| DynamicError::from_xdm(&e, span))
}

/// The namespaces a general comparison at `span` casts an untyped value
/// to `xs:QName` with: those the host gives for the expression
/// ([`crate::DynamicContext::expression_namespaces`]), or else those of
/// the module whose code runs. The host knows the main module only, not a
/// program compiled at run time.
pub(crate) struct ComparisonPrefixes<'c, 'a> {
    pub(crate) cx: &'c Cx<'a>,
    pub(crate) span: Span,
}

impl urdr_xsd_types::PrefixResolver for ComparisonPrefixes<'_, '_> {
    fn resolve(&self, prefix: &str) -> Option<String> {
        if self.cx.q.program == 0
            && let Some(host) = &self.cx.q.ctx.expression_namespaces
            && let Some(bound) = host.namespace(self.span, prefix)
        {
            return bound;
        }
        self.cx.prefixes().resolve(prefix)
    }
}

/// A value comparison of two atomic values, with strings compared under
/// the default collation.
fn compare(a: &AtomicValue, b: &AtomicValue, c: Comparison, cx: &Cx<'_>, span: Span) -> R<bool> {
    urdr_xq_functions::builtins::compare_with(
        a,
        b,
        c,
        cx.ctx().implicit_timezone,
        cx.default_collation(),
    )
    .map_err(|e| DynamicError::from_xdm(&e, span))
}

fn general_comparison(c: Comparison, lhs: &Op, rhs: &Op, cx: &Cx<'_>, span: Span) -> R<bool> {
    let xpath1 = cx.xpath1();
    if !xpath1 && let Some(r) = range_comparison(c, lhs, rhs, cx) {
        return r;
    }
    if xpath1 {
        let (left, right) = (values(lhs, cx)?, values(rhs, cx)?);
        let prefixes = ComparisonPrefixes { cx, span };
        return crate::compat::general_comparison(c, left, right, span, &prefixes, |a, b| {
            compare(a, b, c, cx, span)
        });
    }
    let Some((right, _held)) = comparison_right(rhs, cx)? else {
        return Ok(false);
    };
    let right = right.as_slice();
    if right.is_empty() {
        return Ok(false);
    }
    comparison_left(c, lhs, right, cx, span)
}

/// The atomized right side of a general comparison: one value, held
/// without a list, or any number.
pub(crate) enum Right {
    /// One atomic value.
    One(AtomicValue),
    /// Any number of them.
    Many(Vec<AtomicValue>),
}

impl Right {
    /// The values.
    #[inline]
    pub(crate) fn as_slice(&self) -> &[AtomicValue] {
        match self {
            Right::One(a) => std::slice::from_ref(a),
            Right::Many(v) => v,
        }
    }
}

/// The right side `rhs` of a general comparison, atomized. It is
/// computed whole, first, and counts against the memory limit while the
/// comparison runs, which is for as long as the reservation is held. A
/// literal or a variable of one atomic value, the commonest right side,
/// is taken as it is. `None` for a right side that [`single`] gives no
/// item for: the comparison is false.
#[inline(always)]
pub(crate) fn comparison_right(rhs: &Op, cx: &Cx<'_>) -> R<Option<(Right, crate::Reservation)>> {
    let ctx = cx.ctx();
    if let Some(a) = atom_at_hand(rhs, cx) {
        let held = ctx.interrupt.reserve(crate::atomic_size(&a), rhs.span)?;
        return Ok(Some((Right::One(a), held)));
    }
    if may_be_single(rhs)
        && let Some(value) = single(rhs, cx)
    {
        // One item, such as `-1` or `number($n)`, without a stream and
        // a list for it.
        return right_of_one(value?, ctx, rhs.span);
    }
    let (items, held) = collect(eval(rhs, cx.clone()), ctx, rhs.span)?;
    let many = atomize_all(Box::new(items.into_iter().map(Ok)), rhs.span)?;
    Ok(Some((Right::Many(many), held)))
}

/// [`comparison_right`] for a right side of one item or none, written
/// at `span`.
#[inline]
pub(crate) fn right_of_one(
    value: Option<Item>,
    ctx: &DynamicContext,
    span: Span,
) -> R<Option<(Right, crate::Reservation)>> {
    match value {
        None => Ok(None),
        Some(Item::Atomic(a)) => {
            let held = ctx.interrupt.reserve(crate::atomic_size(&a), span)?;
            Ok(Some((Right::One(a), held)))
        }
        Some(item) => {
            let held = ctx.interrupt.reserve(item_size(&item), span)?;
            let mut atoms = Vec::new();
            atomize(item, &mut atoms, span)?;
            Ok(Some((Right::Many(atoms), held)))
        }
    }
}

/// Whether the item `item` of the left side of a general comparison,
/// written at `lhs`, compares true with one of the values `right`.
/// `left` is a list to atomize a node or an array into, kept between
/// items.
#[inline]
pub(crate) fn left_matches(
    c: Comparison,
    item: Item,
    right: &[AtomicValue],
    left: &mut Vec<AtomicValue>,
    cx: &Cx<'_>,
    (span, lhs): (Span, Span),
) -> R<bool> {
    // An atomic value is its own typed value: no list for it.
    let one;
    let atoms: &[AtomicValue] = match item {
        Item::Atomic(a) => {
            one = a;
            std::slice::from_ref(&one)
        }
        other => {
            left.clear();
            atomize(other, left, lhs)?;
            left
        }
    };
    for l in atoms {
        for r in right {
            let l2 = convert_untyped(l, r, cx, span)?;
            let r2 = convert_untyped(r, l, cx, span)?;
            if compare(&l2, &r2, c, cx, span)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Whether an item of the left side `lhs` of a general comparison
/// compares true with one of the values `right`. The left side is read
/// one item at a time, so the first match ends the comparison. A forward
/// step without predicates, such as `@id`, is read straight from its
/// axis, and one item is taken directly.
#[inline]
pub(crate) fn comparison_left(
    c: Comparison,
    lhs: &Op,
    right: &[AtomicValue],
    cx: &Cx<'_>,
    span: Span,
) -> R<bool> {
    let ctx = cx.ctx();
    let mut left = Vec::new();
    let spans = (span, lhs.span);
    if let OpKind::AxisStep {
        axis,
        test,
        predicates,
    } = &lhs.kind
        && finds_first(*axis, predicates)
    {
        let node = context_node(cx.focus.as_ref(), lhs.span)?;
        for n in axis::axis(&node, *axis) {
            ctx.interrupt.check(lhs.span)?;
            if matches(&n, test) && left_matches(c, Item::Node(n), right, &mut left, cx, spans)? {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    if let Some(value) = single(lhs, cx) {
        return match value? {
            Some(item) => left_matches(c, item, right, &mut left, cx, spans),
            None => Ok(false),
        };
    }
    for item in eval(lhs, cx.clone()) {
        if left_matches(c, item?, right, &mut left, cx, spans)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The first `n` atomic values of `items` (or fewer).
fn atomize_first(items: Items<'_>, n: usize, span: Span) -> R<Vec<AtomicValue>> {
    let mut v = Vec::new();
    for item in items {
        atomize(item?, &mut v, span)?;
        if v.len() >= n {
            break;
        }
    }
    Ok(v)
}

/// The single atomic value of an operand, if any. Stops reading at the
/// second value, which is an error.
pub(crate) fn single_atom(items: Items<'_>, span: Span) -> R<Option<AtomicValue>> {
    let mut v = Vec::new();
    for item in items {
        atomize(item?, &mut v, span)?;
        if v.len() > 1 {
            return Err(more_than_one(span));
        }
    }
    Ok(v.pop())
}

/// `XPTY0004` for an operand of more than one atomic value.
pub(crate) fn more_than_one(span: Span) -> DynamicError {
    type_error("an operand has more than one item", span)
}

fn value_comparison(c: Comparison, lhs: &Op, rhs: &Op, cx: &Cx<'_>, span: Span) -> R<Option<bool>> {
    let Some(l) = operand_atom(lhs, cx)? else {
        return Ok(None);
    };
    let Some(r) = operand_atom(rhs, cx)? else {
        return Ok(None);
    };
    value_compare(l, r, c, cx, span).map(Some)
}

/// A value comparison of the two values of its operands.
#[inline]
pub(crate) fn value_compare(
    l: AtomicValue,
    r: AtomicValue,
    c: Comparison,
    cx: &Cx<'_>,
    span: Span,
) -> R<bool> {
    // Untyped operands of value comparisons are compared as strings.
    compare(&untyped_as_string(l), &untyped_as_string(r), c, cx, span)
}

fn untyped_as_string(a: AtomicValue) -> AtomicValue {
    if is_untyped(&a) {
        AtomicValue::string(a.as_str().unwrap_or_default())
    } else {
        a
    }
}

fn quantified(
    every: bool,
    bindings: &[(urdr_xq_plan::LocalVar, Option<SeqType>, Op)],
    satisfies: &Op,
    cx: &Cx<'_>,
) -> R<bool> {
    let Some(((var, ty, input), rest)) = bindings.split_first() else {
        return truth(satisfies, cx);
    };
    for item in eval(input, cx.clone()) {
        let item = item?;
        // Each iteration is a chance to stop a long-running query.
        cx.ctx().interrupt.check(input.span)?;
        if let Some(ty) = ty
            && !matches_type(std::slice::from_ref(&item), ty)
        {
            return Err(type_error(
                format!("a value of {} does not match its declared type", var.name),
                input.span,
            ));
        }
        let inner = cx.with_env(cx.env.bind(var.id, Sequence::one(item)));
        if quantified(every, rest, satisfies, &inner)? != every {
            return Ok(!every);
        }
    }
    Ok(every)
}

fn arithmetic(
    o: ops::ArithOp,
    lhs: &Op,
    rhs: &Op,
    cx: &Cx<'_>,
    span: Span,
) -> R<Option<AtomicValue>> {
    let (a, b) = if cx.xpath1() {
        let nan = || Ok(Some(AtomicValue::double(f64::NAN)));
        let Some(a) = crate::compat::arithmetic_operand(eval(lhs, cx.clone()), lhs.span)? else {
            return nan();
        };
        let Some(b) = crate::compat::arithmetic_operand(eval(rhs, cx.clone()), rhs.span)? else {
            return nan();
        };
        (a, b)
    } else {
        let Some(a) = operand_atom(lhs, cx)? else {
            return Ok(None);
        };
        let Some(b) = operand_atom(rhs, cx)? else {
            return Ok(None);
        };
        (a, b)
    };
    ops::arithmetic_with_timezone(o, &a, &b, cx.ctx().implicit_timezone)
        .map(Some)
        .map_err(|e| xdm_error(&e, span))
}

/// A unary `+` or `-`. Its operand is one atomic value, or none, which
/// gives none; in XPath 1.0 compatibility mode the operand is the first
/// value, converted to a number, and none gives NaN.
fn unary(negate: bool, operand: &Op, cx: &Cx<'_>, span: Span) -> R<Option<AtomicValue>> {
    let value = if cx.xpath1() {
        match crate::compat::arithmetic_operand(eval(operand, cx.clone()), operand.span)? {
            Some(v) => v,
            None => return Ok(Some(AtomicValue::double(f64::NAN))),
        }
    } else {
        match operand_atom(operand, cx)? {
            Some(v) => v,
            None => return Ok(None),
        }
    };
    ops::unary(negate, &value)
        .map(Some)
        .map_err(|e| xdm_error(&e, span))
}

/// An operand of `to`: an integer, or the empty sequence.
fn range_bound(op: &Op, cx: &Cx<'_>) -> R<Option<urdr_xdm::Integer>> {
    // In XPath 1.0 compatibility mode an operand is its first item, as
    // for a function argument of type `xs:integer?` (XPath 3.1, section
    // 3.1.5.2).
    let first = if cx.xpath1() {
        let mut v = Vec::new();
        for item in eval(op, cx.clone()) {
            atomize(item?, &mut v, op.span)?;
            if !v.is_empty() {
                break;
            }
        }
        v.into_iter().next()
    } else {
        operand_atom(op, cx)?
    };
    let Some(v) = first else {
        return Ok(None);
    };
    let v = if is_untyped(&v) {
        urdr_xsd_types::cast(&v, AtomicType::Integer, &NoPrefixes)
            .map_err(|e| DynamicError::from_xdm(&e, op.span))?
    } else {
        v
    };
    match v.payload() {
        Payload::Integer(i) if v.type_annotation().is_subtype_of(AtomicType::Integer) => {
            Ok(Some(i.clone()))
        }
        _ => Err(type_error(
            format!(
                "an operand of 'to' is {}, not xs:integer",
                v.type_annotation()
            ),
            op.span,
        )),
    }
}

fn range<'a>(lhs: &Op, rhs: &Op, cx: &Cx<'a>, span: Span) -> Items<'a> {
    let bounds = range_bound(lhs, cx).and_then(|a| Ok((a, range_bound(rhs, cx)?)));
    match bounds {
        Ok((Some(a), Some(b))) => integers(a, b, cx, span),
        Ok(_) => empty(),
        Err(e) => fail(e),
    }
}

/// The integers from `a` to `b`, one at a time.
fn integers<'a>(a: urdr_xdm::Integer, b: urdr_xdm::Integer, cx: &Cx<'a>, span: Span) -> Items<'a> {
    let ctx = cx.ctx();
    let one = urdr_xdm::Integer::from(1i64);
    let mut next = Some(a);
    // Long ranges can run for a while: check the interrupt.
    Box::new(iter::from_fn(move || {
        let cur = next.take()?;
        if cur > b {
            return None;
        }
        next = Some(cur.add(&one));
        Some(
            ctx.interrupt
                .check(span)
                .map(|()| Item::Atomic(AtomicValue::integer(cur))),
        )
    }))
}

/// The first and last integer of a range `a to b`, or of `fn:subsequence`
/// of one, found from the bounds without counting through the range:
/// `None` inside when the range is empty. The outer `None` is for every
/// other expression.
fn known_range(op: &Op, cx: &Cx<'_>) -> Option<R<Option<(urdr_xdm::Integer, urdr_xdm::Integer)>>> {
    match &op.kind {
        OpKind::Range(lhs, rhs) => Some((|| {
            let (Some(a), Some(b)) = (range_bound(lhs, cx)?, range_bound(rhs, cx)?) else {
                return Ok(None);
            };
            Ok((a <= b).then_some((a, b)))
        })()),
        OpKind::Call { function, args }
            if function.namespace == urdr_xq_functions::Namespace::Fn
                && function.local == "subsequence"
                && matches!(args.len(), 2 | 3) =>
        {
            known_subsequence(args, cx, op.span)
        }
        _ => None,
    }
}

/// Whether [`known_range`] may answer for `op`: it never does for an
/// operator of another kind. The kinds are those of its arms.
pub(crate) fn may_be_known_range(op: &Op) -> bool {
    match &op.kind {
        OpKind::Range(..) => true,
        OpKind::Call { function, args } => {
            function.namespace == urdr_xq_functions::Namespace::Fn
                && function.local == "subsequence"
                && matches!(args.len(), 2 | 3)
        }
        _ => false,
    }
}

/// How many hits `op` gives, if it is a full-text scan whose hits the host
/// counted ([`IndexResults::fulltext_count`]).
///
/// [`IndexResults::fulltext_count`]: crate::IndexResults::fulltext_count
fn counted_search(op: &Op, cx: &Cx<'_>) -> Option<R<usize>> {
    let span = op.span;
    let OpKind::FullTextScan {
        id, query, options, ..
    } = &op.kind
    else {
        return None;
    };
    let index = cx.ctx().index.as_ref()?;
    let n = index.fulltext_count(*id)?.map_err(|mut e| {
        e.span = span;
        e
    });
    Some(crate::fulltext::indexed_count(
        n,
        query,
        options.as_deref(),
        cx,
        span,
    ))
}

/// How many items `op` gives, when the host can say without them: a scan
/// from a document function, bare or under the predicate its value key
/// came from ([`urdr_xq_plan::exact_scan`]), whose nodes the host counted
/// in its index ([`IndexResults::scan_count`]), a full-text scan whose
/// hits it counted
/// ([`counted_search`]), or a call of `fn:collection`, whose documents
/// the host may know the number of
/// ([`AvailableDocuments::collection_count`]). `None` for every other
/// expression, and for a scan the host did not count.
///
/// A call of `fn:collection` always gets an answer here, counting its
/// items when the host has no number, so that its argument is evaluated
/// once.
///
/// [`IndexResults::scan_count`]: crate::IndexResults::scan_count
/// [`AvailableDocuments::collection_count`]: crate::AvailableDocuments::collection_count
fn host_count(op: &Op, cx: &Cx<'_>) -> Option<R<usize>> {
    if let Some(id) = urdr_xq_plan::exact_scan(op) {
        return cx.ctx().index.as_ref()?.scan_count(id).map(Ok);
    }
    match &op.kind {
        OpKind::FullTextScan { .. } => counted_search(op, cx),
        OpKind::Call { function, args }
            if function.namespace == urdr_xq_functions::Namespace::Fn
                && function.local == "collection" =>
        {
            Some(
                args.iter()
                    .map(|a| values(a, cx))
                    .collect::<R<Vec<_>>>()
                    .and_then(|args| {
                        crate::functions::collection_size(function, args, cx, op.span)
                    }),
            )
        }
        _ => None,
    }
}

/// [`known_range`] for `fn:subsequence(args)`.
fn known_subsequence(
    args: &[Op],
    cx: &Cx<'_>,
    span: Span,
) -> Option<R<Option<(urdr_xdm::Integer, urdr_xdm::Integer)>>> {
    // XPath 1.0 compatibility mode converts the arguments first.
    if cx.xpath1() {
        return None;
    }
    let inner = known_range(&args[0], cx)?;
    Some(inner.and_then(|inner| {
        let bound = |op: &Op| few(op, cx).map(Sequence::from);
        let start = bound(&args[1])?;
        let length = args.get(2).map(bound).transpose()?;
        let (start, end) = urdr_xq_functions::builtins::subsequence_bounds(&start, length.as_ref())
            .map_err(|e| xdm_error(&e, span))?;
        let Some((a, b)) = inner else {
            return Ok(None);
        };
        sub_range(&a, &b, start, end, span)
    }))
}

/// The part of the range `a` to `b` at positions `start` (inclusive) to
/// `end` (exclusive), as `fn:subsequence` rounds them.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn sub_range(
    a: &urdr_xdm::Integer,
    b: &urdr_xdm::Integer,
    start: f64,
    end: f64,
    span: Span,
) -> R<Option<(urdr_xdm::Integer, urdr_xdm::Integer)>> {
    let Some(n) = b.sub(a).to_i64().and_then(|d| d.checked_add(1)) else {
        return Err(DynamicError::w3c(
            "XPDY0130",
            "the range has more items than positions can number",
            span,
        ));
    };
    if start.is_nan() || end.is_nan() {
        return Ok(None);
    }
    // Positions are whole numbers: the first kept is the first at or
    // after `start`, the last the last before `end`.
    let first = start.max(1.0);
    let last = (end - 1.0).min(n as f64);
    if first > last {
        return Ok(None);
    }
    let offset = |p: f64| urdr_xdm::Integer::from(p as i64 - 1);
    Ok(Some((a.add(&offset(first)), a.add(&offset(last)))))
}

/// A general comparison of `atoms` with the integers of a range, pair by
/// pair.
fn compare_with_range(
    c: Comparison,
    atoms: &[AtomicValue],
    range: Items<'_>,
    range_on_left: bool,
    cx: &Cx<'_>,
    span: Span,
) -> R<bool> {
    for i in range {
        let Item::Atomic(i) = i? else { continue };
        for a in atoms {
            let (l, r) = if range_on_left { (&i, a) } else { (a, &i) };
            let l2 = convert_untyped(l, r, cx, span)?;
            let r2 = convert_untyped(r, l, cx, span)?;
            if compare(&l2, &r2, c, cx, span)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A general comparison of integers with a range, decided from the
/// range's bounds: `x = (a to b)` is true when `a <= x <= b`. Values other
/// than integers are compared with each integer of the range. `None` when
/// neither side is a range.
fn range_comparison(c: Comparison, lhs: &Op, rhs: &Op, cx: &Cx<'_>) -> Option<R<bool>> {
    let (range, other, range_on_left) = match (known_range(lhs, cx), known_range(rhs, cx)) {
        (_, Some(r)) => (r, lhs, false),
        (Some(r), None) => (r, rhs, true),
        (None, None) => return None,
    };
    let range = match range {
        Ok(r) => r,
        Err(e) => return Some(Err(e)),
    };
    let atoms = match values(other, cx)
        .and_then(|v| atomize_all(Box::new(v.into_iter().map(Ok)), other.span))
    {
        Ok(a) => a,
        Err(e) => return Some(Err(e)),
    };
    let Some((lo, hi)) = range else {
        return Some(Ok(false));
    };
    let mut xs = Vec::with_capacity(atoms.len());
    for a in &atoms {
        match a.payload() {
            Payload::Integer(i) if a.type_annotation().is_subtype_of(AtomicType::Integer) => {
                xs.push(i.clone());
            }
            // Other values are compared with each integer of the range.
            _ => {
                return Some(compare_with_range(
                    c,
                    &atoms,
                    integers(lo, hi, cx, other.span),
                    range_on_left,
                    cx,
                    other.span,
                ));
            }
        }
    }
    // With the range on the left, `(a to b) < x` is `x > (a to b)`.
    let c = if range_on_left {
        match c {
            Comparison::Lt => Comparison::Gt,
            Comparison::Le => Comparison::Ge,
            Comparison::Gt => Comparison::Lt,
            Comparison::Ge => Comparison::Le,
            other => other,
        }
    } else {
        c
    };
    // Whether `x c i` holds for some integer `i` from `lo` to `hi`.
    let holds = |x: &urdr_xdm::Integer| match c {
        Comparison::Eq => lo <= *x && *x <= hi,
        Comparison::Ne => lo != hi || *x != lo,
        Comparison::Lt => *x < hi,
        Comparison::Le => *x <= hi,
        Comparison::Gt => *x > lo,
        Comparison::Ge => *x >= lo,
    };
    Some(Ok(xs.iter().any(holds)))
}

fn concat(parts: &[Op], cx: &Cx<'_>) -> R<String> {
    let mut out = String::new();
    for p in parts {
        if let Some(v) = operand_atom(p, cx)? {
            out.push_str(&urdr_xsd_types::to_string(&v));
        }
    }
    Ok(out)
}

fn nodes_of(op: &Op, cx: &Cx<'_>, what: &str) -> R<Vec<NodeHandle>> {
    values(op, cx)?
        .into_iter()
        .map(|i| match i {
            Item::Node(n) => Ok(n),
            _ => Err(type_error(
                format!("an operand of '{what}' contains an item that is not a node"),
                op.span,
            )),
        })
        .collect()
}

/// Whether `op` is a step from the context node on the attribute or
/// the child axis without predicates, or a union of such steps
/// (`@* | * | text()`). The node tests of the steps are added to
/// `attributes` and `children`.
fn union_of_steps<'o>(
    op: &'o Op,
    attributes: &mut Vec<&'o NodeTest>,
    children: &mut Vec<&'o NodeTest>,
) -> bool {
    match &op.kind {
        OpKind::SetOperation {
            op: SetOp::Union,
            lhs,
            rhs,
        } => union_of_steps(lhs, attributes, children) && union_of_steps(rhs, attributes, children),
        OpKind::AxisStep {
            axis: Axis::Attribute,
            test,
            predicates,
        } if predicates.is_empty() => {
            attributes.push(test);
            true
        }
        OpKind::AxisStep {
            axis: Axis::Child,
            test,
            predicates,
        } if predicates.is_empty() => {
            children.push(test);
            true
        }
        _ => false,
    }
}

/// The union of steps from `node` on the attribute and the child axes
/// ([`union_of_steps`]): the attributes that pass one of the tests in
/// `attributes`, then the children that pass one of those in
/// `children`. That is document order, and no node comes twice, so the
/// axes are walked once each and nothing is sorted. Every node visited
/// is a chance to stop the query, as in a step.
fn stepped_union(
    node: &NodeHandle,
    attributes: &[&NodeTest],
    children: &[&NodeTest],
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    let ctx = cx.ctx();
    let mut out = Vec::new();
    for (ax, tests) in [(Axis::Attribute, attributes), (Axis::Child, children)] {
        if tests.is_empty() {
            continue;
        }
        axis::each(node, ax, |n| -> R<bool> {
            ctx.interrupt.check(span)?;
            if tests.iter().any(|t| matches(&n, t)) {
                out.push(Item::Node(n));
            }
            Ok(true)
        })?;
    }
    Ok(out)
}

fn set_operation(o: SetOp, lhs: &Op, rhs: &Op, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    // `@* | * | text()`: the steps of a union walk the same children
    // and attributes, so they are walked once for all of them. Without
    // a context node the steps raise their errors below.
    if o == SetOp::Union
        && let Some(Item::Node(node)) = cx.focus.as_ref().map(|f| &f.item)
    {
        let (mut attributes, mut children) = (Vec::new(), Vec::new());
        if union_of_steps(lhs, &mut attributes, &mut children)
            && union_of_steps(rhs, &mut attributes, &mut children)
        {
            return stepped_union(node, &attributes, &children, cx, span);
        }
    }
    let name = match o {
        SetOp::Union => "union",
        SetOp::Intersect => "intersect",
        SetOp::Except => "except",
    };
    let mut a = nodes_of(lhs, cx, name)?;
    let mut b = nodes_of(rhs, cx, name)?;
    let out = match o {
        SetOp::Union => {
            a.append(&mut b);
            a.sort();
            a.dedup();
            a
        }
        SetOp::Intersect | SetOp::Except => {
            b.sort();
            let keep = o == SetOp::Intersect;
            a.retain(|n| b.binary_search(n).is_ok() == keep);
            a.sort();
            a.dedup();
            a
        }
    };
    Ok(out.into_iter().map(Item::Node).collect())
}

fn single_node(op: &Op, cx: &Cx<'_>) -> R<Option<NodeHandle>> {
    let mut v = values(op, cx)?;
    match (v.pop(), v.is_empty()) {
        (None, _) => Ok(None),
        (Some(Item::Node(n)), true) => Ok(Some(n)),
        _ => Err(type_error(
            "an operand of a node comparison is not a single node",
            op.span,
        )),
    }
}

fn node_comparison(o: NodeOrder, lhs: &Op, rhs: &Op, cx: &Cx<'_>, _span: Span) -> R<Option<bool>> {
    let Some(a) = single_node(lhs, cx)? else {
        return Ok(None);
    };
    let Some(b) = single_node(rhs, cx)? else {
        return Ok(None);
    };
    Ok(Some(match o {
        NodeOrder::Is => a == b,
        NodeOrder::Precedes => a < b,
        NodeOrder::Follows => a > b,
    }))
}

/// The statically known namespaces a cast to `xs:QName` resolves its
/// prefix with, innermost last.
pub(crate) struct Prefixes<'n>(&'n [(Arc<str>, Arc<str>)]);

impl urdr_xsd_types::PrefixResolver for Prefixes<'_> {
    fn resolve(&self, prefix: &str) -> Option<String> {
        match self.0.iter().rev().find(|(p, _)| &**p == prefix) {
            Some((_, u)) => Some(u.to_string()),
            None if prefix.is_empty() => Some(String::new()),
            None => None,
        }
    }
}

fn cast<'a>(
    input: &Op,
    target: AtomicType,
    optional: bool,
    castable: bool,
    prefixes: &dyn urdr_xsd_types::PrefixResolver,
    cx: &Cx<'a>,
    span: Span,
) -> Items<'a> {
    // Two values are enough to know the operand is too long. An operand
    // that cannot be atomized raises its error, also for `castable as`.
    let atoms = match atomize_first(eval(input, cx.clone()), 2, input.span) {
        Ok(a) => a,
        Err(e) => return fail(e),
    };
    let value = match atoms.as_slice() {
        [] if optional => {
            return if castable { boolean(Ok(true)) } else { empty() };
        }
        [v] => v,
        _ if castable => return boolean(Ok(false)),
        _ => {
            return fail(type_error(
                "the operand of 'cast as' is not a single atomic value",
                input.span,
            ));
        }
    };
    // Version 1.0 casts a string to xs:QName or xs:NOTATION only when it
    // is written as a literal.
    if cx.q.ctx.version < urdr_xq_syntax::Version::V3_0
        && matches!(target, AtomicType::QName | AtomicType::Notation)
        && matches!(
            value.type_annotation().primitive(),
            AtomicType::String | AtomicType::UntypedAtomic
        )
        && !matches!(&input.kind, OpKind::Literal(_))
    {
        if castable {
            return boolean(Ok(false));
        }
        return fail(type_error(
            "in version 1.0, only a string literal can be cast to xs:QName or xs:NOTATION",
            input.span,
        ));
    }
    if castable {
        return boolean(Ok(urdr_xsd_types::castable(value, target, prefixes)));
    }
    match urdr_xsd_types::cast(value, target, prefixes) {
        Ok(v) => one(Item::Atomic(v)),
        Err(e) => fail(DynamicError::from_xdm(&e, span)),
    }
}

/// A cast to a built-in list type (XPath 3.1, section 19.3.6 of
/// Functions and Operators): a string or untyped value is split at
/// whitespace and each token cast to the item type `item`. The list must
/// not be empty.
fn cast_list(
    input: &Op,
    item: AtomicType,
    optional: bool,
    castable: bool,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    // Two values are enough to know the operand is too long. An operand
    // that cannot be atomized raises its error, also for `castable as`.
    let atoms = atomize_first(eval(input, cx.clone()), 2, input.span)?;
    let result = (|| {
        let value = match atoms.as_slice() {
            [] if optional => return Ok(Vec::new()),
            [v] => v,
            _ => {
                return Err(type_error(
                    "the operand of 'cast as' is not a single atomic value",
                    input.span,
                ));
            }
        };
        split_list(value, item, span)
    })();
    if castable {
        return Ok(vec![Item::Atomic(AtomicValue::boolean(result.is_ok()))]);
    }
    result
}

/// Splits a string or untyped value at whitespace and casts each token
/// to `item`, the item type of a built-in list type, which needs at least
/// one item.
pub(crate) fn split_list(value: &AtomicValue, item: AtomicType, span: Span) -> R<Vec<Item>> {
    let from = value.type_annotation();
    if !(from.is_subtype_of(AtomicType::String) || from == AtomicType::UntypedAtomic) {
        return Err(type_error(
            format!("a value of type xs:{from} cannot be cast to a list type"),
            span,
        ));
    }
    let tokens = value
        .as_str()
        .unwrap_or_default()
        .split(['\x20', '\t', '\n', '\r'])
        .filter(|t| !t.is_empty())
        .map(|t| {
            urdr_xsd_types::cast(&AtomicValue::string(t), item, &urdr_xsd_types::NoPrefixes)
                .map(Item::Atomic)
                .map_err(|e| DynamicError::from_xdm(&e, span))
        })
        .collect::<R<Vec<_>>>()?;
    if tokens.is_empty() {
        return Err(DynamicError::w3c(
            "FORG0001",
            "a list type needs at least one item",
            span,
        ));
    }
    Ok(tokens)
}

/// `cast as xs:numeric`: casting to a union type tries its members in
/// order, and a value that already is one of them stays as it is.
/// `cast as xs:error` and `castable as xs:error`: only the empty
/// sequence, where `?` allows it, gets through.
/// `input cast as T` (or `castable as`) for a simple type `T` of the
/// in-scope schema definitions.
fn cast_schema(
    input: &Op,
    target: &urdr_xq_plan::SchemaTypeRef,
    optional: bool,
    castable: bool,
    prefixes: &Prefixes<'_>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    // Two values are enough to know the operand is too long. An operand
    // that cannot be atomized raises its error, also for `castable as`.
    let atoms = atomize_first(eval(input, cx.clone()), 2, input.span)?;
    let result = (|| {
        let value = match atoms.as_slice() {
            [] if optional => return Ok(Vec::new()),
            [v] => v,
            _ => {
                return Err(type_error(
                    "the operand of 'cast as' is not a single atomic value",
                    input.span,
                ));
            }
        };
        target
            .cast(value, prefixes)
            .map(|values| values.into_iter().map(Item::Atomic).collect())
            .map_err(|(code, message)| DynamicError::w3c(code, message, span))
    })();
    if castable {
        return Ok(vec![Item::Atomic(AtomicValue::boolean(result.is_ok()))]);
    }
    result
}

fn cast_error(input: &Op, optional: bool, castable: bool, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    // Two values are enough to know the operand is too long. An operand
    // that cannot be atomized raises its error, also for `castable as`.
    let atoms = atomize_first(eval(input, cx.clone()), 2, input.span)?;
    if castable {
        return Ok(vec![Item::Atomic(AtomicValue::boolean(
            atoms.is_empty() && optional,
        ))]);
    }
    match atoms.as_slice() {
        [] if optional => Ok(Vec::new()),
        [_] => Err(DynamicError::w3c(
            "FORG0001",
            "no value can be cast to xs:error",
            span,
        )),
        _ => Err(type_error(
            "the operand of 'cast as' is not a single atomic value",
            input.span,
        )),
    }
}

fn cast_numeric<'a>(
    input: &Op,
    optional: bool,
    castable: bool,
    cx: &Cx<'a>,
    span: Span,
) -> Items<'a> {
    // Two values are enough to know the operand is too long. An operand
    // that cannot be atomized raises its error, also for `castable as`.
    let atoms = match atomize_first(eval(input, cx.clone()), 2, input.span) {
        Ok(a) => a,
        Err(e) => return fail(e),
    };
    let value = match atoms.as_slice() {
        [] if optional => return if castable { boolean(Ok(true)) } else { empty() },
        [v] => v,
        _ if castable => return boolean(Ok(false)),
        _ => {
            return fail(type_error(
                "the operand of 'cast as' is not a single atomic value",
                input.span,
            ));
        }
    };
    if value.is_numeric() {
        return if castable {
            boolean(Ok(true))
        } else {
            one(Item::Atomic(value.clone()))
        };
    }
    if castable {
        return boolean(Ok(urdr_xsd_types::castable(
            value,
            AtomicType::Double,
            &NoPrefixes,
        )));
    }
    match urdr_xsd_types::cast(value, AtomicType::Double, &NoPrefixes) {
        Ok(v) => one(Item::Atomic(v)),
        Err(e) => fail(DynamicError::from_xdm(&e, span)),
    }
}

/// Equality of `switch` and `group by` keys: `fn:deep-equal` on single
/// atomic values with the codepoint collation. NaN equals NaN; values
/// that cannot be compared are different.
pub(crate) fn same_key(a: &AtomicValue, b: &AtomicValue, tz: i16) -> bool {
    let nan = |v: &AtomicValue| match v.payload() {
        Payload::Double(d) => d.is_nan(),
        Payload::Float(f) => f.is_nan(),
        _ => false,
    };
    if nan(a) && nan(b) {
        return true;
    }
    let (a, b) = (untyped_as_string(a.clone()), untyped_as_string(b.clone()));
    urdr_xsd_types::compare(&a, &b, Comparison::Eq, tz).unwrap_or(false)
}

fn switch<'a>(
    operand: &'a Op,
    cases: &'a [(Vec<Op>, Op)],
    default: &'a Op,
    cx: Cx<'a>,
    _span: Span,
) -> Items<'a> {
    let tz = cx.ctx().implicit_timezone;
    let value = match operand_atom(operand, &cx) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    for (operands, ret) in cases {
        for o in operands {
            let case = match operand_atom(o, &cx) {
                Ok(v) => v,
                Err(e) => return fail(e),
            };
            let hit = match (&value, &case) {
                (None, None) => true,
                (Some(a), Some(b)) => same_key(a, b, tz),
                _ => false,
            };
            if hit {
                return eval(ret, cx);
            }
        }
    }
    eval(default, cx)
}

/// The case of a typeswitch that the value of `operand` selects, or the
/// default, and the context its result is evaluated in: the case's
/// variable is bound to the value.
pub(crate) fn type_case<'a>(
    operand: &'a Op,
    cases: &'a [TypeCase],
    named: Option<&NamedCases>,
    default: (Option<&urdr_xq_plan::LocalVar>, &'a Op),
    cx: &Cx<'a>,
) -> R<(Cx<'a>, &'a Op)> {
    let value = few(operand, cx)?;
    let items = match &value {
        Few::None => &[],
        Few::One(item) => std::slice::from_ref(item),
        Few::Many(items) => items.as_slice(),
    };
    let (found, rest) = match named {
        Some(named) => named_case(named, cases, items),
        None => (None, cases),
    };
    let (var, ret) = found
        .or_else(|| {
            rest.iter()
                .find(|c| c.types.iter().any(|t| matches_type(items, t)))
        })
        .map_or(default, |c| (c.var.as_ref(), &c.ret));
    let cx = match var {
        Some(v) => cx.with_env(cx.env.bind(v.id, Sequence::from(value.into_vec()))),
        None => cx.clone(),
    };
    Ok((cx, ret))
}

/// Where the table of a typeswitch ([`NamedCases`]) leads for a value:
/// the case that matches it, or else the cases still to be tried in
/// order. Each case of the table matches one element of its name and
/// nothing else, so for an element of another name, and for a value that
/// is not one element, those are the cases after the table's. `cases`
/// are the cases of the typeswitch in the form the caller runs them.
pub(crate) fn named_case<'a, C>(
    named: &NamedCases,
    cases: &'a [C],
    value: &[Item],
) -> (Option<&'a C>, &'a [C]) {
    let rest = cases.get(named.count..).unwrap_or_default();
    let found = match value {
        [Item::Node(n)] if n.kind() == NodeKind::Element => n.name().and_then(|name| {
            let case = named.case(name.namespace().unwrap_or(""), name.local_name())?;
            cases.get(case)
        }),
        _ => None,
    };
    (found, rest)
}

/// The default collation an [`OpKind::Collation`] written at `span`
/// names: `None` is the codepoint collation.
pub(crate) fn collation_named(uri: Option<&str>, cx: &Cx<'_>, span: Span) -> R<Collation> {
    match uri {
        None => Ok(Collation::codepoint()),
        Some(u) => {
            cx.q.find_collation(u)
                .map_err(|e| DynamicError::w3c("FOCH0002", e.to_string(), span))
        }
    }
}

/// Whether the name tests of a catch clause match the error.
pub(crate) fn catches(tests: &[urdr_xq_plan::ErrorTest], e: &DynamicError) -> bool {
    let (namespace, code) = e.code_name();
    tests.iter().any(|(ns, local)| {
        ns.as_deref().is_none_or(|ns| ns == namespace) && local.as_deref().is_none_or(|l| l == code)
    })
}

/// Whether a `catch` clause may catch `error` at all. Urdr's own errors
/// (stopped queries, limits, missing features) are never caught: a query
/// must not be able to hide them.
pub(crate) fn may_be_caught(error: &DynamicError) -> bool {
    !(error.global || (error.raised.is_none() && error.namespace == crate::URDR_NAMESPACE))
}

/// What the variables of a `catch` clause are bound to for `error`, in
/// the order of [`Catch::vars`], and the places of the main module's
/// text if the error was raised in it ([`caught_again`]).
pub(crate) fn caught_values<'a>(
    error: &DynamicError,
    cx: &Cx<'a>,
) -> ([Sequence; 7], Option<&'a dyn crate::ErrorPlaces>) {
    let (code, value) = match &error.raised {
        Some(r) => (r.code.clone(), r.value.to_local_in(&mut cx.q.reading())),
        None => (
            if error.namespace == crate::FILE_NAMESPACE {
                QName::new(Some(crate::FILE_NAMESPACE), Some("file"), error.code)
            } else {
                QName::new(Some(ERR_NAMESPACE), Some("err"), error.code)
            },
            Sequence::empty(),
        ),
    };
    // The place is known only for the main module's own code: the span of
    // an error raised in a library module with a place is one of that
    // module's text, and so are the spans of a program started at run
    // time. (An error that left a scope of the main module, such as a
    // pragma's, is marked as raised in no module with a place.)
    let places = match (&cx.q.ctx.error_places, cx.q.program) {
        (Some(places), 0) if error.module().is_none() => Some(&**places),
        _ => None,
    };
    let place = places.and_then(|p| p.place(error.span));
    let (module, line, column) = match place {
        Some(p) => (
            Sequence::one(AtomicValue::string(p.module.as_str())),
            Sequence::one(AtomicValue::integer(i64::from(p.line))),
            Sequence::one(AtomicValue::integer(i64::from(p.column))),
        ),
        None => (Sequence::empty(), Sequence::empty(), Sequence::empty()),
    };
    let bound = [
        Sequence::one(AtomicValue::qname(code)),
        Sequence::one(AtomicValue::string(error.message.as_str())),
        value,
        module,
        line,
        column,
        Sequence::empty(),
    ];
    (bound, places)
}

/// An error `e` of a `catch` clause that caught an error raised at
/// `origin`. A clause may raise the error again under another code, as
/// code the host generates does: raised where the host knows no place,
/// it stays an error of the place it was first raised in.
pub(crate) fn caught_again(
    mut e: DynamicError,
    places: &dyn crate::ErrorPlaces,
    origin: Span,
) -> DynamicError {
    if e.module().is_none() && places.place(e.span).is_none() {
        e.span = origin;
    }
    e
}

fn try_catch<'a>(body: &'a Op, clauses: &'a [Catch], cx: Cx<'a>) -> Items<'a> {
    // The whole body runs before anything is returned, so that an error
    // anywhere in it is caught.
    match few(body, &cx) {
        Ok(Few::None) => empty(),
        Ok(Few::One(item)) => one(item),
        Ok(Few::Many(v)) => from_vec(v),
        Err(e) => caught(e, clauses, cx),
    }
}

/// What a `try` gives whose body raised `error`: the value of the first
/// clause that catches it, or the error.
fn caught<'a>(error: DynamicError, clauses: &'a [Catch], cx: Cx<'a>) -> Items<'a> {
    if !may_be_caught(&error) {
        return fail(error);
    }
    let Some(clause) = clauses.iter().find(|c| catches(&c.tests, &error)) else {
        return fail(error);
    };
    let (bound, places) = caught_values(&error, &cx);
    let mut env = cx.env.clone();
    for (v, value) in clause.vars.iter().zip(bound) {
        env = env.bind(v.id, value);
    }
    let value = eval(&clause.body, cx.with_env(env));
    match places {
        Some(places) => {
            let origin = error.span;
            Box::new(value.map(move |r| r.map_err(|e| caught_again(e, places, origin))))
        }
        _ => value,
    }
}

/// Whether [`streamed_call`] may answer a call of `function`: it never
/// does for a function of another name. Every name it looks for is
/// listed here.
pub(crate) fn may_stream(function: &urdr_xq_functions::BuiltinFunction) -> bool {
    function.namespace == urdr_xq_functions::Namespace::Fn
        && matches!(
            function.local,
            "count"
                | "exists"
                | "empty"
                | "not"
                | "boolean"
                | "subsequence"
                | "codepoints-to-string"
                | "head"
        )
}

/// Calls of functions that need only part of their first argument read it
/// as a stream: `count($nodes)` holds nothing, and `head` or
/// `subsequence` stop pulling once they have what they return.
fn streamed_call<'a>(
    function: &urdr_xq_functions::BuiltinFunction,
    args: &'a [Op],
    cx: &Cx<'a>,
    span: Span,
) -> Option<Items<'a>> {
    // What the host can count without its nodes: asked first and in every
    // mode, since a host that gave a count may not have read the nodes
    // (XPath 1.0 compatibility mode converts no argument of these three).
    if urdr_xq_plan::counts_its_argument(function, args.len())
        && let Some(n) = host_count(&args[0], cx)
    {
        return Some(match (function.local, n) {
            (_, Err(e)) => fail(e),
            ("count", Ok(n)) => one(Item::Atomic(AtomicValue::integer(
                i64::try_from(n).unwrap_or(i64::MAX),
            ))),
            (local, Ok(n)) => boolean(Ok((n > 0) == (local == "exists"))),
        });
    }
    // XPath 1.0 compatibility mode converts the arguments first, which
    // the general call does.
    if function.namespace != urdr_xq_functions::Namespace::Fn || cx.xpath1() {
        return None;
    }
    let input = args.first()?;
    // `not` and `boolean` read their argument as far as a condition
    // does, instead of holding all of it first.
    if asks_truth(function, args, cx) {
        return Some(boolean(
            truth_at(input, cx, span).map(|b| b == (function.local == "boolean")),
        ));
    }
    if matches!(
        (function.local, args.len()),
        ("count", 1) | ("subsequence", 2 | 3)
    ) {
        let known = if function.local == "count" {
            known_range(input, cx)
        } else {
            known_subsequence(args, cx, span)
        };
        if let Some(r) = known {
            return Some(match (function.local, r) {
                (_, Err(e)) => fail(e),
                ("count", Ok(None)) => one(Item::Atomic(AtomicValue::integer(0i64))),
                ("count", Ok(Some((a, b)))) => {
                    let n = b.sub(&a).add(&urdr_xdm::Integer::from(1i64));
                    one(Item::Atomic(AtomicValue::integer(n)))
                }
                (_, Ok(None)) => empty(),
                (_, Ok(Some((a, b)))) => integers(a, b, cx, span),
            });
        }
    }
    // `count($v)`: a bound sequence, local or global, knows its length.
    if let ("count", 1) = (function.local, args.len())
        && let Some(value) = bound_value(input, cx)
    {
        return Some(match value {
            Ok(value) => one(Item::Atomic(AtomicValue::integer(
                i64::try_from(value.len()).unwrap_or(i64::MAX),
            ))),
            Err(e) => fail(e),
        });
    }
    // Only the calls handled below may evaluate the argument: building
    // the iterator can already run it (a function call or a conditional
    // is evaluated eagerly), so evaluating it here and then falling back
    // to `call` would run it twice, and nested calls would double the
    // work at every level.
    if !matches!(
        (function.local, args.len()),
        (
            "codepoints-to-string" | "count" | "exists" | "empty" | "head",
            1
        ) | ("subsequence", 2 | 3)
    ) {
        return None;
    }
    let mut items = eval(input, cx.clone());
    Some(match (function.local, args.len()) {
        // Read in pieces, so that a long argument with an invalid code
        // point fails there rather than being held whole first.
        ("codepoints-to-string", 1) => {
            let mut out = String::new();
            let mut piece = Vec::new();
            loop {
                let next = items.next();
                let done = next.is_none();
                match next {
                    Some(Err(e)) => return Some(fail(e)),
                    Some(Ok(item)) => piece.push(item),
                    None => {}
                }
                if piece.len() >= 4096 || (done && !piece.is_empty()) {
                    match crate::functions::builtin(
                        function,
                        vec![std::mem::take(&mut piece)],
                        cx,
                        span,
                    ) {
                        Ok(v) => {
                            if let [Item::Atomic(a)] = v.as_slice() {
                                out.push_str(a.as_str().unwrap_or_default());
                            }
                        }
                        Err(e) => return Some(fail(e)),
                    }
                }
                if done {
                    break;
                }
            }
            one(Item::Atomic(AtomicValue::string(out)))
        }
        ("count", 1) => {
            let mut n: i64 = 0;
            for r in items {
                if let Err(e) = r {
                    return Some(fail(e));
                }
                n += 1;
            }
            one(Item::Atomic(AtomicValue::integer(n)))
        }
        ("exists" | "empty", 1) => match items.next().transpose() {
            Ok(first) => boolean(Ok(first.is_some() == (function.local == "exists"))),
            Err(e) => fail(e),
        },
        ("head", 1) => Box::new(items.take(1)),
        ("subsequence", 2 | 3) => {
            let bound = |op: &Op| few(op, cx).map(Sequence::from);
            let bounds = bound(&args[1]).and_then(|start| {
                let length = args.get(2).map(bound).transpose()?;
                urdr_xq_functions::builtins::subsequence_bounds(&start, length.as_ref())
                    .map_err(|e| xdm_error(&e, span))
            });
            let (start, end) = match bounds {
                Ok(b) => b,
                Err(e) => return Some(fail(e)),
            };
            // A bound sequence is sliced where it is, instead of reading
            // it from the first item to `start` on every call (which makes
            // a loop over groups of a long sequence quadratic).
            if let Some(value) = bound_value(input, cx) {
                return Some(match value {
                    Ok(value) => slice(&value, start, end),
                    Err(e) => fail(e),
                });
            }
            let mut position = 0usize;
            #[allow(clippy::cast_precision_loss)] // Positions beyond 2^53 are unreachable.
            Box::new(
                items
                    .map_while(move |r| {
                        position += 1;
                        let p = position as f64;
                        (p < end).then_some((p, r))
                    })
                    .filter(move |(p, r)| r.is_err() || *p >= start)
                    .map(|(_, r)| r),
            )
        }
        _ => return None,
    })
}

/// The items of `value` at positions `p` (from 1) with `start <= p < end`,
/// as `fn:subsequence` takes them after rounding its arguments.
fn slice<'a>(value: &Sequence, start: f64, end: f64) -> Items<'a> {
    #[allow(clippy::cast_precision_loss)] // Positions beyond 2^53 are unreachable.
    let len = value.len() as f64;
    // NaN bounds select nothing: every comparison with them is false.
    if start.is_nan() || end.is_nan() {
        return empty();
    }
    let first = start.max(1.0).ceil();
    let last = end.min(len + 1.0).ceil();
    if first.partial_cmp(&last) != Some(std::cmp::Ordering::Less) {
        return empty();
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // In 1..=len + 1.
    let (from, to) = (first as usize - 1, last as usize - 1);
    let part = value.subsequence(from, to - from);
    Box::new((0..part.len()).filter_map(move |i| part.get(i).cloned().map(Ok)))
}

/// A call of a built-in function: the arguments are evaluated first.
fn call(
    function: &urdr_xq_functions::BuiltinFunction,
    args: &[Op],
    cx: &Cx<'_>,
    span: Span,
) -> R<Few> {
    if let Some(out) = crate::functions::library_call(function, args, cx, span) {
        return out;
    }
    let args = args.iter().map(|a| listed(a, cx)).collect::<R<Vec<_>>>()?;
    crate::functions::builtin(function, args, cx, span).map(Few::from)
}

/// An argument of a built-in function as the list the function is given.
/// An operator of [`single`] gives its one item directly, counted against
/// the memory limit as [`values`] counts it.
fn listed(op: &Op, cx: &Cx<'_>) -> R<Vec<Item>> {
    if may_be_single(op)
        && let Some(value) = single(op, cx)
    {
        return match value? {
            None => Ok(Vec::new()),
            Some(item) => {
                cx.ctx()
                    .interrupt
                    .reserve(crate::item_size(&item), op.span)?;
                Ok(vec![item])
            }
        };
    }
    values(op, cx)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;

    /// What a run shares between its threads may go to another thread
    /// and be used from several at once. The compiler checks it here for
    /// every table and every value in them; a table that held something
    /// one thread must keep to itself would not compile.
    #[test]
    fn what_a_run_shares_may_be_used_by_several_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<Wide>();
        shared::<Program>();
    }

    /// The plan of the query `q`.
    fn plan_of(q: &str) -> Op {
        let module = urdr_xq_analyze::analyze_query(
            q,
            &urdr_xq_analyze::StaticContext::new(
                urdr_xq_syntax::Language::XQuery,
                urdr_xq_syntax::Version::V3_1,
            ),
            &urdr_xq_analyze::NoModules,
        )
        .unwrap();
        urdr_xq_plan::lower(&module).unwrap()
    }

    /// A query whose function divides a loop each of the five times it
    /// is called, under [`several`].
    const LOOPS: &str = "declare function local:each($s) {
           for $x in $s return sum(for $i in 1 to 300 return $i mod 7) + $x
         };
         sum(for $k in 1 to 5 return sum(local:each(1 to 8)))";

    /// A context under which every loop is divided among four threads.
    fn several() -> DynamicContext {
        DynamicContext {
            cores: std::num::NonZeroUsize::new(4),
            cores_from: Some(0),
            ..DynamicContext::default()
        }
    }

    /// The helper threads of a run live from the first loop that is
    /// divided to the end of the evaluation, and not longer: when the
    /// thread that began the run lets go of it, no thread holds anything
    /// of the run.
    #[test]
    fn the_helpers_of_a_run_end_with_its_evaluation() {
        let plan = plan_of(LOOPS);
        let context = several();
        let (body, cx) = start(&plan, &context, Rc::default()).unwrap();
        let wide = Arc::clone(&cx.q.shared.wide);
        assert_eq!(wide.helpers.started_and_users(), (0, 1));
        let (items, held) = collected_body(&plan, body, cx, &context).unwrap();
        assert!(format!("{items:?}").contains("36300"), "{items:?}");
        drop(held);
        // Every state of the run is gone with the evaluation, the
        // helpers' too: this is the last holder of what the run shared.
        assert_eq!(wide.helpers.started_and_users(), (0, 0));
        assert_eq!(Arc::strong_count(&wide), 1);
    }

    /// While the evaluation lasts the helpers wait for the next loop: a
    /// run with five divided loops has started three threads at most,
    /// which have read the run's dynamic context once.
    #[test]
    fn the_helpers_of_a_run_wait_for_its_next_loop() {
        let plan = plan_of(LOOPS);
        let context = several();
        let (body, cx) = start(&plan, &context, Rc::default()).unwrap();
        // The state the thread keeps holds the evaluation in the run.
        let shared = cx.q.shared.clone();
        collected_body(&plan, body, cx, &context).unwrap();
        let (started, users) = shared.helpers().started_and_users();
        assert!((1..=3).contains(&started), "{started} helpers were started");
        assert_eq!(users, 1);
        assert!(shared.wide.context.get().is_some());
        let wide = Arc::clone(&shared.wide);
        drop(shared);
        assert_eq!(wide.helpers.started_and_users(), (0, 0));
        assert_eq!(Arc::strong_count(&wide), 1);
    }

    /// A run that has ended and is kept has no helper threads: they
    /// ended with the evaluation. A thread holds its own state of the
    /// kept run, and no other thread holds anything of it.
    #[test]
    fn a_kept_run_has_no_helpers_waiting() {
        let (items, kept) = run_kept(Arc::new(plan_of(LOOPS)), several()).unwrap();
        assert_eq!(items.len(), 1);
        let wide = Arc::clone(&kept.0.wide);
        assert_eq!(wide.helpers.started_and_users(), (0, 0));
        // The kept run, this thread's own state of it, and this test.
        assert_eq!(Arc::strong_count(&wide), 3);
        drop(kept);
        forget_gone_runs();
        assert_eq!(Arc::strong_count(&wide), 1);
    }

    /// A global variable has the first value kept for it, for every
    /// thread of the run: a second value is given up for the first, and
    /// a thread that has not read the variable yet finds that value in
    /// the run's table.
    #[test]
    fn a_global_variable_has_the_first_value_kept_for_it() {
        let plan = Op {
            kind: OpKind::Empty,
            span: Span { start: 0, end: 0 },
        };
        let context = DynamicContext::default();
        let (_, cx) = start(&plan, &context, Rc::default()).unwrap();
        let name = VarName {
            namespace: Arc::from(""),
            local: Arc::from("v"),
        };
        let string = |s: &str| Sequence::one(Item::Atomic(AtomicValue::string(s)));
        let text = |s: &Sequence| s.iter().map(|i| format!("{i:?}")).collect::<String>();
        assert!(cx.q.global(&name).is_none());
        let first = cx.q.keep_global(&name, string("first"));
        assert_eq!(text(&first), text(&string("first")));
        let second = cx.q.keep_global(&name, string("second"));
        assert_eq!(text(&second), text(&string("first")));
        assert_eq!(text(&cx.q.global(&name).unwrap()), text(&string("first")));
        // The thread has the value to itself until the run is opened to
        // other threads, and then the run's table has it.
        assert!(cx.q.known.lock().is_empty());
        cx.q.open();
        assert_eq!(cx.q.known.lock().len(), 1);
        // The same run as a thread sees it that has read nothing yet.
        let other = Shared {
            locals: Rc::default(),
            ..cx.q.shared.clone()
        };
        let program = other.program(0).unwrap();
        let q = other.query(&context, 0, program);
        assert!(q.globals.borrow().is_empty());
        assert_eq!(text(&q.global(&name).unwrap()), text(&string("first")));
        // It keeps the value from then on, and reads it without the table.
        assert_eq!(q.globals.borrow().len(), 1);
        // A variable of another name is not known.
        let other_name = VarName {
            namespace: Arc::from("urn:x"),
            local: Arc::from("v"),
        };
        assert!(q.global(&other_name).is_none());
        // A program the run does not have.
        assert!(other.program(1).is_none());
    }

    /// A call of a `memo` function has the first result kept for it, for
    /// every thread of the run: a second result is given up for the
    /// first, and a thread that has not made the call yet finds that
    /// result in the run's table and keeps it.
    #[test]
    fn a_memo_call_has_the_first_result_kept_for_it() {
        let plan = Op {
            kind: OpKind::Empty,
            span: Span { start: 0, end: 0 },
        };
        let context = DynamicContext::default();
        let (_, cx) = start(&plan, &context, Rc::default()).unwrap();
        let string = |s: &str| Sequence::one(Item::Atomic(AtomicValue::string(s)));
        let text = |s: &Sequence| s.iter().map(|i| format!("{i:?}")).collect::<String>();
        let key = |function: usize| -> MemoKey { (0, function, vec![MemoItem::End]) };
        let own = &cx.q.shared;
        assert!(own.memo(&key(7)).is_none());
        assert!(own.keep_memo(key(7), string("first"), false).is_none());
        // A result the thread keeps to itself, before the run is open.
        assert!(own.keep_memo(key(5), string("fifth"), true).is_none());
        assert_eq!(text(&own.memo(&key(7)).unwrap()), text(&string("first")));
        let given_up = own.keep_memo(key(7), string("again"), false).unwrap();
        assert_eq!(text(&given_up), text(&string("first")));
        // The thread has the result to itself until the run is opened to
        // other threads, and then the run's table has it.
        assert!(own.memos.lock().is_empty());
        own.open();
        assert_eq!(own.memos.lock().len(), 1);
        // The same run as a thread sees it that has made no call yet.
        let other = Shared::of(Arc::clone(&own.wide), Rc::default());
        assert!(other.memo.borrow().is_empty());
        let given_up = other.keep_memo(key(7), string("second"), false).unwrap();
        assert_eq!(text(&given_up), text(&string("first")));
        // It has the first result from then on, without the run's table.
        assert_eq!(other.memo.borrow().len(), 1);
        assert_eq!(text(&other.memo(&key(7)).unwrap()), text(&string("first")));
        // A third thread reads it from the run's table, and keeps it.
        let third = Shared::of(Arc::clone(&own.wide), Rc::default());
        assert_eq!(text(&third.memo(&key(7)).unwrap()), text(&string("first")));
        assert_eq!(third.memo.borrow().len(), 1);
        // Another function's call is another call.
        assert!(third.memo(&key(8)).is_none());
        assert!(third.keep_memo(key(8), string("eighth"), false).is_none());
        assert_eq!(text(&own.memo(&key(8)).unwrap()), text(&string("eighth")));
        // What a thread keeps to itself is its result and no other
        // thread's, before the run is open and after: the run's table
        // never has it.
        assert_eq!(text(&own.memo(&key(5)).unwrap()), text(&string("fifth")));
        assert!(third.memo(&key(5)).is_none());
        assert!(third.keep_memo(key(9), string("ninth"), true).is_none());
        assert!(own.memo(&key(9)).is_none());
        assert!(
            own.keep_memo(key(9), string("another ninth"), true)
                .is_none()
        );
        assert_eq!(text(&third.memo(&key(9)).unwrap()), text(&string("ninth")));
        assert_eq!(own.memos.lock().len(), 2);
    }

    /// A thread that comes to a call of a `memo` function another
    /// thread is computing waits for that thread's result and takes it
    /// from the run's table. A thread does not wait for itself, takes
    /// no claim in a run no other thread reads, and gives its claims up
    /// before it waits for another thread.
    #[test]
    fn a_memo_call_another_thread_computes_is_waited_for() {
        use std::sync::atomic::Ordering::SeqCst;
        let span = Span { start: 0, end: 0 };
        let plan = Op {
            kind: OpKind::Empty,
            span,
        };
        let context = DynamicContext::default();
        let (_, cx) = start(&plan, &context, Rc::default()).unwrap();
        let string = |s: &str| Sequence::one(Item::Atomic(AtomicValue::string(s)));
        let text = |s: &Sequence| s.iter().map(|i| format!("{i:?}")).collect::<String>();
        let key = |function: usize| -> MemoKey { (0, function, vec![MemoItem::End]) };
        let own = &cx.q.shared;
        let interrupt = &context.interrupt;
        let claimed_in = |key: &MemoKey| {
            let (place, _) = Claims::place(key);
            own.wide.claims.places.get().unwrap()[place].load(SeqCst)
        };
        assert!(matches!(
            own.claim_memo(&key(1), interrupt, span),
            Ok(Claimed::Free)
        ));
        assert!(own.wide.claims.places.get().is_none());
        own.open();
        let Ok(Claimed::Mine(claim)) = own.claim_memo(&key(1), interrupt, span) else {
            panic!("the call is no one's yet");
        };
        assert_eq!(claimed_in(&key(1)), Claims::place(&key(1)).1);
        // A call inside the computation of the same call.
        assert!(matches!(
            own.claim_memo(&key(1), interrupt, span),
            Ok(Claimed::Free)
        ));
        // Another thread comes to the call, and sleeps until this one
        // has kept its result and given the claim up.
        let waited = std::thread::scope(|threads| {
            let wide = Arc::clone(&own.wide);
            let interrupt = interrupt.clone();
            let other = threads.spawn(move || {
                let other = Shared::of(wide, Rc::default());
                match other.claim_memo(&key(1), &interrupt, span) {
                    Ok(Claimed::Found(found)) => {
                        found.iter().map(|i| format!("{i:?}")).collect::<String>()
                    }
                    Ok(Claimed::Mine(_)) => "claimed".into(),
                    Ok(Claimed::Free) => "free".into(),
                    Err(_) => "stopped".into(),
                }
            });
            while own.wide.claims.sleeping.load(SeqCst) == 0 {
                std::thread::yield_now();
            }
            assert!(own.keep_memo(key(1), string("first"), false).is_none());
            drop(claim);
            other.join().unwrap()
        });
        assert_eq!(waited, text(&string("first")));
        assert_eq!(claimed_in(&key(1)), 0);
        // A thread that has to wait gives its claims up; the thread that
        // takes one of them keeps it when the first computation ends.
        let Ok(Claimed::Mine(claim)) = own.claim_memo(&key(2), interrupt, span) else {
            panic!("the call is no one's yet");
        };
        own.release_claims();
        assert_eq!(claimed_in(&key(2)), 0);
        let other = Shared::of(Arc::clone(&own.wide), Rc::default());
        let Ok(Claimed::Mine(theirs)) = other.claim_memo(&key(2), interrupt, span) else {
            panic!("the call was given up");
        };
        drop(claim);
        assert_eq!(claimed_in(&key(2)), Claims::place(&key(2)).1);
        drop(theirs);
        assert_eq!(claimed_in(&key(2)), 0);
    }

    /// What a thread keeps for a program of its run is the same each
    /// time it looks at that program, and another program has its own.
    #[test]
    fn a_thread_keeps_one_state_for_each_program_of_its_run() {
        let plan = Op {
            kind: OpKind::Empty,
            span: Span { start: 0, end: 0 },
        };
        let context = DynamicContext::default();
        let (_, cx) = start(&plan, &context, Rc::default()).unwrap();
        let shared = &cx.q.shared;
        let a = shared.local(0);
        let far = shared.local(3);
        let b = shared.local(0);
        assert!(Rc::ptr_eq(&a.globals, &b.globals));
        assert!(Rc::ptr_eq(&a.keyed, &b.keyed));
        assert!(Rc::ptr_eq(&a.evaluating, &b.evaluating));
        assert!(Rc::ptr_eq(&a.lookup, &b.lookup));
        assert!(!Rc::ptr_eq(&a.globals, &far.globals));
        assert!(Rc::ptr_eq(&far.lookup, &shared.local(3).lookup));
        // The query's own state is that of program 0.
        assert!(Rc::ptr_eq(&cx.q.globals, &a.globals));
        assert!(Rc::ptr_eq(&cx.q.lookup, &a.lookup));
    }

    /// A kept run is in the table of the process while it is kept, and a
    /// thread has its own state of it from when it ran it or first called
    /// into it until the run is let go.
    #[test]
    fn a_run_that_is_let_go_leaves_the_tables() {
        let keep = || {
            let plan = Op {
                kind: OpKind::Empty,
                span: Span { start: 0, end: 0 },
            };
            run_kept(Arc::new(plan), DynamicContext::default()).map(|(_, kept)| kept)
        };
        let here = || HERE.with(|all| all.borrow().len());
        // A thread of its own, whose table no other test fills.
        std::thread::spawn(move || {
            assert_eq!(here(), 0);
            let one = keep().unwrap();
            let two = keep().unwrap();
            let (first, second) = (one.0.wide.run, two.0.wide.run);
            assert_eq!(here(), 2);
            assert!(kept(first).is_some() && kept(second).is_some());
            drop(one);
            assert_eq!(here(), 1);
            assert!(kept(first).is_none() && kept(second).is_some());
            drop(two);
            assert_eq!(here(), 0);
            assert!(kept(second).is_none());
        })
        .join()
        .unwrap();
    }

    /// A thread that called into a run another thread keeps has a state
    /// of its own for it, the same one at every call. When the run is let
    /// go elsewhere, the thread lets its state go the next time it starts
    /// a run or enters a kept one.
    #[test]
    fn a_thread_lets_go_of_a_run_that_was_dropped_elsewhere() {
        let plan = Op {
            kind: OpKind::Empty,
            span: Span { start: 0, end: 0 },
        };
        let (_, run) = run_kept(Arc::new(plan), DynamicContext::default()).unwrap();
        let number = run.0.wide.run;
        let (drop_it, dropped) = std::sync::mpsc::channel::<()>();
        let (entered, has_entered) = std::sync::mpsc::channel::<()>();
        let other = std::thread::spawn(move || {
            let here = || HERE.with(|all| all.borrow().len());
            assert_eq!(here(), 0);
            let first = kept(number).unwrap().here();
            let again = kept(number).unwrap().here();
            assert_eq!(here(), 1);
            // One state, which shares the run's.
            assert!(Rc::ptr_eq(&first.0.locals, &again.0.locals));
            assert!(Arc::ptr_eq(&first.0.wide, &kept(number).unwrap().wide));
            drop((first, again));
            entered.send(()).unwrap();
            dropped.recv().unwrap();
            assert!(kept(number).is_none());
            assert_eq!(here(), 1);
            forget_gone_runs();
            assert_eq!(here(), 0);
        });
        has_entered.recv().unwrap();
        drop(run);
        drop_it.send(()).unwrap();
        other.join().unwrap();
    }
}
