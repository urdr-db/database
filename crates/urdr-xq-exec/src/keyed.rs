//! Filters answered from a hash index of their input.
//!
//! A filter such as `$tracks[artist = $a]`, evaluated once for each value
//! of an outer loop, compares every item of `$tracks` with `$a` each
//! time. When the predicate has the shape [`urdr_xq_plan::keyed_predicate`]
//! recognises (one side, the key, depends only on the item; the other,
//! the probe, not at all), and the filter runs a second time over the
//! same sequence, the evaluator computes the key of every item once, keeps
//! the positions of the items by key in a hash table, and from then on
//! answers the filter by looking up the probe's values. A query that
//! looked up `n` items `m` times then does about `n + m` units of work
//! instead of `n × m`.
//!
//! The sequence need not sit in a variable. A join written with a path,
//!
//! ```xquery
//! for $p in $d/p return $d/q[@n = $p/@n]
//! ```
//!
//! filters the nodes of `$d/q` on every turn, and they are the same
//! nodes each time: the path reads only `$d`, which does not change in
//! the loop. Where [`urdr_xq_plan::repeatable`] says what an input
//! reads (the context item, local variables), the evaluator remembers
//! their values ([`Dep`]). When the filter, or the step with its
//! predicate, runs again and they are all the same, it evaluates the
//! input once more, in full, and indexes it as it would a variable's
//! sequence, keeping the items that have a key. They are dropped as soon
//! as the filter runs with other values. Because indexing reads the
//! whole input, it waits until the plain runs have read that much
//! between them ([`Stage::Seen`]): a query that only ever takes the
//! first match of a long input keeps stopping there.
//!
//! The index answers exactly what the comparison would: it is used only
//! where `=` on the values is equality of their strings, that is when every
//! key and probe value is an `xs:string`, `xs:untypedAtomic` or
//! `xs:anyURI` (or a type derived from them), the default collation is the
//! Unicode code point collation and XPath 1.0 compatibility mode is off.
//! Anything else (a number among the keys, an error while computing them
//! or the input, a memory limit the index would pass) falls back to
//! testing each item, which gives the result and the errors the query
//! would have had without the index.
//!
//! Each thread of a run keeps what it knows of its filters to itself
//! ([`KeyedCache`]), since that is read for every item. Where several
//! threads may work on the run (`DynamicContext::cores`), a thread that
//! builds an index also gives it to the run ([`SharedIndexes`]), and a
//! thread that comes to a filter it has no index for looks there before
//! it builds one: it takes the index if its input reads the values the
//! index was built with. A thread started for the turns of a loop would
//! otherwise build every index its turns use again.

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use urdr_xdm::{
    AtomicType, AtomicValue, Item, NodeHandle, SentNode, SentSequence, Sequence, SequenceIdentity,
};
use urdr_xq_plan::{Axis, FunctionFacts, NodeTest, Op, OpKind, Reads, Span};

use crate::eval::{Cx, Focus, atomize, axis_step_counted, eval, global_sequence, sorted_nodes};
use crate::{Items, Reservation, item_size};

/// Inputs shorter than this are filtered item by item: an index would
/// save little.
const MIN_ITEMS: usize = 16;

/// The most items of a computed input that are read to build an index.
/// A longer input is filtered item by item, as it is read: keeping it
/// would take memory the query never needed (`(1 to 1000000000)[. = $n]`
/// streams), and a query may have no memory limit to stop that.
const MAX_INPUT: usize = 1 << 22;

/// The most indexes one program keeps at a time, so that a query with
/// many filters cannot hold memory without bound. Each is also counted
/// against the query's memory limit.
const MAX_INDEXES: usize = 32;

/// What one program of a run knows about its filters and filtering
/// steps, by the address of the operator in the plan (the filter, or
/// the step of a path).
#[derive(Default)]
pub(crate) struct KeyedCache {
    sites: HashMap<usize, Entry, BuildHasherDefault<AddressHasher>>,
    /// How many entries hold an index.
    built: usize,
}

/// Hashes the address that names a site. A site is looked up every
/// time it runs, which for a path in a predicate is once for each node
/// tested, so the general hash of a `HashMap` would cost more than the
/// rest of the lookup.
#[derive(Default)]
struct AddressHasher(u64);

impl Hasher for AddressHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(u64::from(*b));
        }
    }

    fn write_u64(&mut self, n: u64) {
        // Addresses differ in their middle bits: multiply to spread
        // them upwards, and fold the top half down for the low bits a
        // table picks its slot by.
        let h = (self.0 ^ n).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = h ^ (h >> 32);
    }

    fn write_usize(&mut self, n: usize) {
        self.write_u64(u64::try_from(n).unwrap_or(u64::MAX));
    }
}

