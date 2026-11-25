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
//! as the filter runs with other values.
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

use std::collections::HashMap;
use std::rc::Rc;

use urdr_xdm::{AtomicType, AtomicValue, Item, NodeHandle, Sequence, SequenceIdentity};
use urdr_xq_plan::{Axis, FunctionFacts, NodeTest, Op, OpKind, Reads, Span};

use crate::eval::{Cx, Focus, atomize, axis_step, eval, global_sequence, sorted_nodes};
use crate::{Items, Reservation, item_size};

/// Inputs shorter than this are filtered item by item: an index would
/// save little.
const MIN_ITEMS: usize = 16;

/// The most indexes one program keeps at a time, so that a query with
/// many filters cannot hold memory without bound. Each is also counted
/// against the query's memory limit.
const MAX_INDEXES: usize = 32;

/// What one program of a run knows about its filters and filtering
/// steps, by the address of the operator in the plan (the filter, or
/// the step of a path).
#[derive(Default)]
pub(crate) struct KeyedCache {
    sites: HashMap<usize, Entry>,
    /// What the program's declared functions do, worked out when the
    /// first site is looked at.
    functions: Option<Rc<FunctionFacts>>,
    /// How many entries hold an index.
    built: usize,
}

enum Entry {
    /// The site does not have the shape, or its input or keys could not
    /// be indexed: always filter item by item.
    Never,
    /// The site ran once with `state`.
    Seen { shape: Rc<Shape>, state: Vec<Dep> },
    /// The input the site has with `state` is too short to index.
    Short { shape: Rc<Shape>, state: Vec<Dep> },
    /// The input the site has with `state`, indexed by key: a
    /// variable's whole sequence, or the items of a computed input that
    /// have a key.
    Built {
        shape: Rc<Shape>,
        state: Vec<Dep>,
        input: Sequence,
        index: Rc<KeyIndex>,
    },
}

/// What the plan says about a site, worked out the first time it runs.
struct Shape {
    /// Which of a step's predicates the index answers (0 for a filter).
    at: usize,
    /// Which side of that comparison is the key.
    key_is_lhs: bool,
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
fn state(reads: &Reads, cx: &Cx<'_>) -> Vec<Dep> {
    let focus = reads
        .focus
        .then(|| Dep::of_item(cx.focus.as_ref().map(|f| &f.item)));
    focus
        .into_iter()
        .chain(reads.locals.iter().map(|id| Dep::of_value(cx.env.get(*id))))
        .collect()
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

    /// Every item of the input, before the indexed predicate: `None`
    /// when evaluating it fails, or would pass the memory limit. The
    /// items are counted in `held`.
    fn input(self, shape: &Shape, cx: &Cx<'a>, held: &mut Reservation) -> Option<Sequence> {
        let mut keep = |item: Item, out: &mut Vec<Item>| {
            let fits = held.try_grow(item_size(&item));
            out.push(item);
            fits
        };
        let mut out = Vec::new();
        match self {
            Site::Filter { input, .. } => {
                for r in eval(input, cx.clone()) {
                    if !keep(r.ok()?, &mut out) {
                        return None;
                    }
                }
                Some(Sequence::from(out))
            }
            Site::Step {
                input,
                axis,
                test,
                predicates,
                span,
            } => {
                let before = predicates.get(..shape.at)?;
                for r in eval(input, cx.clone()) {
                    // An item that is not a node is an error of the path.
                    let Item::Node(context) = r.ok()? else {
                        return None;
                    };
                    for r in axis_step(&context, axis, test, before, cx, span) {
                        if !keep(r.ok()?, &mut out) {
                            return None;
                        }
                    }
                }
                // As the path gives them: in document order, each once.
                Some(sorted_nodes(out).into_iter().map(Item::Node).collect())
            }
        }
    }
}

/// Whether `key` is the left side of the comparison `predicate`.
fn is_lhs(predicate: &Op, key: &Op) -> bool {
    matches!(&predicate.kind, OpKind::GeneralComparison { lhs, .. } if std::ptr::eq(lhs.as_ref(), key))
}

/// `input[predicate]`, answered from an index when the filter has run
/// over the same input before and its predicate allows it. `None` when
/// the filter must test each item; the caller then does that.
pub(crate) fn filter<'a>(
    op: &'a Op,
    input: &'a Op,
    predicate: &'a Op,
    cx: &Cx<'a>,
) -> Option<Items<'a>> {
    // Cheap tests first: most filters are not comparisons.
    if !is_equality(predicate) {
        return None;
    }
    answer(
        std::ptr::from_ref(op) as usize,
        Site::Filter { input, predicate },
        cx,
    )
}