/// After this many runs in a row that each found other values than the
/// run before, a site is looked at only now and then ([`Known::skip`]).
const CHURN: u32 = 8;

/// The most runs a site lets pass between two looks.
const MAX_SKIP: u32 = 1024;

enum Entry {
    /// The site does not have the shape, or its input or keys could not
    /// be indexed: always filter item by item.
    Never,
    /// The site can be indexed, and has run.
    Known(Known),
}

/// A site an index can answer, as it last ran.
struct Known {
    shape: Rc<Shape>,
    /// The values the input read then.
    state: Vec<Dep>,
    /// What is known of the input it has with those values.
    stage: Stage,
    /// How settled it is that the values change from run to run: the
    /// runs in a row that found other values than the run before,
    /// doubled each time from [`CHURN`] on.
    ///
    /// A path inside a predicate, `$d/d[a/b[@n = $x]]`, starts from
    /// another node every time and is never asked twice about the same
    /// one. Noting and comparing its values on each run would cost a
    /// query made of such paths several percent for nothing. So once the
    /// values have changed [`CHURN`] times running, the site lets
    /// `skip` runs pass untouched, then notes the values of one run and
    /// compares them on the next: if they changed again it lets twice
    /// as many pass, up to [`MAX_SKIP`]. If they did not, it is back to
    /// normal. A site that settles on one input after a long time of
    /// changing ones is therefore indexed up to [`MAX_SKIP`] runs late.
    misses: u32,
    /// Runs still to let pass without looking.
    skip: u32,
    /// Runs were let pass since `state` was noted, so its values say
    /// nothing about the run before this one.
    stale: bool,
}

enum Stage {
    /// The input has not been indexed yet.
    ///
    /// Indexing a computed input reads all of it, which a query that
    /// only takes the first match of each lookup (`(...)[1]`,
    /// `exists(...)`) never does. So the plain evaluations count what
    /// they read of the input in `work`, and an index is tried only when
    /// reading that much again finds the end of the input: then
    /// indexing costs no more than the lookups so far have. A try that
    /// finds the input longer gives up and leaves `tried` at the count
    /// it had, and the next one waits for twice that, so all the tries
    /// together read less than twice what the plain evaluations did.
    Seen {
        /// Items of the input read so far; `usize::MAX` for a
        /// variable's sequence, which is there in any case.
        work: Work,
        /// The count at the last try that found the input longer.
        tried: usize,
    },
    /// The input is too short to index.
    Short,
    /// The input, indexed by key: a variable's whole sequence, or the
    /// items of a computed input that have a key.
    Built {
        input: Sequence,
        index: Arc<KeyIndex>,
    },
}

/// An index a thread of the run built, with the values its input read
/// then ([`Known::state`]): another thread whose input reads the same
/// values takes it in place of building its own. Every thread reads
/// it, so the values are in the form that crosses threads (decision
/// `values-per-thread`).
#[derive(Clone)]
pub(crate) struct SharedIndex {
    state: Vec<SentDep>,
    input: SentSequence,
    index: Arc<KeyIndex>,
}

/// A [`Dep`] in the form that crosses threads.
#[derive(Clone)]
enum SentDep {
    Absent,
    Empty,
    Node(SentNode),
    /// A sequence of several items, by its sent form: a thread that read
    /// that form has the sequence, and knows it by its storage again.
    Many(SentSequence),
    Other,
}

impl Dep {
    /// The value in the form that crosses threads.
    fn to_sent(&self, cx: &Cx<'_>) -> SentDep {
        match self {
            Dep::Absent => SentDep::Absent,
            Dep::Empty => SentDep::Empty,
            Dep::Node(n) => SentDep::Node(n.to_sent()),
            // A sequence that is gone is not met again.
            Dep::Many(id) => id.sequence().map_or(SentDep::Other, |sequence| {
                SentDep::Many(sequence.to_sent_in(&mut cx.q.sending()))
            }),
            Dep::Other => SentDep::Other,
        }
    }
}

impl SentDep {
    /// The value as this thread knows it: a sequence only if the thread
    /// has read it, since it is one the thread holds that is asked
    /// about.
    fn to_local(&self, cx: &Cx<'_>) -> Dep {
        match self {
            SentDep::Absent => Dep::Absent,
            SentDep::Empty => Dep::Empty,
            SentDep::Node(n) => Dep::Node(n.to_local()),
            SentDep::Many(sent) => {
                let known = cx.q.crossed.borrow().local(sent);
                known
                    .and_then(|sequence| sequence.identity())
                    .map_or(Dep::Other, Dep::Many)
            }
            SentDep::Other => Dep::Other,
        }
    }
}

/// The indexes the threads of a run share, by program and site
/// ([`crate::eval::Wide::indexes`]). A run that one thread works on
/// puts nothing here.
pub(crate) type SharedIndexes = HashMap<(usize, usize), SharedIndex>;