/// `input/step` for an axis step with predicates, answered from an
/// index of the step's nodes when the path has run with the same input
/// before and one of the predicates allows it. `None` when the path must
/// be evaluated step by step; the caller then does that.
pub(crate) fn step<'a>(input: &'a Op, step: &'a Op, cx: &Cx<'a>, span: Span) -> Option<Items<'a>> {
    let OpKind::AxisStep {
        axis,
        test,
        predicates,
    } = &step.kind
    else {
        return None;
    };
    if !predicates.iter().any(is_equality) {
        return None;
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

/// Whether `predicate` is a general comparison `=`, the only kind an
/// index answers.
fn is_equality(predicate: &Op) -> bool {
    matches!(
        predicate.kind,
        OpKind::GeneralComparison {
            op: urdr_xq_plan::Comparison::Eq,
            ..
        }
    )
}

fn answer<'a>(id: usize, site: Site<'a>, cx: &Cx<'a>) -> Option<Items<'a>> {
    if cx.xpath1() || !cx.default_collation().is_codepoint() {
        return None;
    }
    let held = match site.held(cx) {
        Some(Ok(s)) => {
            if !indexable(&s) {
                return None;
            }
            Some(s)
        }
        // Evaluating the input is the filter's first step, so this is
        // the error it raises.
        Some(Err(e)) => return Some(Box::new(std::iter::once(Err(e)))),
        None => None,
    };
    let cache = &cx.q.keyed;

    // Decide what to do without holding the cache: computing the input
    // and its keys may evaluate other filters.
    let (shape, state, built) = {
        let mut c = cache.borrow_mut();
        // The usual cases, which leave the entry as it is.
        match c.sites.get(&id) {
            Some(Entry::Never) => return None,
            Some(Entry::Short { shape, state }) if same(&shape.reads, state, cx) => return None,
            Some(Entry::Built {
                shape,
                state,
                input,
                index,
            }) if same(&shape.reads, state, cx) => (
                Rc::clone(shape),
                Vec::new(),
                Some((input.clone(), Rc::clone(index))),
            ),
            Some(Entry::Seen { .. }) if c.built >= MAX_INDEXES => return None,
            _ => match c.sites.remove(&id) {
                None => {
                    let functions = Rc::clone(
                        c.functions
                            .get_or_insert_with(|| Rc::new(FunctionFacts::of(&cx.q.functions))),
                    );
                    let entry = match site.shape(&functions) {
                        Some(shape) => Entry::Seen {
                            state: state(&shape.reads, cx),
                            shape: Rc::new(shape),
                        },
                        None => Entry::Never,
                    };
                    c.sites.insert(id, entry);
                    return None;
                }
                Some(Entry::Seen { shape, state }) if same(&shape.reads, &state, cx) => {
                    // While the input and its keys are computed, the
                    // site is evaluated the plain way if it is reached
                    // again (through a function they call), as it is
                    // from now on if they cannot be indexed.
                    c.sites.insert(id, Entry::Never);
                    (shape, state, None)
                }
                Some(old @ (Entry::Seen { .. } | Entry::Short { .. } | Entry::Built { .. })) => {
                    // Other values: remember them, and index the input
                    // if they come back.
                    if matches!(old, Entry::Built { .. }) {
                        c.built -= 1;
                    }
                    let (Entry::Seen { shape, .. }
                    | Entry::Short { shape, .. }
                    | Entry::Built { shape, .. }) = old
                    else {
                        return None;
                    };
                    let state = self::state(&shape.reads, cx);
                    c.sites.insert(id, Entry::Seen { shape, state });
                    return None;
                }
                Some(Entry::Never) => {
                    c.sites.insert(id, Entry::Never);
                    return None;
                }
            },
        }
    };
    let predicate = site.predicate(&shape)?;
    let OpKind::GeneralComparison { lhs, rhs, .. } = &predicate.kind else {
        return None;
    };
    let (key, probe) = if shape.key_is_lhs {
        (lhs, rhs)
    } else {
        (rhs, lhs)
    };

    let (input, index) = match built {
        Some(built) => built,
        None => {
            let reserved = |cx: &Cx<'_>| cx.q.ctx.interrupt.reserve(0, predicate.span).ok();
            let (input, index) = match held {
                // A variable's sequence is there anyway: the index
                // points into it.
                Some(s) => {
                    let index = build(key, &s, cx, predicate.span, reserved(cx)?, None)?;
                    (s, index)
                }
                // A computed input is kept for the index alone: only
                // the items that have a key, which are all it can find.
                None => {
                    let mut all_held = reserved(cx)?;
                    let all = site.input(&shape, cx, &mut all_held)?;
                    if !indexable(&all) {
                        drop(all_held);
                        cache
                            .borrow_mut()
                            .sites
                            .insert(id, Entry::Short { shape, state });
                        return None;
                    }
                    let mut kept = Vec::new();
                    let index = build(
                        key,
                        &all,
                        cx,
                        predicate.span,
                        reserved(cx)?,
                        Some(&mut kept),
                    )?;
                    (Sequence::from(kept), index)
                }
            };
            let index = Rc::new(index);
            let mut c = cache.borrow_mut();
            c.sites.insert(
                id,
                Entry::Built {
                    shape: Rc::clone(&shape),
                    state,
                    input: input.clone(),
                    index: Rc::clone(&index),
                },
            );
            c.built += 1;
            (input, index)
        }
    };
    let mut items = lookup(&index, probe, input, cx)?;
    if let Site::Step { predicates, .. } = site {
        for p in predicates.get(shape.at + 1..)? {
            items = crate::eval::filter(items, p, cx.clone());
        }
    }
    Some(items)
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