/// The index another thread built for the site `id`, if its input read
/// the values it reads where `cx` evaluates.
fn shared(id: usize, shape: &Shape, cx: &Cx<'_>) -> Option<(Sequence, Arc<KeyIndex>)> {
    if !cx.shares_indexes() {
        return None;
    }
    let found = cx.q.indexes.lock().get(&(cx.q.program, id)).cloned()?;
    let state: Vec<Dep> = found.state.iter().map(|dep| dep.to_local(cx)).collect();
    same(&shape.reads, &state, cx).then(|| {
        let input = found.input.to_local_in(&mut cx.q.reading());
        (input, found.index)
    })
}

/// Gives the index this thread built for the site `id` to the other
/// threads of the run, if there can be any. The table holds at most
/// [`MAX_INDEXES`] sites; an index of a site it has replaces the one
/// there.
fn share(id: usize, state: &[Dep], input: &Sequence, index: &Arc<KeyIndex>, cx: &Cx<'_>) {
    if !cx.shares_indexes() {
        return;
    }
    let key = (cx.q.program, id);
    {
        let all = cx.q.indexes.lock();
        if all.len() >= MAX_INDEXES && !all.contains_key(&key) {
            return;
        }
    }
    // Made before the table is locked: it reads all of the input.
    let shared = SharedIndex {
        state: state.iter().map(|dep| dep.to_sent(cx)).collect(),
        input: input.to_sent_in(&mut cx.q.sending()),
        index: Arc::clone(index),
    };
    let mut all = cx.q.indexes.lock();
    if all.len() < MAX_INDEXES || all.contains_key(&key) {
        all.insert(key, shared);
    }
}

impl Known {
    /// A site whose input had `state` on its last run, which is known
    /// to have been the same as on the run before it.
    fn new(shape: Rc<Shape>, state: Vec<Dep>, stage: Stage) -> Self {
        Known {
            shape,
            state,
            stage,
            misses: 0,
            skip: 0,
            stale: false,
        }
    }

    /// Notes the values the input reads where `cx` evaluates, which
    /// are not those of the last run, and starts counting again. A
    /// variable's sequence (`held`) is indexed the next time it comes; a
    /// computed input once that pays ([`Stage::Seen`]).
    ///
    /// A site whose values change on every run (a path from the context
    /// node of an outer step) comes here each time, so this allocates
    /// nothing when it can help it.
    fn restate<'a>(&mut self, held: bool, cx: &Cx<'a>) -> Answer<'a> {
        self.state.clear();
        self.state.extend(state(&self.shape.reads, cx));
        let start = if held { usize::MAX } else { 0 };
        let work = match &mut self.stage {
            Stage::Seen { work, tried } => {
                *tried = 0;
                // An evaluation still running keeps its own count.
                match Rc::get_mut(work) {
                    Some(count) => count.set(start),
                    None => *work = Rc::new(Cell::new(start)),
                }
                Rc::clone(work)
            }
            stage => {
                let work = Rc::new(Cell::new(start));
                *stage = Stage::Seen {
                    work: Rc::clone(&work),
                    tried: 0,
                };
                work
            }
        };
        if held {
            Answer::Plain
        } else {
            Answer::Watch(work)
        }
    }
}

/// What the plan says about a site, worked out the first time it runs.
struct Shape {
    /// Which of a step's predicates the index answers (0 for a filter).
    at: usize,
    /// Which side of that comparison is the key.
    key_is_lhs: bool,
    /// The key reads the context position or size.
    positional: bool,
    /// What the input reads: while those are the same, so is the input.
    reads: Reads,
}

/// The value of something an input reads, as far as it can be
/// recognised when it comes again.
#[derive(Clone)]
enum Dep {
    /// No context item, or a variable that is not bound where the input
    /// is evaluated (it binds the variable itself).
    Absent,
    /// The empty sequence.
    Empty,
    /// One node.
    Node(NodeHandle),
    /// A sequence of several items, by its storage.
    Many(SequenceIdentity),
    /// Anything else (one atomic value, map, array or function): never
    /// taken to be the same again.
    Other,
}

impl Dep {
    fn of_item(item: Option<&Item>) -> Dep {
        match item {
            None => Dep::Absent,
            Some(Item::Node(n)) => Dep::Node(n.clone()),
            Some(_) => Dep::Other,
        }
    }

    fn of_value(value: Option<&Sequence>) -> Dep {
        match value {
            None => Dep::Absent,
            Some(s) => match s.len() {
                0 => Dep::Empty,
                1 => Dep::of_item(s.get(0)),
                _ => s.identity().map_or(Dep::Other, Dep::Many),
            },
        }
    }

    fn is_item(&self, item: Option<&Item>) -> bool {
        match (self, item) {
            (Dep::Absent, None) => true,
            (Dep::Node(a), Some(Item::Node(b))) => a == b,
            _ => false,
        }
    }

    fn is_value(&self, value: Option<&Sequence>) -> bool {
        match (self, value) {
            (Dep::Absent, None) => true,
            (Dep::Empty, Some(s)) => s.is_empty(),
            (Dep::Node(_), Some(s)) => s.len() == 1 && self.is_item(s.get(0)),
            (Dep::Many(id), Some(s)) => id.is(s),
            _ => false,
        }
    }
}

/// The values of what `reads` lists, where `cx` evaluates.
fn state<'c>(reads: &'c Reads, cx: &'c Cx<'_>) -> impl Iterator<Item = Dep> + 'c {
    let focus = reads
        .focus
        .then(|| Dep::of_item(cx.focus.as_ref().map(|f| &f.item)));
    focus
        .into_iter()
        .chain(reads.locals.iter().map(|id| Dep::of_value(cx.env.get(*id))))
}

/// Whether what `reads` lists has the values `state` recorded.
fn same(reads: &Reads, state: &[Dep], cx: &Cx<'_>) -> bool {
    let (focus, locals) = if reads.focus {
        match state.split_first() {
            Some((f, rest)) => (f.is_item(cx.focus.as_ref().map(|f| &f.item)), rest),
            None => return false,
        }
    } else {
        (true, state)
    };
    focus
        && locals.len() == reads.locals.len()
        && locals
            .iter()
            .zip(&reads.locals)
            .all(|(dep, id)| dep.is_value(cx.env.get(*id)))
}

/// The positions (from 0) of an input's items by the string of each of
/// their key values, in ascending order.
struct KeyIndex {
    positions: HashMap<Box<str>, Vec<u32>>,
    /// Counts the index, and the items kept for it, against the query's
    /// memory limit while it lives.
    _held: Reservation,
}

/// A place in the plan an index can answer.
#[derive(Clone, Copy)]
enum Site<'a> {
    /// `input[predicate]`.
    Filter { input: &'a Op, predicate: &'a Op },
    /// `input/axis::test[predicates]`.
    Step {
        input: &'a Op,
        axis: Axis,
        test: &'a NodeTest,
        predicates: &'a [Op],
        span: Span,
    },
}

impl<'a> Site<'a> {
    /// The site's shape, if an index can answer it.
    fn shape(self, functions: &FunctionFacts) -> Option<Shape> {
        match self {
            Site::Filter { input, predicate } => {
                let k = urdr_xq_plan::keyed_predicate(predicate, functions)?;
                let reads = match &input.kind {
                    // A global variable has one value for the whole run.
                    OpKind::Variable { .. } => Reads::default(),
                    OpKind::LocalVariable(v) => Reads {
                        focus: false,
                        locals: vec![v.id],
                    },
                    _ => urdr_xq_plan::repeatable(input, &[], functions)?,
                };
                Some(Shape {
                    at: 0,
                    key_is_lhs: is_lhs(predicate, k.key),
                    positional: k.positional,
                    reads,
                })
            }
            // The first predicate with a key that the predicates after
            // it leave free to answer all at once: they must not count
            // positions, which run within one context node's nodes, and
            // the key must not either.
            Site::Step {
                input, predicates, ..
            } => predicates.iter().enumerate().find_map(|(at, p)| {
                let k = urdr_xq_plan::keyed_predicate(p, functions)?;
                if k.positional
                    || !predicates
                        .get(at + 1..)?
                        .iter()
                        .all(urdr_xq_plan::position_free)
                {
                    return None;
                }
                let reads = urdr_xq_plan::repeatable(input, predicates.get(..at)?, functions)?;
                Some(Shape {
                    at,
                    key_is_lhs: is_lhs(p, k.key),
                    positional: false,
                    reads,
                })
            }),
        }
    }

    /// The predicate the index answers.
    fn predicate(self, shape: &Shape) -> Option<&'a Op> {
        match self {
            Site::Filter { predicate, .. } => Some(predicate),
            Site::Step { predicates, .. } => predicates.get(shape.at),
        }
    }

    /// The input a variable holds, which needs no evaluating: `None`
    /// for other inputs, an error when the variable's value fails.
    fn held(self, cx: &Cx<'a>) -> Option<Result<Sequence, crate::DynamicError>> {
        let Site::Filter { input, .. } = self else {
            return None;
        };
        match &input.kind {
            OpKind::Variable { name, source } => {
                Some(global_sequence(name, source, cx, input.span))
            }
            OpKind::LocalVariable(v) => cx.env.get(v.id).cloned().map(Ok),
            _ => None,
        }
    }

    /// Every item of the input, before the indexed predicate. It is
    /// [`Unindexed::Longer`] when there are more than `limit` items, and
    /// [`Unindexed::Plain`] when evaluating it fails, when it is longer
    /// than [`MAX_INPUT`] or would pass the memory limit, and when the
    /// first item already shows that `key` cannot be indexed (so that a
    /// long sequence of numbers is not read for nothing). The items are
    /// counted in `held`.
    fn input(
        self,
        shape: &Shape,
        key: &Op,
        cx: &Cx<'a>,
        held: &mut Reservation,
        limit: usize,
    ) -> Result<Sequence, Unindexed> {
        // A step counts the nodes it tests, as its plain evaluations do.
        let most = match self {
            Site::Filter { .. } => limit,
            Site::Step { .. } => usize::MAX,
        };
        let mut out = Vec::new();
        let mut keep = |item: Item| {
            if out.is_empty() && !shape.positional && !has_string_keys(key, &item, cx) {
                return Err(Unindexed::Plain);
            }
            if out.len() >= most {
                return Err(Unindexed::Longer);
            }
            if out.len() >= MAX_INPUT || !held.try_grow(item_size(&item)) {
                return Err(Unindexed::Plain);
            }
            out.push(item);
            Ok(())
        };
        match self {
            Site::Filter { input, .. } => {
                for r in eval(input, cx.clone()) {
                    keep(r.map_err(|_| Unindexed::Plain)?)?;
                }
                Ok(Sequence::from(out))
            }
            Site::Step {
                input,
                axis,
                test,
                predicates,
                span,
            } => {
                let before = predicates.get(..shape.at).ok_or(Unindexed::Plain)?;
                let count = Rc::new(Cell::new(0));
                let over = || count.get() > limit;
                for r in eval(input, cx.clone()) {
                    // An item that is not a node is an error of the path.
                    let Ok(Item::Node(context)) = r else {
                        return Err(Unindexed::Plain);
                    };
                    let tested = Tested {
                        count: Rc::clone(&count),
                        limit: Some(limit),
                    };
                    for r in axis_step_counted(&context, axis, test, before, cx, span, Some(tested))
                    {
                        // What predicates make of nodes cut short at the
                        // limit says nothing.
                        if over() {
                            return Err(Unindexed::Longer);
                        }
                        keep(r.map_err(|_| Unindexed::Plain)?)?;
                    }
                    if over() {
                        return Err(Unindexed::Longer);
                    }
                }
                // As the path gives them: in document order, each once.
                Ok(sorted_nodes(out).into_iter().map(Item::Node).collect())
            }
        }
    }
}

/// Whether the values `key` gives `item` are all strings an index can
/// hold (or there are none). The key must not read the position.
fn has_string_keys(key: &Op, item: &Item, cx: &Cx<'_>) -> bool {
    let mut values = Vec::new();
    for r in eval(key, cx.with_focus(Focus::sized(item.clone(), 1, 1))) {
        if !r.is_ok_and(|i| atomize(i, &mut values, key.span).is_ok()) {
            return false;
        }
    }
    values.iter().all(|v| string_key(v).is_some())
}

/// Whether `key` is the left side of the comparison `predicate`.
fn is_lhs(predicate: &Op, key: &Op) -> bool {
    matches!(&predicate.kind, OpKind::GeneralComparison { lhs, .. } if std::ptr::eq(lhs.as_ref(), key))
}

/// What the caller of [`filter`] or [`step`] does next.
pub(crate) enum Answer<'a> {
    /// The result, from an index.
    Found(Items<'a>),
    /// Evaluate the plain way.
    Plain,
    /// Evaluate the plain way and count in [`Work`] the items of the
    /// input that the evaluation reads ([`counted`]): an index is built
    /// only once that pays.
    Watch(Work),
}

/// How many items of a site's input the plain evaluations have read
/// since the input was first seen with its present values, all of them
/// together; `usize::MAX` when one of them is known to have read the
/// whole input. See [`Stage::Seen`].
pub(crate) type Work = Rc<Cell<usize>>;

/// Counts the nodes a step tests, for [`crate::eval::axis_step_counted`].
pub(crate) struct Tested {
    /// The nodes that passed the node test so far.
    pub(crate) count: Work,
    /// The count to stop after, if any.
    pub(crate) limit: Option<usize>,
}

impl Tested {
    /// Counts one more node. `false` when that passes the limit: the
    /// count is then one more than the limit, and the step ends.
    pub(crate) fn one(&self) -> bool {
        let n = self.count.get();
        self.count.set(n.saturating_add(1));
        self.limit.is_none_or(|limit| n < limit)
    }
}

/// `items`, counted in `work` as they are read.
pub(crate) fn counted<'a>(items: Items<'a>, work: Work) -> Items<'a> {
    Box::new(items.inspect(move |r| {
        if r.is_ok() {
            work.set(work.get().saturating_add(1));
        }
    }))
}

/// `input[predicate]`, answered from an index when the filter has run
/// over the same input before and its predicate allows it.
pub(crate) fn filter<'a>(op: &'a Op, input: &'a Op, predicate: &'a Op, cx: &Cx<'a>) -> Answer<'a> {
    // Cheap tests first: most filters are not comparisons.
    if !is_equality(predicate) {
        return Answer::Plain;
    }
    answer(
        std::ptr::from_ref(op) as usize,
        Site::Filter { input, predicate },
        cx,
    )
}

/// `input/step` for an axis step with predicates, answered from an
/// index of the step's nodes when the path has run with the same input
/// before and one of the predicates allows it.
pub(crate) fn step<'a>(input: &'a Op, step: &'a Op, cx: &Cx<'a>, span: Span) -> Answer<'a> {
    let OpKind::AxisStep {
        axis,
        test,
        predicates,
    } = &step.kind
    else {
        return Answer::Plain;
    };
    if !may_answer(step) {
        return Answer::Plain;
    }
    answer(
        std::ptr::from_ref(step) as usize,
        Site::Step {
            input,
            axis: *axis,
            test,
            predicates,
            span,
        },
        cx,
    )
}

/// Whether [`step`] may answer for a path whose step is `step`: an axis
/// step with a predicate an index answers. It never does for another.
pub(crate) fn may_answer(step: &Op) -> bool {
    matches!(&step.kind, OpKind::AxisStep { predicates, .. } if predicates.iter().any(is_equality))
}

/// Whether `predicate` is a general comparison `=`, the only kind an
/// index answers.
pub(crate) fn is_equality(predicate: &Op) -> bool {
    matches!(
        predicate.kind,
        OpKind::GeneralComparison {
            op: urdr_xq_plan::Comparison::Eq,
            ..
        }
    )
}

fn answer<'a>(id: usize, site: Site<'a>, cx: &Cx<'a>) -> Answer<'a> {
    if cx.xpath1() || !cx.default_collation().is_codepoint() {
        return Answer::Plain;
    }
    let held = match site.held(cx) {
        Some(Ok(s)) => {
            if !indexable(&s) {
                return Answer::Plain;
            }
            Some(s)
        }
        // Evaluating the input is the filter's first step, so this is
        // the error it raises.
        Some(Err(e)) => return Answer::Found(Box::new(std::iter::once(Err(e)))),
        None => None,
    };
    let cache = &cx.q.keyed;

    // Decide what to do without holding the cache: computing the input
    // and its keys may evaluate other filters.
    let (shape, state, work, built) = 'decided: {
        let mut guard = cache.borrow_mut();
        let c = &mut *guard;
        match c.sites.get_mut(&id) {
            Some(Entry::Never) => return Answer::Plain,
            None => {
                // What the program's functions do is worked out when
                // its first site is looked at, once for every thread.
                let functions =
                    cx.q.facts
                        .get_or_init(|| FunctionFacts::of(&cx.q.functions));
                let Some(shape) = site.shape(functions) else {
                    c.sites.insert(id, Entry::Never);
                    return Answer::Plain;
                };
                let shape = Rc::new(shape);
                // Another thread of the run may have the index already.
                let found = (c.built < MAX_INDEXES)
                    .then(|| shared(id, &shape, cx))
                    .flatten();
                let Some((input, index)) = found else {
                    let mut known = Known::new(shape, Vec::new(), Stage::Short);
                    let answer = known.restate(held.is_some(), cx);
                    c.sites.insert(id, Entry::Known(known));
                    return answer;
                };
                c.sites.insert(
                    id,
                    Entry::Known(Known::new(
                        Rc::clone(&shape),
                        state(&shape.reads, cx).collect(),
                        Stage::Built {
                            input: input.clone(),
                            index: Arc::clone(&index),
                        },
                    )),
                );
                c.built += 1;
                (shape, Vec::new(), None, Some((input, index)))
            }
            Some(Entry::Known(known)) => {
                if known.skip > 0 {
                    known.skip -= 1;
                    return Answer::Plain;
                }
                if !same(&known.shape.reads, &known.state, cx) {
                    // Other values: note them, and index the input if
                    // they come back.
                    if matches!(known.stage, Stage::Built { .. }) {
                        // The run before this one was answered from the
                        // index, so this is the first with other values
                        // and `restate` below drops the index.
                        c.built -= 1;
                        known.misses = 0;
                        known.stale = false;
                    }
                    if !std::mem::take(&mut known.stale) {
                        known.misses = known.misses.saturating_add(1);
                        if known.misses >= CHURN {
                            // They change every time: look again later.
                            known.skip = known.misses.min(MAX_SKIP);
                            known.misses = known.misses.saturating_mul(2).min(MAX_SKIP);
                            known.stale = true;
                            return Answer::Plain;
                        }
                    }
                    return known.restate(held.is_some(), cx);
                }
                known.misses = 0;
                known.stale = false;
                match &known.stage {
                    Stage::Short => return Answer::Plain,
                    Stage::Built { input, index } => (
                        Rc::clone(&known.shape),
                        Vec::new(),
                        None,
                        Some((input.clone(), Arc::clone(index))),
                    ),
                    Stage::Seen { work, tried } => {
                        if c.built >= MAX_INDEXES || !pays(work.get(), *tried) {
                            return Answer::Watch(Rc::clone(work));
                        }
                        let work = Rc::clone(work);
                        // Another thread of the run may have built the
                        // index since this one looked.
                        if let Some((input, index)) = shared(id, &known.shape, cx) {
                            let shape = Rc::clone(&known.shape);
                            known.stage = Stage::Built {
                                input: input.clone(),
                                index: Arc::clone(&index),
                            };
                            c.built += 1;
                            break 'decided (shape, Vec::new(), None, Some((input, index)));
                        }
                        // While the input and its keys are computed, the
                        // site is evaluated the plain way if it is
                        // reached again (through a function they call),
                        // as it is from now on if they cannot be indexed.
                        let Some(Entry::Known(known)) = c.sites.insert(id, Entry::Never) else {
                            return Answer::Plain;
                        };
                        (known.shape, known.state, Some(work), None)
                    }
                }
            }
        }
    };
    let limit = work.as_ref().map_or(usize::MAX, |w| w.get());
    match indexed(id, site, &shape, &state, built, held, limit, cx) {
        Ok(items) => Answer::Found(items),
        Err(Unindexed::Plain) => Answer::Plain,
        // The input is longer than what the plain evaluations have read
        // of it so far: go on that way, and try again when they have
        // read twice as much.
        Err(Unindexed::Longer) => match work {
            Some(work) => {
                cache.borrow_mut().sites.insert(
                    id,
                    Entry::Known(Known::new(
                        shape,
                        state,
                        Stage::Seen {
                            tried: work.get(),
                            work: Rc::clone(&work),
                        },
                    )),
                );
                Answer::Watch(work)
            }
            None => Answer::Plain,
        },
    }
}

/// Whether building an index is worth trying: the plain evaluations
/// have read something of the input, and at least twice what they had
/// when the last try found the input longer than that.
fn pays(work: usize, tried: usize) -> bool {
    work > 0 && work >= tried.saturating_mul(2)
}

/// Why a site was not answered from an index.
enum Unindexed {
    /// It cannot be, or not this time: evaluate the plain way. The
    /// site's entry says what to do next time.
    Plain,
    /// The input is longer than the limit given: nothing was decided.
    Longer,
}

/// The site's result from its index, which is built first if `built`
/// has none, reading at most `limit` items of a computed input.
#[allow(clippy::too_many_arguments)] // One caller, which has them all.
fn indexed<'a>(
    id: usize,
    site: Site<'a>,
    shape: &Rc<Shape>,
    state: &[Dep],
    built: Option<(Sequence, Arc<KeyIndex>)>,
    held: Option<Sequence>,
    limit: usize,
    cx: &Cx<'a>,
) -> Result<Items<'a>, Unindexed> {
    let cache = &cx.q.keyed;
    let predicate = site.predicate(shape).ok_or(Unindexed::Plain)?;
    let OpKind::GeneralComparison { lhs, rhs, .. } = &predicate.kind else {
        return Err(Unindexed::Plain);
    };
    let (key, probe) = if shape.key_is_lhs {
        (lhs, rhs)
    } else {
        (rhs, lhs)
    };

    let (input, index) = match built {
        Some(built) => built,
        None => {
            let reserved = |cx: &Cx<'_>| {
                cx.q.ctx
                    .interrupt
                    .reserve(0, predicate.span)
                    .map_err(|_| Unindexed::Plain)
            };
            let (input, index) = match held {
                // A variable's sequence is there anyway: the index
                // points into it.
                Some(s) => {
                    let index = build(key, &s, cx, predicate.span, reserved(cx)?, None)
                        .ok_or(Unindexed::Plain)?;
                    (s, index)
                }
                // A computed input is kept for the index alone: only
                // the items that have a key, which are all it can find.
                None => {
                    let mut all_held = reserved(cx)?;
                    let all = site.input(shape, key, cx, &mut all_held, limit)?;
                    if !indexable(&all) {
                        drop(all_held);
                        cache.borrow_mut().sites.insert(
                            id,
                            Entry::Known(Known::new(
                                Rc::clone(shape),
                                state.to_vec(),
                                Stage::Short,
                            )),
                        );
                        return Err(Unindexed::Plain);
                    }
                    let mut kept = Vec::new();
                    let index = build(
                        key,
                        &all,
                        cx,
                        predicate.span,
                        reserved(cx)?,
                        Some(&mut kept),
                    )
                    .ok_or(Unindexed::Plain)?;
                    (Sequence::from(kept), index)
                }
            };
            let index = Arc::new(index);
            share(id, state, &input, &index, cx);
            let mut c = cache.borrow_mut();
            c.sites.insert(
                id,
                Entry::Known(Known::new(
                    Rc::clone(shape),
                    state.to_vec(),
                    Stage::Built {
                        input: input.clone(),
                        index: Arc::clone(&index),
                    },
                )),
            );
            c.built += 1;
            (input, index)
        }
    };
    let mut items = lookup(&index, probe, input, cx).ok_or(Unindexed::Plain)?;
    if let Site::Step { predicates, .. } = site {
        for p in predicates.get(shape.at + 1..).ok_or(Unindexed::Plain)? {
            items = crate::eval::filter(items, p, cx.clone());
        }
    }
    Ok(items)
}

/// Whether an input is worth an index, and its positions fit one.
fn indexable(input: &Sequence) -> bool {
    input.len() >= MIN_ITEMS && u32::try_from(input.len()).is_ok()
}

/// Indexes the items of `sequence` by the values `key` gives each. `None`
/// when one of them cannot be indexed: an error, a value that is not a
/// string, or more memory than the query has left, counted in `held`.
///
/// With `kept`, the items that have a key are copied there, in order,
/// and the index gives positions among those: the caller keeps them in
/// place of `sequence`. Without, it gives positions in `sequence`.
fn build(
    key: &Op,
    sequence: &Sequence,
    cx: &Cx<'_>,
    span: Span,
    mut held: Reservation,
    mut kept: Option<&mut Vec<Item>>,
) -> Option<KeyIndex> {
    let ctx = cx.q.ctx;
    let mut positions: HashMap<Box<str>, Vec<u32>> = HashMap::new();
    let size = sequence.len();
    let mut values = Vec::new();
    for (i, item) in sequence.iter().enumerate() {
        ctx.interrupt.check(span).ok()?;
        values.clear();
        for r in eval(key, cx.with_focus(Focus::sized(item.clone(), i + 1, size))) {
            atomize(r.ok()?, &mut values, key.span).ok()?;
        }
        if values.is_empty() {
            continue;
        }
        let mut bytes = 0;
        let position = match kept.as_deref_mut() {
            Some(kept) => {
                kept.push(item.clone());
                bytes += item_size(item);
                kept.len() - 1
            }
            None => i,
        };
        let position = u32::try_from(position).ok()?;
        for v in &values {
            let s = string_key(v)?;
            match positions.get_mut(s) {
                Some(list) => {
                    // An item with the same key twice is listed once.
                    if list.last() != Some(&position) {
                        list.push(position);
                        bytes += std::mem::size_of::<u32>();
                    }
                }
                None => {
                    positions.insert(s.into(), vec![position]);
                    bytes += s.len() + ENTRY_BYTES;
                }
            }
        }
        if !held.try_grow(bytes) {
            return None;
        }
    }
    Some(KeyIndex {
        positions,
        _held: held,
    })
}

/// About what one key takes in the table beside its text: the boxed
/// string, the list and the table's own slot.
const ENTRY_BYTES: usize = 64;

/// The items of `sequence` whose keys equal a value of `probe`, in order.
/// `None` when a probe value is not a string or `probe` fails: testing
/// each item then gives the right result or error.
fn lookup<'a>(
    index: &KeyIndex,
    probe: &'a Op,
    sequence: Sequence,
    cx: &Cx<'a>,
) -> Option<Items<'a>> {
    let mut values = Vec::new();
    for r in eval(probe, cx.clone()) {
        atomize(r.ok()?, &mut values, probe.span).ok()?;
    }
    let mut found: Vec<u32> = Vec::new();
    for v in &values {
        if let Some(list) = index.positions.get(string_key(v)?) {
            found.extend_from_slice(list);
        }
    }
    if values.len() > 1 {
        found.sort_unstable();
        found.dedup();
    }
    Some(Box::new(found.into_iter().filter_map(move |p| {
        sequence.get(p as usize).cloned().map(Ok::<Item, _>)
    })))
}

/// The string a value is compared by, when `=` compares it with other
/// such values as strings.
fn string_key(v: &AtomicValue) -> Option<&str> {
    match v.type_annotation().primitive() {
        AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyUri => v.as_str(),
        _ => None,
    }
}
