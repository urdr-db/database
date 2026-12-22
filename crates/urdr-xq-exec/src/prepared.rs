//! Running a function body from its prepared form ([`crate::steps`];
//! performance review of 25 Nov 2026, finding Q4, stage 6).
//!
//! A step knows its operands and what was decided about it, so nothing
//! is asked about an operator on the way. A local variable is read from
//! its numbered place in the frame of the call: no binding is allocated
//! for it and no chain of bindings is searched. The frames of nested
//! calls are one list, and the focus and the static context are changed
//! where they are and put back, so a call and a turn of a loop copy no
//! context. A sequence is not a stream that is pulled: its items are
//! handed to whoever takes them, one at a time ([`Run::push`]), and the
//! taker says when it has enough, so nothing is computed that the old
//! way would not compute.
//!
//! An operator that has no step of its own yet ([`StepKind::Old`]) runs
//! as every operator ran before, with the variables it reads bound for
//! it from their places.
//!
//! What is computed, in which order, the errors and their places, and
//! what counts against the memory limit are those of [`crate::eval`] for
//! the same operators. Each way of asking a step for its value follows
//! one of `eval`'s: [`Run::push`] is `eval` itself, [`Run::at_hand`] is
//! `single`, [`Run::few`], [`Run::argument`], [`Run::atom`] and
//! [`Run::truth`] are the functions of those names.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use urdr_xdm::{AtomicValue, Item, NodeHandle, Sequence};
use urdr_xq_functions::ops;
use urdr_xq_plan::{
    Axis, Comparison, LocalVar, NamedCases, NodeTest, Op, SeqType, Span, UserFunction,
};

use crate::eval::{self, Cx, Env, Few, Focus, Right};
use crate::functions::{self, Returned};
use crate::steps::{Body, Case, Handler, Holds, Predicate, Ranging, Step, StepKind, Test};
use crate::{DynamicContext, DynamicError, Reservation, atomic_size, item_size};

type R<T> = Result<T, DynamicError>;

/// Whether a run under `ctx` runs function bodies from their steps. It
/// does not in XPath 1.0 compatibility mode and for a language version
/// before 3.1, whose rules for arguments and operands the steps do not
/// have, nor where the host asks for the old way
/// ([`DynamicContext::old_evaluation`]).
pub(crate) fn runs(ctx: &DynamicContext) -> bool {
    !ctx.old_evaluation && !ctx.xpath1_compatibility && ctx.version >= urdr_xq_syntax::Version::V3_1
}

/// The prepared body of `f`, a function of `functions`: made the first
/// time it is asked for. `None` for an external function.
pub(crate) fn body<'f>(f: &'f UserFunction, functions: &[UserFunction]) -> Option<&'f Body> {
    let op = f.body.as_deref()?;
    f.kept
        .get_or_make(|| crate::steps::prepare(f, op, functions))
}

/// The steps of the body `op` of a query whose functions are
/// `functions`, for a run under `ctx`. `None` where such a run does not
/// run from steps ([`runs`]) and where the outermost operator of the
/// body has no step.
pub(crate) fn main(op: &Op, functions: &[UserFunction], ctx: &DynamicContext) -> Option<Body> {
    if !runs(ctx) {
        return None;
    }
    crate::steps::prepare_main(op, functions)
}

/// What the taker of a sequence's items says after each one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flow {
    /// Go on.
    More,
    /// It has enough: nothing more is computed.
    Stop,
}

/// Takes the items of a sequence, one at a time. It is called with the
/// run in the state its giver was asked in: the focus and the static
/// context of the expression whose items these are.
pub(crate) type Sink<'s, 'a> = &'s mut dyn FnMut(&mut Run<'a>, Item) -> R<Flow>;

/// What hands the items a predicate is asked of to the taker it is
/// given, and says whether the taker wants more.
type Giver<'g, 'a> = &'g mut dyn for<'s> FnMut(&mut Run<'a>, Sink<'s, 'a>) -> R<Flow>;

/// The lists of frames of runs that have ended, kept empty for the runs
/// to come. One table serves every program of a run of a query.
///
/// A call from step to step adds its frame to the list of the [`Run`] it
/// is in. That list begins as the arguments of the run's first call, with
/// room for those only, and would be moved to a larger block again and
/// again as the calls nest. So a list that has to grow for the first
/// time takes the block of a list an earlier run has grown, which has the
/// room already. A run whose list never grows takes nothing from the
/// table and gives nothing to it.
#[derive(Clone, Default)]
pub(crate) struct Spare(Rc<RefCell<Vec<Vec<Sequence>>>>);

impl Spare {
    /// How many lists are kept.
    const LISTS: usize = 16;

    /// The room a list is given when it grows for the first time, in
    /// places. A list with less room is not kept.
    const ROOM: usize = 64;

    /// The longest list that is kept, in places. A longer one, which a
    /// deep recursion leaves, goes back to the allocator.
    const PLACES: usize = 4096;

    /// The list of frames for a run that begins with a call whose
    /// arguments are `args` and whose body has `places` places: the
    /// arguments, then empty places. Give it back with [`Self::keep`]
    /// when the run has ended. A run that ends with an error need not:
    /// its list goes back to the allocator, and the next run that grows
    /// makes a new one.
    #[inline]
    pub(crate) fn frames(&self, mut args: Vec<Sequence>, places: usize) -> Vec<Sequence> {
        if args.capacity() < places {
            self.room(&mut args, places);
        }
        if args.len() < places {
            args.resize(places, Sequence::empty());
        }
        args
    }

    /// Makes room in `frames` for `places` places in all. Call it when
    /// the list has less.
    #[inline(never)]
    pub(crate) fn room(&self, frames: &mut Vec<Sequence>, places: usize) {
        if frames.capacity() < Self::ROOM
            && let Some(mut kept) = self.taken()
        {
            kept.append(frames);
            *frames = kept;
        }
        if frames.capacity() < places {
            frames.reserve(places.max(Self::ROOM).saturating_sub(frames.len()));
        }
    }

    /// A list that was kept, which is the caller's now.
    fn taken(&self) -> Option<Vec<Sequence>> {
        self.0.try_borrow_mut().ok()?.pop()
    }

    /// Keeps `frames`, the list of a run that has ended, for a later
    /// run, if it has grown. The values left in it are dropped here.
    #[inline]
    pub(crate) fn keep(&self, frames: Vec<Sequence>) {
        if frames.capacity() >= Self::ROOM {
            self.kept(frames);
        }
    }

    #[inline(never)]
    fn kept(&self, mut frames: Vec<Sequence>) {
        frames.clear();
        if frames.capacity() > Self::PLACES {
            return;
        }
        if let Ok(mut lists) = self.0.try_borrow_mut()
            && lists.len() < Self::LISTS
        {
            lists.push(frames);
        }
    }
}

/// One run of prepared bodies: a call from code run the old way, and the
/// calls from step to step inside it.
pub(crate) struct Run<'a> {
    /// The context of the step that runs: the focus and the static
    /// context. It binds no variable by name but while an operator runs
    /// the old way.
    pub(crate) cx: Cx<'a>,
    /// The local variables of the calls that run, each in its place: the
    /// frames of the calls one after another.
    pub(crate) frame: Vec<Sequence>,
    /// Where the frame of the innermost call starts.
    base: usize,
}

impl<'a> Run<'a> {
    /// A run for a call whose arguments, converted to the parameters'
    /// types, are the first places of `frame`, which has every place of
    /// the body ([`Spare::frames`]). `cx` is the context of the body
    /// ([`crate::functions::body_context`]).
    pub(crate) fn new(cx: Cx<'a>, frame: Vec<Sequence>) -> Self {
        Run { cx, frame, base: 0 }
    }

    /// The value of `body`.
    pub(crate) fn body(&mut self, body: &Body) -> R<Few> {
        self.few(&body.root)
    }

    pub(crate) fn ctx(&self) -> &'a DynamicContext {
        self.cx.q.ctx
    }

    pub(crate) fn place(&self, place: usize) -> &Sequence {
        &self.frame[self.base + place]
    }

    /// The frame of the innermost call: the variables its body can
    /// read.
    pub(crate) fn frame_of_call(&self) -> &[Sequence] {
        &self.frame[self.base..]
    }

    pub(crate) fn set(&mut self, place: usize, value: Sequence) {
        let at = self.base + place;
        self.frame[at] = value;
    }

    /// Runs `old` with the context an operator run the old way sees: the
    /// focus and the static context of the step, and the variables
    /// `reads` lists, bound by their numbers.
    pub(crate) fn with_old<T>(
        &mut self,
        reads: &[(u32, usize)],
        old: impl FnOnce(&Cx<'a>) -> T,
    ) -> T {
        if reads.is_empty() {
            return old(&self.cx);
        }
        self.cx.env = self.bound(reads);
        let out = old(&self.cx);
        self.cx.env = Env::default();
        out
    }

    /// The variables `reads` lists, bound by their numbers.
    fn bound(&self, reads: &[(u32, usize)]) -> Env {
        let mut env = Env::default();
        for (id, place) in reads {
            env = env.bind(*id, self.place(*place).clone());
        }
        env
    }

    /// The branch of a conditional to take.
    pub(crate) fn branch<'s>(
        &mut self,
        cond: &Step,
        then: &'s Step,
        otherwise: &'s Step,
    ) -> R<&'s Step> {
        Ok(if self.truth(cond, cond.span)? {
            then
        } else {
            otherwise
        })
    }

    /// The whole value of `step`, counted against the memory limit, as
    /// [`eval::few`] gives it.
    pub(crate) fn few(&mut self, mut step: &Step) -> R<Few> {
        loop {
            return match &step.kind {
                // The value of the branch taken is the value of the
                // whole.
                StepKind::If {
                    cond,
                    then,
                    otherwise,
                } => {
                    step = self.branch(cond, then, otherwise)?;
                    continue;
                }
                // The commonest bodies, such as `$x + 1`: one value,
                // without a look at what else a step may be.
                StepKind::Arithmetic { .. } | StepKind::Unary { .. } => {
                    let Some(value) = self.atom(step)? else {
                        return Ok(Few::None);
                    };
                    let _held = self
                        .ctx()
                        .interrupt
                        .reserve(atomic_size(&value), step.span)?;
                    Ok(Few::One(Item::Atomic(value)))
                }
                _ => self.few_of(step),
            };
        }
    }

    /// [`Self::few`] for the steps that are not the small ones of a
    /// function body. Kept out of `few`, which every call runs.
    #[inline(never)]
    fn few_of(&mut self, step: &Step) -> R<Few> {
        match &step.kind {
            StepKind::Old { op, reads } => self.with_old(reads, |cx| eval::few(op, cx)),
            StepKind::Scope { scope, body } => {
                let outer = self.cx.scope.replace(Arc::clone(scope));
                let out = self.few(body);
                self.cx.scope = outer;
                out.map_err(|e| e.raised_in(scope.module.as_ref()))
            }
            StepKind::TryCatch { body, catches } => self.few_try(step.span, body, catches),
            kind if kind.at_hand() => {
                let value = self.at_hand(step)?;
                let interrupt = &self.ctx().interrupt;
                match &value {
                    Few::None => {}
                    Few::One(item) => {
                        let _held = interrupt.reserve(item_size(item), step.span)?;
                    }
                    Few::Many(items) => {
                        let mut held = interrupt.reserve(0, step.span)?;
                        for item in items {
                            held.grow(item_size(item), step.span)?;
                        }
                    }
                }
                Ok(value)
            }
            _ => self.collected(step),
        }
    }

    /// [`Self::few`] for a `try` at `span`: the value of the body is the
    /// value of the whole. An error no clause may catch (a limit, a stop)
    /// leaves as it is, with the place it was found at.
    #[inline(never)]
    fn few_try(&mut self, span: Span, body: &Step, catches: &[Handler]) -> R<Few> {
        match self.few(body) {
            Err(e) if eval::may_be_caught(&e) => {
                self.collected_from(span, |run, sink| run.caught(e, catches, sink))
            }
            value => value,
        }
    }

    /// [`Self::few`] for a step whose items come one at a time: they are
    /// collected, each counted as it comes, as `eval::collect_few`
    /// collects a stream.
    #[inline(never)]
    fn collected(&mut self, step: &Step) -> R<Few> {
        self.collected_from(step.span, |run, sink| run.push(step, sink))
    }

    /// The items `give` hands on, collected: each is counted at `span`
    /// as it comes.
    #[inline(always)]
    fn collected_from(
        &mut self,
        span: Span,
        give: impl FnOnce(&mut Self, Sink<'_, 'a>) -> R<Flow>,
    ) -> R<Few> {
        let mut held = self.ctx().interrupt.reserve(0, span)?;
        let mut one = None;
        let mut out = Vec::new();
        give(self, &mut |_, item| {
            held.grow(item_size(&item), span)?;
            if !out.is_empty() {
                out.push(item);
            } else if let Some(first) = one.take() {
                out.extend([first, item]);
            } else {
                one = Some(item);
            }
            Ok(Flow::More)
        })?;
        Ok(match one {
            Some(item) => Few::One(item),
            None if out.is_empty() => Few::None,
            None => Few::Many(out),
        })
    }

    /// The items of `step` in a list, each counted against the memory
    /// limit at `span` for as long as the reservation is held, as
    /// [`eval::collect`] collects a stream.
    pub(crate) fn collect(&mut self, step: &Step, span: Span) -> R<(Vec<Item>, Reservation)> {
        let mut held = self.ctx().interrupt.reserve(0, span)?;
        let mut out = Vec::new();
        self.push(step, &mut |_, item| {
            held.grow(item_size(&item), span)?;
            out.push(item);
            Ok(Flow::More)
        })?;
        Ok((out, held))
    }

    /// The value of `step` as a sequence to bind a variable or a
    /// parameter to, as [`eval::argument`] gives it: a variable gives
    /// the sequence it is bound to.
    pub(crate) fn argument(&mut self, step: &Step) -> R<Sequence> {
        match &step.kind {
            StepKind::Old { op, reads } => self.with_old(reads, |cx| eval::argument(op, cx)),
            StepKind::Place(place) => Ok(self.place(*place).clone()),
            // The value is shared, not copied on every reference.
            StepKind::Global { name, source } => {
                eval::global_sequence(name, source, &self.cx, step.span)
            }
            _ => self.few(step).map(Sequence::from),
        }
    }

    /// The value of a step that has it at hand ([`StepKind::at_hand`]),
    /// as [`eval::single`] gives the one item of such an operator, and
    /// its stream where `single` gives no answer: a variable of several
    /// items and what a function returned.
    fn at_hand(&mut self, step: &Step) -> R<Few> {
        let span = step.span;
        let boolean = |b: bool| Few::One(Item::Atomic(AtomicValue::boolean(b)));
        Ok(match &step.kind {
            StepKind::Literal(v) => Few::One(Item::Atomic(v.clone())),
            StepKind::Place(place) => Few::from(self.place(*place).clone()),
            StepKind::ContextItem => match &self.cx.focus {
                Some(f) => Few::One(f.item.clone()),
                None => return Err(eval::absent(span)),
            },
            StepKind::Global { name, source } => {
                Few::from(eval::global_sequence(name, source, &self.cx, span)?)
            }
            StepKind::And(..)
            | StepKind::Or(..)
            | StepKind::Truth { .. }
            | StepKind::General { .. }
            | StepKind::Quantified { .. }
            | StepKind::InstanceOf { .. } => boolean(self.truth(step, span)?),
            StepKind::Map(entries) => Few::One(self.map(entries)?),
            StepKind::Value { op, lhs, rhs } => match self.value_comparison(*op, lhs, rhs, span)? {
                Some(b) => boolean(b),
                None => Few::None,
            },
            StepKind::Holds { what, place } => {
                let value = self.place(*place);
                Few::One(Item::Atomic(match what {
                    Holds::Count => {
                        AtomicValue::integer(i64::try_from(value.len()).unwrap_or(i64::MAX))
                    }
                    Holds::Exists => AtomicValue::boolean(!value.is_empty()),
                    Holds::Empty => AtomicValue::boolean(value.is_empty()),
                }))
            }
            StepKind::Arithmetic { .. } | StepKind::Unary { .. } => match self.atom(step)? {
                Some(value) => Few::One(Item::Atomic(value)),
                None => Few::None,
            },
            StepKind::Call {
                function, single, ..
            } => match self.returned(step)? {
                Few::Many(_) if *single => {
                    return Err(functions::more_than_its_type(function, span));
                }
                value => value,
            },
            StepKind::UserCall { single, .. } => match self.returned(step)? {
                Few::Many(_) if *single => {
                    return Err(eval::type_error(
                        "the function gave more than the one item of its type",
                        span,
                    ));
                }
                value => value,
            },
            // `()`, and the steps that have no value at hand, which no
            // caller asks here.
            _ => Few::None,
        })
    }

    /// What the call `step` of a built-in or a declared function
    /// returned.
    fn returned(&mut self, step: &Step) -> R<Few> {
        match &step.kind {
            StepKind::Call {
                function,
                args,
                rules,
                ..
            } => self
                .library(function, args, *rules, step.span)
                .map(Few::from),
            StepKind::UserCall { function, args, .. } => {
                Ok(match self.call(*function, args, step.span)? {
                    Returned::Single(None) => Few::None,
                    Returned::Single(Some(item)) => Few::One(item),
                    Returned::List(items) => Few::from(items),
                })
            }
            _ => Ok(Few::None),
        }
    }

    /// Hands the items of `step` to `sink`, in order, until there are no
    /// more or `sink` has enough: the stream [`eval::eval`] gives.
    ///
    /// Each kind of step is a function of its own. This one is on the
    /// stack once for every step around the one that runs, and in a
    /// build without optimization a function holds room for everything
    /// any of its arms needs.
    pub(crate) fn push(&mut self, mut step: &Step, sink: Sink<'_, 'a>) -> R<Flow> {
        loop {
            return match &step.kind {
                StepKind::Old { op, reads } => self.push_old(op, reads, sink),
                StepKind::Empty => Ok(Flow::More),
                StepKind::Sequence(steps) => {
                    for s in steps {
                        if self.push(s, sink)? == Flow::Stop {
                            return Ok(Flow::Stop);
                        }
                    }
                    Ok(Flow::More)
                }
                StepKind::If {
                    cond,
                    then,
                    otherwise,
                } => {
                    step = self.branch(cond, then, otherwise)?;
                    continue;
                }
                StepKind::Let { .. } => self.push_let(step, sink),
                StepKind::For { .. } => self.push_for(step, sink),
                StepKind::SimpleMap { .. } => self.push_map(step, sink),
                StepKind::Place(place) => self.push_place(*place, sink),
                StepKind::Axis {
                    axis,
                    test,
                    predicates,
                } => {
                    if predicates.is_empty() {
                        self.push_axis(*axis, test, step.span, sink)
                    } else {
                        self.push_tested(*axis, test, predicates, step.span, sink)
                    }
                }
                StepKind::Filter { input, predicates } => self.push_filter(input, predicates, sink),
                StepKind::PlaceAt { place, at } => {
                    let item = at.checked_sub(1).and_then(|i| self.place(*place).get(i));
                    match item.cloned() {
                        Some(item) => sink(self, item),
                        None => Ok(Flow::More),
                    }
                }
                StepKind::Path { .. } => self.push_path(step, sink),
                StepKind::Scope { scope, body } => self.push_scope(scope, body, sink),
                StepKind::Collation { .. } => self.push_collation(step, sink),
                // The result of the case chosen is the value of the
                // whole.
                StepKind::Typeswitch {
                    operand,
                    cases,
                    named,
                    default,
                } => {
                    step = self.case(operand, cases, named.as_deref(), default)?;
                    continue;
                }
                StepKind::TryCatch { body, catches } => self.push_try(body, catches, sink),
                StepKind::Attribute { .. }
                | StepKind::Text(_)
                | StepKind::Element { .. }
                | StepKind::Document { .. } => self.push_node(step, sink),
                _ => self.push_value(step, sink),
            };
        }
    }

    /// [`Self::push`] for an operator run the old way.
    #[inline]
    fn push_old(&mut self, op: &Op, reads: &[(u32, usize)], sink: Sink<'_, 'a>) -> R<Flow> {
        // One item, without a stream for it.
        if eval::may_be_single(op)
            && let Some(value) = self.with_old(reads, |cx| eval::single(op, cx))
        {
            return match value? {
                Some(item) => sink(self, item),
                None => Ok(Flow::More),
            };
        }
        let cx = self.cx.with_env(self.bound(reads));
        for item in eval::eval(op, cx) {
            if sink(self, item?)? == Flow::Stop {
                return Ok(Flow::Stop);
            }
        }
        Ok(Flow::More)
    }

    /// [`Self::push`] for a `let` clause and what follows it.
    #[inline]
    fn push_let(&mut self, step: &Step, sink: Sink<'_, 'a>) -> R<Flow> {
        let StepKind::Let {
            place,
            var,
            ty,
            value,
            body,
        } = &step.kind
        else {
            return Ok(Flow::More);
        };
        self.bind(*place, var, ty.as_ref(), value)?;
        let flow = self.push(body, sink);
        self.set(*place, Sequence::empty());
        flow
    }

    /// [`Self::push`] for a `for` clause and what follows it.
    #[inline]
    fn push_for(&mut self, step: &Step, sink: Sink<'_, 'a>) -> R<Flow> {
        let StepKind::For {
            place,
            position,
            ty,
            allowing_empty,
            input,
            turn,
        } = &step.kind
        else {
            return Ok(Flow::More);
        };
        let (var, item_ty, body) = (&turn.var, &turn.item_ty, &turn.body);
        let at = input.span;
        // The turns of a loop over a variable's value may run on several
        // threads ([`crate::division`]).
        if self.cx.divides()
            && let Some(items) = self.divided_input(input)
            && !(*allowing_empty && items.is_empty())
        {
            let each = crate::division::Each {
                place: *place,
                position: *position,
                at,
                turn,
            };
            return self.turns(&items, &each, &mut |run, out| match out {
                // Whoever takes the items is not part of the turn.
                crate::division::Out::Here(scope) => {
                    run.push(body, &mut |run, item| scope.outside(|| sink(run, item)))
                }
                crate::division::Out::Item(item) => sink(run, item),
            });
        }
        let interrupt = &self.ctx().interrupt;
        let mut seen = 0usize;
        let flow = self.push(input, &mut |run, item| {
            // Each turn is a chance to stop a long-running query.
            interrupt.check(at)?;
            seen += 1;
            crate::flwor::check(std::slice::from_ref(&item), item_ty.as_ref(), var, at)?;
            run.set(*place, Sequence::one(item));
            if let Some(p) = position {
                run.set(*p, integer(seen));
            }
            run.push(body, sink)
        })?;
        if *allowing_empty && seen == 0 {
            // An empty input still gives one turn, with the variable
            // bound to the empty sequence and position 0. The declared
            // type must allow the empty sequence.
            crate::flwor::check(&[], ty.as_ref(), var, at)?;
            self.set(*place, Sequence::empty());
            if let Some(p) = position {
                self.set(*p, integer(0));
            }
            return self.push(body, sink);
        }
        Ok(flow)
    }

    /// The items of a loop over `input` whose turns may run on several
    /// threads: a variable's value, which is there before the first turn
    /// begins, or nodes the host reads as the turns come to them
    /// ([`crate::LateItems`]).
    pub(crate) fn divided_input(&self, input: &Step) -> Option<crate::division::Input> {
        match &input.kind {
            StepKind::Place(from) => Some(crate::division::Input::Held(self.place(*from).clone())),
            StepKind::Old { op, .. } => eval::late(op, &self.cx).map(crate::division::Input::Late),
            _ => None,
        }
    }

    /// [`Self::push`] for a simple map.
    #[inline]
    fn push_map(&mut self, step: &Step, sink: Sink<'_, 'a>) -> R<Flow> {
        let StepKind::SimpleMap {
            input,
            mapping,
            sized,
        } = &step.kind
        else {
            return Ok(Flow::More);
        };
        // The mapping runs with its item as the focus; whoever takes its
        // items is given them under the focus this step was asked in.
        let mut each = |run: &mut Self, focus: Focus| -> R<Flow> {
            let mut outer = run.cx.focus.replace(focus);
            let flow = run.push(mapping, &mut |run, item| {
                std::mem::swap(&mut run.cx.focus, &mut outer);
                let flow = sink(run, item);
                std::mem::swap(&mut run.cx.focus, &mut outer);
                flow
            });
            run.cx.focus = outer;
            flow
        };
        if *sized {
            // The mapping reads the context size: the input is collected
            // first.
            let (items, _held) = self.collect(input, step.span)?;
            let size = items.len();
            for (i, item) in items.into_iter().enumerate() {
                if each(self, Focus::sized(item, i + 1, size))? == Flow::Stop {
                    return Ok(Flow::Stop);
                }
            }
            return Ok(Flow::More);
        }
        let mut position = 0;
        self.push(input, &mut |run, item| {
            position += 1;
            each(run, Focus::new(item, position))
        })
    }

    /// [`Self::push`] for a variable.
    #[inline]
    fn push_place(&mut self, place: usize, sink: Sink<'_, 'a>) -> R<Flow> {
        let value = self.place(place).clone();
        for item in value.iter() {
            if sink(self, item.clone())? == Flow::Stop {
                return Ok(Flow::Stop);
            }
        }
        Ok(Flow::More)
    }

    /// [`Self::push`] for an axis step without a predicate, as
    /// [`eval::axis_step`] gives its nodes: every node visited is a
    /// chance to stop the query, and a reverse axis is read whole before
    /// its first node is handed on, since its nodes come in document
    /// order.
    #[inline(never)]
    fn push_axis(
        &mut self,
        axis: Axis,
        test: &NodeTest,
        span: Span,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        let node = eval::context_node(self.cx.focus.as_ref(), span)?;
        let interrupt = &self.ctx().interrupt;
        if axis.is_reverse() {
            let mut held = interrupt.reserve(0, span)?;
            let mut nodes = Vec::new();
            crate::axis::each(&node, axis, |n| {
                interrupt.check(span)?;
                if eval::matches(&n, test) {
                    let item = Item::Node(n);
                    held.grow(item_size(&item), span)?;
                    nodes.push(item);
                }
                Ok::<_, DynamicError>(true)
            })?;
            for item in nodes.into_iter().rev() {
                if sink(self, item)? == Flow::Stop {
                    return Ok(Flow::Stop);
                }
            }
            return Ok(Flow::More);
        }
        self.walk(&node, axis, test, span, sink)
    }

    /// Hands to `sink` the nodes `test` selects on `axis` from `node`,
    /// in the order of the axis, until `sink` has enough. Every node
    /// visited is a chance to stop the query.
    #[inline]
    fn walk(
        &mut self,
        node: &NodeHandle,
        axis: Axis,
        test: &NodeTest,
        span: Span,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        if matches!(axis, Axis::Descendant | Axis::DescendantOrSelf) {
            return self.walk_below(node, axis, test, span, sink);
        }
        let interrupt = &self.ctx().interrupt;
        let mut flow = Flow::More;
        crate::axis::each(node, axis, |n| {
            interrupt.check(span)?;
            if eval::matches(&n, test) {
                flow = sink(self, Item::Node(n))?;
            }
            Ok::<_, DynamicError>(flow == Flow::More)
        })?;
        Ok(flow)
    }

    /// [`Self::walk`] for the `descendant` and `descendant-or-self`
    /// axes. A tree that keeps its nodes in document order finds the
    /// descendants of a kind or a name itself ([`crate::axis::scan`]).
    ///
    /// Never inlined: what the search needs would be held by every step
    /// on another axis too, for as long as its takers run.
    #[inline(never)]
    fn walk_below(
        &mut self,
        node: &NodeHandle,
        axis: Axis,
        test: &NodeTest,
        span: Span,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        let interrupt = &self.ctx().interrupt;
        if let Some(found) = crate::axis::scan(node, axis, test) {
            for n in found {
                interrupt.check(span)?;
                if let Some(n) = n
                    && sink(self, Item::Node(n))? == Flow::Stop
                {
                    return Ok(Flow::Stop);
                }
            }
            return Ok(Flow::More);
        }
        let mut flow = Flow::More;
        crate::axis::each(node, axis, |n| {
            interrupt.check(span)?;
            if eval::matches(&n, test) {
                flow = sink(self, Item::Node(n))?;
            }
            Ok::<_, DynamicError>(flow == Flow::More)
        })?;
        Ok(flow)
    }

    /// [`Self::push`] for an axis step with predicates, as
    /// [`eval::axis_step`] gives its nodes: the predicates number the
    /// nodes in the order of the axis, and what passes on a reverse axis
    /// is read whole and handed on in document order.
    #[inline(never)]
    fn push_tested(
        &mut self,
        axis: Axis,
        test: &NodeTest,
        predicates: &[Predicate],
        span: Span,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        let node = eval::context_node(self.cx.focus.as_ref(), span)?;
        let mut nodes =
            |run: &mut Self, sink: Sink<'_, 'a>| run.walk(&node, axis, test, span, sink);
        let whole = axis.is_reverse().then_some(span);
        self.through(predicates, &mut nodes, whole, sink)
    }

    /// [`Self::push`] for a filter, as [`eval::filter`] gives the items
    /// that pass each predicate in turn.
    #[inline(never)]
    fn push_filter(
        &mut self,
        input: &Step,
        predicates: &[Predicate],
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        let mut items = |run: &mut Self, sink: Sink<'_, 'a>| run.push(input, sink);
        self.through(predicates, &mut items, None, sink)
    }

    /// Hands to `sink` the items of `give` that pass every one of
    /// `predicates`, in the order [`eval::filter`] does its work when
    /// the filters are made one around the other: a predicate that reads
    /// the context size has the items it is asked of collected, counted
    /// at its place, before any predicate after it begins. With `whole`,
    /// what passes is collected, counted there, and handed on from the
    /// last to the first, as a step on a reverse axis gives its nodes.
    #[inline]
    fn through(
        &mut self,
        predicates: &[Predicate],
        give: Giver<'_, 'a>,
        whole: Option<Span>,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        if whole.is_none() && !predicates.iter().any(Predicate::sized) {
            return self.passing(predicates, give, sink);
        }
        self.through_collected(predicates, give, whole, sink)
    }

    /// [`Self::through`] where something is collected: a predicate reads
    /// the context size, or what passes is handed on from the last to
    /// the first.
    ///
    /// Never inlined: the lists it keeps would be held by every step
    /// that collects nothing too, for as long as its takers run.
    #[inline(never)]
    fn through_collected(
        &mut self,
        predicates: &[Predicate],
        give: Giver<'_, 'a>,
        whole: Option<Span>,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        let Some(first) = predicates.iter().position(Predicate::sized) else {
            let Some(span) = whole else {
                return self.passing(predicates, give, sink);
            };
            let mut held = self.ctx().interrupt.reserve(0, span)?;
            let mut items = Vec::new();
            self.passing(predicates, give, &mut |_, item| {
                held.grow(item_size(&item), span)?;
                items.push(item);
                Ok(Flow::More)
            })?;
            for item in items.into_iter().rev() {
                if sink(self, item)? == Flow::Stop {
                    return Ok(Flow::Stop);
                }
            }
            return Ok(Flow::More);
        };
        let (before, sized) = (&predicates[..first], &predicates[first]);
        let mut held = self.ctx().interrupt.reserve(0, sized.span)?;
        let mut items = Vec::new();
        self.passing(before, give, &mut |_, item| {
            held.grow(item_size(&item), sized.span)?;
            items.push(item);
            Ok(Flow::More)
        })?;
        // Counted until the last of them has been tested.
        let mut collected = Some((items, held));
        let mut tested = |run: &mut Self, sink: Sink<'_, 'a>| -> R<Flow> {
            let Some((items, _held)) = collected.take() else {
                return Ok(Flow::More);
            };
            let size = items.len();
            for (i, item) in items.into_iter().enumerate() {
                if run.tested(sized, Focus::sized(item, i + 1, size), sink)? == Flow::Stop {
                    return Ok(Flow::Stop);
                }
            }
            Ok(Flow::More)
        };
        self.through(&predicates[first + 1..], &mut tested, whole, sink)
    }

    /// [`Self::through`] for predicates of which none reads the context
    /// size: each item is tested as it comes, and a predicate that
    /// selects by position stops `give` once it has seen enough.
    fn passing(
        &mut self,
        predicates: &[Predicate],
        give: Giver<'_, 'a>,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        let Some((last, before)) = predicates.split_last() else {
            return give(self, sink);
        };
        // What the taker said last: a predicate that has seen enough
        // stops the giver, not the taker.
        let mut flow = Flow::More;
        match &last.test {
            Test::At(0) | Test::First(0) => {}
            Test::At(k) => {
                let mut seen = 0;
                self.passing(before, give, &mut |run, item| {
                    seen += 1;
                    if seen < *k {
                        return Ok(Flow::More);
                    }
                    flow = sink(run, item)?;
                    Ok(Flow::Stop)
                })?;
            }
            Test::First(n) => {
                let mut seen = 0;
                self.passing(before, give, &mut |run, item| {
                    seen += 1;
                    flow = sink(run, item)?;
                    Ok(if seen < *n { flow } else { Flow::Stop })
                })?;
            }
            Test::Truth { .. } | Test::Value { .. } => {
                let mut position = 0;
                flow = self.passing(before, give, &mut |run, item| {
                    position += 1;
                    run.tested(last, Focus::new(item, position), sink)
                })?;
            }
        }
        Ok(flow)
    }

    /// Hands the item of `focus` to `sink` if it passes `predicate`,
    /// which runs with it as the focus.
    fn tested(&mut self, predicate: &Predicate, focus: Focus, sink: Sink<'_, 'a>) -> R<Flow> {
        let position = focus.position;
        let outer = self.cx.focus.replace(focus);
        let keep = match &predicate.test {
            Test::At(k) => Ok(position == *k),
            Test::First(n) => Ok(position <= *n),
            Test::Truth { step, .. } => self.truth(step, step.span),
            Test::Value { step, .. } => self.selects(step, position, predicate.span),
        };
        // Every step puts the focus back, so this is the item tested.
        let inner = std::mem::replace(&mut self.cx.focus, outer);
        if !keep? {
            return Ok(Flow::More);
        }
        match inner {
            Some(focus) => sink(self, focus.item),
            None => Ok(Flow::More),
        }
    }

    /// Whether the value of the predicate `step`, written at `span`,
    /// selects the item at `position`, as `eval::predicate_truth` reads
    /// a stream: one number selects by position, anything else by its
    /// effective boolean value, and after an atomic value the stream is
    /// asked for one item more, which there must not be.
    #[inline(never)]
    fn selects(&mut self, step: &Step, position: usize, span: Span) -> R<bool> {
        let mut first = None;
        let mut second = false;
        let read = self.push(step, &mut |_, item| {
            if first.is_some() {
                second = true;
                return Ok(Flow::Stop);
            }
            let decided = !matches!(item, Item::Atomic(_));
            first = Some(item);
            Ok(if decided { Flow::Stop } else { Flow::More })
        });
        match first {
            None => read.map(|_| false),
            Some(Item::Atomic(_)) if second || read.is_err() => Err(eval::ebv_error(span)),
            Some(Item::Atomic(a)) => match eval::numeric_value(&a) {
                #[allow(clippy::cast_precision_loss)] // Positions beyond 2^53 are unreachable.
                Some(n) => Ok(n == position as f64),
                None => eval::item_truth(&Item::Atomic(a), span),
            },
            Some(item) => eval::item_truth(&item, span),
        }
    }

    /// [`Self::push`] for a path, as `eval::path_of` gives its items:
    /// the step runs with each node of the input as the focus, and what
    /// it gives is collected and, where it is nodes, put in document
    /// order without duplicates, unless it comes so
    /// ([`eval::streams`]).
    #[inline(never)]
    fn push_path(&mut self, step: &Step, sink: Sink<'_, 'a>) -> R<Flow> {
        let StepKind::Path {
            input,
            step: each,
            sized,
            streams,
            left,
        } = &step.kind
        else {
            return Ok(Flow::More);
        };
        let span = step.span;
        if *streams {
            return self.path_each(input, each, *sized, span, sink);
        }
        if matches!(each.kind, StepKind::Axis { .. }) && self.comes_by_document(input) {
            return self.path_by_document(input, each, span, sink);
        }
        // A step that reads the context size has its input collected
        // before anything else is counted.
        let source = if *sized {
            Some(self.collect(input, span)?)
        } else {
            None
        };
        let mut held = self.ctx().interrupt.reserve(0, span)?;
        // One item, as most paths in a template give, needs no list and
        // no sorting.
        let mut one = None;
        let mut items = Vec::new();
        {
            let mut take = |_: &mut Self, item: Item| -> R<Flow> {
                held.grow(item_size(&item), span)?;
                if !items.is_empty() {
                    items.push(item);
                } else if let Some(first) = one.take() {
                    items.extend([first, item]);
                } else {
                    one = Some(item);
                }
                Ok(Flow::More)
            };
            match source {
                Some((from, _held)) => {
                    let size = from.len();
                    for (i, item) in from.into_iter().enumerate() {
                        self.path_focus(each, Focus::sized(item, i + 1, size), span, &mut take)?;
                    }
                }
                None => {
                    self.path_each(input, each, false, span, &mut take)?;
                }
            }
        }
        if let Some(item) = one {
            return sink(self, item);
        }
        let nodes = items.iter().filter(|i| matches!(i, Item::Node(_))).count();
        if nodes == 0 {
            return self.hand(Few::from(items), sink);
        }
        if nodes != items.len() {
            return Err(eval::mixed_step(*left, each.span));
        }
        for node in eval::sorted_nodes(items) {
            if sink(self, Item::Node(node))? == Flow::Stop {
                return Ok(Flow::Stop);
            }
        }
        Ok(Flow::More)
    }

    /// Whether `input` gives nodes document after document and reads each
    /// when it comes to it: `eval::comes_by_document`.
    fn comes_by_document(&self, input: &Step) -> bool {
        match &input.kind {
            StepKind::Path { input, step, .. } => {
                matches!(step.kind, StepKind::Axis { .. }) && self.comes_by_document(input)
            }
            StepKind::Filter { input, .. } => self.comes_by_document(input),
            StepKind::Old { op, .. } => eval::comes_by_document(op, &self.cx),
            _ => false,
        }
    }

    /// [`Self::push_path`] for an axis step from an `input` that
    /// [`Self::comes_by_document`]: the nodes of one document are put in
    /// document order and handed on before the next document's.
    #[inline(never)]
    fn path_by_document(
        &mut self,
        input: &Step,
        each: &Step,
        span: Span,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        fn hand_on<'a>(run: &mut Run<'a>, items: Vec<Item>, sink: Sink<'_, 'a>) -> R<Flow> {
            for node in eval::sorted_nodes(items) {
                if sink(run, Item::Node(node))? == Flow::Stop {
                    return Ok(Flow::Stop);
                }
            }
            Ok(Flow::More)
        }
        let mut held = self.ctx().interrupt.reserve(0, span)?;
        let mut items = Vec::new();
        let mut at = None;
        let mut position = 0;
        let flow = self.push(input, &mut |run, item| {
            let Item::Node(node) = &item else {
                return Err(eval::not_a_node(span));
            };
            let tree = node.tree().tree_id();
            if at.replace(tree) != Some(tree) {
                if hand_on(run, std::mem::take(&mut items), sink)? == Flow::Stop {
                    return Ok(Flow::Stop);
                }
                held.resize(0, span)?;
            }
            position += 1;
            run.path_focus(each, Focus::new(item, position), span, &mut |_, item| {
                held.grow(item_size(&item), span)?;
                items.push(item);
                Ok(Flow::More)
            })
        })?;
        if flow == Flow::Stop {
            return Ok(Flow::Stop);
        }
        hand_on(self, items, sink)
    }

    /// Runs the step `each` of a path at `span` with every item of
    /// `input` as the focus, as `eval::focuses` gives them.
    fn path_each(
        &mut self,
        input: &Step,
        each: &Step,
        sized: bool,
        span: Span,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        if sized {
            let (items, _held) = self.collect(input, span)?;
            let size = items.len();
            for (i, item) in items.into_iter().enumerate() {
                if self.path_focus(each, Focus::sized(item, i + 1, size), span, sink)? == Flow::Stop
                {
                    return Ok(Flow::Stop);
                }
            }
            return Ok(Flow::More);
        }
        let mut position = 0;
        self.push(input, &mut |run, item| {
            position += 1;
            run.path_focus(each, Focus::new(item, position), span, sink)
        })
    }

    /// Runs the step `each` of a path at `span` with `focus`, which must
    /// be a node. Whoever takes its items is given them under the focus
    /// the path was asked in.
    fn path_focus(&mut self, each: &Step, focus: Focus, span: Span, sink: Sink<'_, 'a>) -> R<Flow> {
        if !matches!(focus.item, Item::Node(_)) {
            return Err(eval::not_a_node(span));
        }
        let mut outer = self.cx.focus.replace(focus);
        let flow = self.push(each, &mut |run, item| {
            std::mem::swap(&mut run.cx.focus, &mut outer);
            let flow = sink(run, item);
            std::mem::swap(&mut run.cx.focus, &mut outer);
            flow
        });
        self.cx.focus = outer;
        flow
    }

    /// [`Self::push`] for the code of a library module. The taker is
    /// given the items in the static context the step was asked in, and
    /// an error of its own is not one that leaves the module's code.
    #[inline]
    fn push_scope(
        &mut self,
        scope: &Arc<urdr_xq_plan::StaticScope>,
        body: &Step,
        sink: Sink<'_, 'a>,
    ) -> R<Flow> {
        let mut outer = self.cx.scope.replace(Arc::clone(scope));
        let mut of_taker = false;
        let flow = self.push(body, &mut |run, item| {
            std::mem::swap(&mut run.cx.scope, &mut outer);
            let flow = sink(run, item);
            std::mem::swap(&mut run.cx.scope, &mut outer);
            of_taker = flow.is_err();
            flow
        });
        self.cx.scope = outer;
        match flow {
            Err(e) if !of_taker => Err(e.raised_in(scope.module.as_ref())),
            flow => flow,
        }
    }

    /// [`Self::push`] for an expression with a default collation of its
    /// own. The taker is given the items under the collation the step
    /// was asked in.
    #[inline(never)]
    fn push_collation(&mut self, step: &Step, sink: Sink<'_, 'a>) -> R<Flow> {
        let StepKind::Collation { uri, body } = &step.kind else {
            return Ok(Flow::More);
        };
        let collation = eval::collation_named(uri.as_deref(), &self.cx, step.span)?;
        let mut outer = self.cx.collation.replace(collation);
        let flow = self.push(body, &mut |run, item| {
            std::mem::swap(&mut run.cx.collation, &mut outer);
            let flow = sink(run, item);
            std::mem::swap(&mut run.cx.collation, &mut outer);
            flow
        });
        self.cx.collation = outer;
        flow
    }

    /// The result of the case of a `typeswitch` that the value of
    /// `operand` selects, or of the default, with the case's variable
    /// bound to the value, as [`eval::type_case`] chooses it.
    #[inline(never)]
    pub(crate) fn case<'s>(
        &mut self,
        operand: &Step,
        cases: &'s [Case],
        named: Option<&NamedCases>,
        default: &'s Case,
    ) -> R<&'s Step> {
        let value = self.few(operand)?;
        let items = match &value {
            Few::None => &[],
            Few::One(item) => std::slice::from_ref(item),
            Few::Many(items) => items.as_slice(),
        };
        let (found, rest) = match named {
            Some(named) => eval::named_case(named, cases, items),
            None => (None, cases),
        };
        let case = found
            .or_else(|| {
                rest.iter()
                    .find(|c| c.types.iter().any(|t| eval::matches_type(items, t)))
            })
            .unwrap_or(default);
        if let Some(place) = case.place {
            self.set(place, Sequence::from(value.into_vec()));
        }
        Ok(&case.body)
    }

    /// [`Self::push`] for `try`. The whole body runs before any of its
    /// items is handed on, so that an error anywhere in it is caught.
    #[inline(never)]
    fn push_try(&mut self, body: &Step, catches: &[Handler], sink: Sink<'_, 'a>) -> R<Flow> {
        match self.few(body) {
            Ok(value) => self.hand(value, sink),
            Err(e) => self.caught(e, catches, sink),
        }
    }

    /// What a `try` gives whose body raised `error`: the items of the
    /// first clause that catches it, or the error, as `eval::caught`.
    #[inline(never)]
    fn caught(&mut self, error: DynamicError, catches: &[Handler], sink: Sink<'_, 'a>) -> R<Flow> {
        if !eval::may_be_caught(&error) {
            return Err(error);
        }
        let Some(clause) = catches.iter().find(|c| eval::catches(&c.tests, &error)) else {
            return Err(error);
        };
        let (bound, places) = eval::caught_values(&error, &self.cx);
        for (place, value) in clause.places.iter().zip(bound) {
            self.set(*place, value);
        }
        let Some(places) = places else {
            return self.push(&clause.body, sink);
        };
        // An error of the clause may be placed where the caught one was
        // raised; an error of the taker is not one of the clause.
        let mut of_taker = false;
        let flow = self.push(&clause.body, &mut |run, item| {
            let flow = sink(run, item);
            of_taker = flow.is_err();
            flow
        });
        match flow {
            Err(e) if !of_taker => Err(eval::caught_again(e, places, error.span)),
            flow => flow,
        }
    }

    /// `some` or `every` of `bindings`, as `eval::quantified`: the
    /// sequences are read as far as the item that decides.
    #[inline(never)]
    fn quantified(&mut self, every: bool, bindings: &[Ranging], satisfies: &Step) -> R<bool> {
        let Some((first, rest)) = bindings.split_first() else {
            return self.truth(satisfies, satisfies.span);
        };
        let interrupt = &self.ctx().interrupt;
        let at = first.input.span;
        let mut answer = every;
        self.push(&first.input, &mut |run, item| {
            // Each iteration is a chance to stop a long-running query.
            interrupt.check(at)?;
            if let Some(ty) = &first.ty
                && !eval::matches_type(std::slice::from_ref(&item), ty)
            {
                return Err(eval::type_error(
                    format!(
                        "a value of {} does not match its declared type",
                        first.var.name
                    ),
                    at,
                ));
            }
            run.set(first.place, Sequence::one(item));
            if run.quantified(every, rest, satisfies)? != every {
                answer = !every;
                return Ok(Flow::Stop);
            }
            Ok(Flow::More)
        })?;
        Ok(answer)
    }

    /// The map of a map constructor, as
    /// [`crate::functions::map_constructor`] makes it.
    #[inline(never)]
    fn map(&mut self, entries: &[(Step, Step)]) -> R<Item> {
        let mut m = urdr_xdm::XdmMap::new();
        for (k, v) in entries {
            // A literal, the commonest key, is taken as it is.
            let key = match &k.kind {
                StepKind::Literal(key) => key.clone(),
                _ => {
                    let (value, _) = self.collect(k, k.span)?;
                    functions::map_key(value, k.span)?
                }
            };
            functions::map_key_is_new(&m, &key, k.span)?;
            m.insert(key, self.argument(v)?);
        }
        Ok(Item::Map(m))
    }

    /// [`Self::push`] for a node constructor: the node as a tree of its
    /// own, as `eval` gives it. A text constructor of no content gives
    /// none, and after an element or a document come the maps that rose
    /// out of its content.
    ///
    /// Never inlined, and what builds the node is not inlined into it:
    /// this is on the stack while everything that takes the node runs,
    /// so it holds as little as it can.
    #[inline(never)]
    fn push_node(&mut self, step: &Step, sink: Sink<'_, 'a>) -> R<Flow> {
        if !matches!(
            step.kind,
            StepKind::Element { .. } | StepKind::Document { .. }
        ) {
            return match self.node_alone(step)? {
                Some(node) => sink(self, node),
                None => Ok(Flow::More),
            };
        }
        let mut risen = Vec::new();
        let node = self.tree_alone(step, &mut risen)?;
        if sink(self, node)? == Flow::Stop {
            return Ok(Flow::Stop);
        }
        self.hand(Few::from(risen), sink)
    }

    /// [`Self::push`] for a step that has its value at hand. A call
    /// gives what it returned, whatever its type says.
    #[inline]
    fn push_value(&mut self, step: &Step, sink: Sink<'_, 'a>) -> R<Flow> {
        let value = match &step.kind {
            StepKind::Call { .. } | StepKind::UserCall { .. } => self.returned(step)?,
            _ => self.at_hand(step)?,
        };
        self.hand(value, sink)
    }

    /// Hands the items of `value` to `sink`.
    fn hand(&mut self, value: Few, sink: Sink<'_, 'a>) -> R<Flow> {
        match value {
            Few::None => Ok(Flow::More),
            Few::One(item) => sink(self, item),
            Few::Many(items) => {
                for item in items {
                    if sink(self, item)? == Flow::Stop {
                        return Ok(Flow::Stop);
                    }
                }
                Ok(Flow::More)
            }
        }
    }

    /// Binds the variable of a `let` clause, as [`crate::flwor`] does:
    /// the value is checked against the declared type.
    pub(crate) fn bind(
        &mut self,
        place: usize,
        var: &LocalVar,
        ty: Option<&SeqType>,
        value: &Step,
    ) -> R<()> {
        let bound = self.argument(value)?;
        crate::flwor::check(bound.as_slice(), ty, var, value.span)?;
        self.set(place, bound);
        Ok(())
    }

    /// The one atomic value of `step` as an operand, or none, as
    /// [`eval::operand_atom`] gives it.
    #[inline]
    fn atom(&mut self, step: &Step) -> R<Option<AtomicValue>> {
        // The two commonest operands, a literal and a variable of one
        // atomic value, where they are asked for.
        match &step.kind {
            StepKind::Literal(v) => return Ok(Some(v.clone())),
            StepKind::Place(place) => {
                if let [Item::Atomic(a)] = self.place(*place).as_slice() {
                    return Ok(Some(a.clone()));
                }
            }
            _ => {}
        }
        self.atom_of(step)
    }

    /// [`Self::atom`] for every other operand.
    #[inline(never)]
    fn atom_of(&mut self, step: &Step) -> R<Option<AtomicValue>> {
        let span = step.span;
        match &step.kind {
            StepKind::Old { op, reads } => self.with_old(reads, |cx| eval::operand_atom(op, cx)),
            StepKind::Empty => Ok(None),
            StepKind::Literal(v) => Ok(Some(v.clone())),
            StepKind::Place(place) => match self.place(*place).as_slice() {
                [] => Ok(None),
                [Item::Atomic(a)] => Ok(Some(a.clone())),
                items => eval::single_atom(Box::new(items.iter().cloned().map(Ok)), span),
            },
            StepKind::Arithmetic { op, lhs, rhs } => {
                let Some(a) = self.atom(lhs)? else {
                    return Ok(None);
                };
                let Some(b) = self.atom(rhs)? else {
                    return Ok(None);
                };
                ops::arithmetic_with_timezone(*op, &a, &b, self.ctx().implicit_timezone)
                    .map(Some)
                    .map_err(|e| eval::xdm_error(&e, span))
            }
            StepKind::Unary { negate, operand } => {
                let Some(value) = self.atom(operand)? else {
                    return Ok(None);
                };
                ops::unary(*negate, &value)
                    .map(Some)
                    .map_err(|e| eval::xdm_error(&e, span))
            }
            kind if kind.at_hand() => match self.at_hand(step)? {
                Few::None => Ok(None),
                Few::One(Item::Atomic(a)) => Ok(Some(a)),
                // A node or an array may hold any number of values.
                Few::One(item) => eval::single_atom(Box::new(std::iter::once(Ok(item))), span),
                Few::Many(items) => eval::single_atom(Box::new(items.into_iter().map(Ok)), span),
            },
            // Read as far as the second value, which is an error.
            _ => {
                let mut values = Vec::new();
                self.push(step, &mut |_, item| {
                    eval::atomize(item, &mut values, span)?;
                    if values.len() > 1 {
                        return Err(eval::more_than_one(span));
                    }
                    Ok(Flow::More)
                })?;
                Ok(values.pop())
            }
        }
    }

    /// The effective boolean value of `step`, as [`eval::truth_at`]
    /// gives it; `at` is the place to name when the value has none.
    fn truth(&mut self, step: &Step, at: Span) -> R<bool> {
        let span = step.span;
        match &step.kind {
            StepKind::Old { op, reads } => self.with_old(reads, |cx| eval::truth_at(op, cx, at)),
            StepKind::Empty => Ok(false),
            StepKind::Place(place) => match self.place(*place).as_slice() {
                [] => Ok(false),
                [item] => eval::item_truth(item, at),
                items => eval::ebv(Box::new(items.iter().cloned().map(Ok)), at),
            },
            StepKind::ContextItem => match &self.cx.focus {
                Some(f) => eval::item_truth(&f.item, at),
                None => Err(eval::absent(span)),
            },
            // The value of the branch taken is the value of the whole.
            StepKind::If {
                cond,
                then,
                otherwise,
            } => {
                let branch = self.branch(cond, then, otherwise)?;
                self.truth(branch, at)
            }
            StepKind::And(a, b) => Ok(self.truth(a, a.span)? && self.truth(b, b.span)?),
            StepKind::Or(a, b) => Ok(self.truth(a, a.span)? || self.truth(b, b.span)?),
            StepKind::Truth { input, negate } => Ok(self.truth(input, span)? != *negate),
            StepKind::Holds {
                what: Holds::Exists,
                place,
            } => Ok(!self.place(*place).is_empty()),
            StepKind::Holds {
                what: Holds::Empty,
                place,
            } => Ok(self.place(*place).is_empty()),
            StepKind::General { op, lhs, rhs } => self.general(*op, lhs, rhs, span),
            // No value on one side gives the empty sequence, which is
            // false.
            StepKind::Value { op, lhs, rhs } => {
                Ok(self.value_comparison(*op, lhs, rhs, span)?.unwrap_or(false))
            }
            StepKind::InstanceOf { input, ty } => self.instance_of(input, ty),
            StepKind::Quantified {
                every,
                bindings,
                satisfies,
            } => self.quantified(*every, bindings, satisfies),
            kind if kind.at_hand() => match self.at_hand(step)? {
                Few::None => Ok(false),
                Few::One(item) => eval::item_truth(&item, at),
                Few::Many(items) => eval::ebv(Box::new(items.into_iter().map(Ok)), at),
            },
            _ => self.truth_of_items(step, at),
        }
    }

    /// [`Self::truth`] for a step whose items come one at a time, as
    /// [`eval::ebv`] reads a stream: a first item that is no atomic
    /// value decides, and after an atomic value the stream is asked for
    /// one item more, which there must not be.
    #[inline(never)]
    fn truth_of_items(&mut self, step: &Step, at: Span) -> R<bool> {
        let mut first = None;
        let mut second = false;
        let read = self.push(step, &mut |_, item| {
            if first.is_some() {
                second = true;
                return Ok(Flow::Stop);
            }
            let decided = !matches!(item, Item::Atomic(_));
            first = Some(item);
            Ok(if decided { Flow::Stop } else { Flow::More })
        });
        match first {
            None => read.map(|_| false),
            Some(item) if second || (read.is_err() && matches!(item, Item::Atomic(_))) => {
                // An error where the second item would come counts as
                // one, as it does for `ebv`.
                let _ = item;
                Err(eval::ebv_error(at))
            }
            Some(item) => eval::item_truth(&item, at),
        }
    }

    /// `input instance of ty`, as [`eval::instance_of`]: the value of a
    /// variable and the context item are looked at where they are.
    fn instance_of(&mut self, input: &Step, ty: &SeqType) -> R<bool> {
        match &input.kind {
            StepKind::Place(place) => {
                return Ok(eval::matches_type(self.place(*place).as_slice(), ty));
            }
            StepKind::ContextItem => {
                if let Some(f) = &self.cx.focus {
                    return Ok(eval::matches_type(std::slice::from_ref(&f.item), ty));
                }
            }
            _ => {}
        }
        let (items, _held) = self.collect(input, input.span)?;
        Ok(eval::matches_type(&items, ty))
    }

    /// A value comparison, as `eval::value_comparison`.
    fn value_comparison(
        &mut self,
        c: Comparison,
        lhs: &Step,
        rhs: &Step,
        span: Span,
    ) -> R<Option<bool>> {
        let Some(l) = self.atom(lhs)? else {
            return Ok(None);
        };
        let Some(r) = self.atom(rhs)? else {
            return Ok(None);
        };
        eval::value_compare(l, r, c, &self.cx, span).map(Some)
    }

    /// A general comparison, as `eval::general_comparison` outside XPath
    /// 1.0 compatibility mode, for sides that are no ranges
    /// ([`eval::may_be_known_range`]).
    fn general(&mut self, c: Comparison, lhs: &Step, rhs: &Step, span: Span) -> R<bool> {
        let Some((right, _held)) = self.right(rhs)? else {
            return Ok(false);
        };
        let right = right.as_slice();
        if right.is_empty() {
            return Ok(false);
        }
        let spans = (span, lhs.span);
        let mut left = Vec::new();
        match &lhs.kind {
            StepKind::Old { op, reads } => {
                self.with_old(reads, |cx| eval::comparison_left(c, op, right, cx, span))
            }
            kind if kind.at_hand() => match self.at_hand(lhs)? {
                Few::None => Ok(false),
                Few::One(item) => eval::left_matches(c, item, right, &mut left, &self.cx, spans),
                Few::Many(items) => {
                    for item in items {
                        if eval::left_matches(c, item, right, &mut left, &self.cx, spans)? {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                }
            },
            // Read one item at a time: the first match ends it.
            _ => {
                let mut found = false;
                self.push(lhs, &mut |run, item| {
                    found = eval::left_matches(c, item, right, &mut left, &run.cx, spans)?;
                    Ok(if found { Flow::Stop } else { Flow::More })
                })?;
                Ok(found)
            }
        }
    }

    /// The right side of a general comparison, as
    /// [`eval::comparison_right`] gives it.
    fn right(&mut self, rhs: &Step) -> R<Option<(Right, Reservation)>> {
        let span = rhs.span;
        let ctx = self.ctx();
        let one = |a: AtomicValue| -> R<Option<(Right, Reservation)>> {
            let held = ctx.interrupt.reserve(atomic_size(&a), span)?;
            Ok(Some((Right::One(a), held)))
        };
        match &rhs.kind {
            StepKind::Old { op, reads } => {
                self.with_old(reads, |cx| eval::comparison_right(op, cx))
            }
            StepKind::Literal(v) => one(v.clone()),
            kind if kind.at_hand() => {
                if let StepKind::Place(place) = kind
                    && let [Item::Atomic(a)] = self.place(*place).as_slice()
                {
                    return one(a.clone());
                }
                match self.at_hand(rhs)? {
                    Few::None => Ok(None),
                    Few::One(item) => eval::right_of_one(Some(item), ctx, span),
                    Few::Many(items) => {
                        let mut held = ctx.interrupt.reserve(0, span)?;
                        for item in &items {
                            held.grow(item_size(item), span)?;
                        }
                        let many = eval::atomize_all(Box::new(items.into_iter().map(Ok)), span)?;
                        Ok(Some((Right::Many(many), held)))
                    }
                }
            }
            _ => {
                let (items, held) = self.collect(rhs, span)?;
                let many = eval::atomize_all(Box::new(items.into_iter().map(Ok)), span)?;
                Ok(Some((Right::Many(many), held)))
            }
        }
    }

    /// Calls the built-in function `function`, as
    /// [`crate::functions::library_call`] does: the arguments from left
    /// to right, held in a place of the size the call needs (a list for
    /// more than four).
    fn library(
        &mut self,
        function: &urdr_xq_functions::BuiltinFunction,
        args: &[Step],
        rules: Option<&[functions::ArgumentRule]>,
        span: Span,
    ) -> R<Sequence> {
        match args {
            [] => functions::library_given(function, rules, &mut [], &self.cx, span),
            [a] => {
                let mut given = [self.argument(a)?];
                functions::library_given(function, rules, &mut given, &self.cx, span)
            }
            [a, b] => {
                let mut given = [self.argument(a)?, self.argument(b)?];
                functions::library_given(function, rules, &mut given, &self.cx, span)
            }
            [a, b, c] => {
                let mut given = [self.argument(a)?, self.argument(b)?, self.argument(c)?];
                functions::library_given(function, rules, &mut given, &self.cx, span)
            }
            [a, b, c, d] => {
                let mut given = [
                    self.argument(a)?,
                    self.argument(b)?,
                    self.argument(c)?,
                    self.argument(d)?,
                ];
                functions::library_given(function, rules, &mut given, &self.cx, span)
            }
            _ => {
                let mut given = args
                    .iter()
                    .map(|a| self.argument(a))
                    .collect::<R<Vec<_>>>()?;
                functions::library_given(function, rules, &mut given, &self.cx, span)
            }
        }
    }

    /// Calls the declared function number `function`: the arguments in
    /// order, each computed before the body runs, as
    /// `eval::declared_call` calls it. A function whose body runs from
    /// its steps is entered here, its frame after the caller's; any
    /// other is called as it was before.
    fn call(&mut self, function: usize, args: &[Step], span: Span) -> R<Returned> {
        let q = Rc::clone(&self.cx.q);
        let entered = q.functions.get(function).and_then(|f| {
            let direct = f.memo == urdr_xq_plan::Memo::Never && args.len() == f.params.len();
            let body = body(f, &q.functions).filter(|b| direct && b.runs())?;
            Some((f, body))
        });
        let Some((f, body)) = entered else {
            let args = args
                .iter()
                .map(|a| self.argument(a))
                .collect::<R<Vec<_>>>()?;
            return functions::call_declared(function, args, &self.cx, span);
        };
        let top = self.frame.len();
        let out = self.enter(f, body, args, top, span, |run, body| {
            functions::returned(run.few(&body.root)?, f.ret.as_ref(), span)
        });
        self.frame.truncate(top);
        out
    }

    /// Enters a call of `f`, whose body `body` runs from its steps: what
    /// `functions::invoke_body` does before the body runs, with the
    /// frame of the call from `top` on. `inside` runs the body, in its
    /// context; the caller takes the frame away.
    #[inline]
    pub(crate) fn enter<T>(
        &mut self,
        f: &UserFunction,
        body: &Body,
        args: &[Step],
        top: usize,
        span: Span,
        inside: impl FnOnce(&mut Self, &Body) -> R<T>,
    ) -> R<T> {
        // The arguments take the first places of the body.
        if self.frame.capacity() < top + body.places {
            self.cx.q.spare.room(&mut self.frame, top + body.places);
        }
        for a in args {
            let value = self.argument(a)?;
            self.frame.push(value);
        }
        let q = Rc::clone(&self.cx.q);
        let _depth = q.enter(span)?;
        // Every call is a chance to stop a long-running query.
        q.ctx.interrupt.check(span)?;
        for (i, p) in f.params.iter().enumerate() {
            let value = std::mem::take(&mut self.frame[top + i]);
            self.frame[top + i] = functions::parameter(p, value, &self.cx, span)?;
        }
        self.frame.resize(top + body.places, Sequence::empty());
        // The body runs without a focus, in the static context of its
        // own module.
        let base = std::mem::replace(&mut self.base, top);
        let focus = self.cx.focus.take();
        let scope = self.cx.scope.take();
        let xpath1 = self.cx.xpath1.take();
        let collation = self.cx.collation.take();
        let out = inside(self, body);
        self.base = base;
        self.cx.focus = focus;
        self.cx.scope = scope;
        self.cx.xpath1 = xpath1;
        self.cx.collation = collation;
        out
    }
}

pub(crate) fn integer(n: usize) -> Sequence {
    Sequence::one(AtomicValue::integer(i64::try_from(n).unwrap_or(i64::MAX)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;

    fn lengths(frames: &[Sequence]) -> Vec<usize> {
        frames.iter().map(Sequence::len).collect()
    }

    /// The body of the query `q` and its functions.
    fn planned(q: &str) -> (Op, std::sync::Arc<[UserFunction]>) {
        use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
        use urdr_xq_syntax::{Language, Version};
        let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
        let program = analyze_program(q, &ctx, &NoModules).unwrap();
        let plan = urdr_xq_plan::lower(&program.main).unwrap();
        match plan.kind {
            urdr_xq_plan::OpKind::Program {
                body, functions, ..
            } => (*body, functions),
            _ => (plan, std::sync::Arc::from(Vec::new())),
        }
    }

    /// The body of a query has steps when its outermost operator has
    /// one, with a place for each of its variables, whether the query
    /// has declarations or not.
    #[test]
    fn the_body_of_a_query_has_steps_where_its_outermost_operator_has_one() {
        let ctx = DynamicContext::default();
        for (q, places) in [
            ("for $i in 1 to 3 return $i + 1", 1),
            ("let $a := 1 let $b := (2, 3) return ($a, $b)", 2),
            ("<a>{1 + 1}</a>", 0),
            (
                "declare function local:one($x) { $x + 1 }; \
                 for $i in 1 to 3 let $j := local:one($i) return $j",
                2,
            ),
            ("declare namespace p = 'urn:p'; <p:a/>/self::p:a", 0),
            // An operator without a step inside the body, here a sort,
            // does not keep the body from having steps.
            (
                "for $i in 1 to 3 return (for $j in $i order by $j return $j)",
                1,
            ),
        ] {
            let (body, functions) = planned(q);
            let steps = main(&body, &functions, &ctx).unwrap_or_else(|| panic!("{q}"));
            assert_eq!(steps.places, places, "{q}");
            assert!(steps.runs(), "{q}");
        }
        // No step yet for a sort, a lookup and a set operation.
        for q in [
            "for $i in (3, 1, 2) order by $i return $i",
            "map { 'a': 1 }?a",
            "(<a/>, <b/>) union <c/>",
            "declare function local:one($x) { $x + 1 }; (1, 2)[local:one(.) = 2]",
        ] {
            let (body, functions) = planned(q);
            assert!(main(&body, &functions, &ctx).is_none(), "{q}");
        }
    }

    /// The old way, XPath 1.0 compatibility mode and the older versions
    /// of the language make no steps for the body of a query.
    #[test]
    fn only_a_run_under_the_3_1_rules_has_steps_for_the_body_of_a_query() {
        use urdr_xq_syntax::Version;
        let (body, functions) = planned("for $i in 1 to 3 return $i + 1");
        let steps = |ctx: DynamicContext| main(&body, &functions, &ctx).is_some();
        assert!(steps(DynamicContext::default()));
        assert!(!steps(DynamicContext {
            old_evaluation: true,
            ..DynamicContext::default()
        }));
        assert!(!steps(DynamicContext {
            xpath1_compatibility: true,
            ..DynamicContext::default()
        }));
        for version in [Version::V1_0, Version::V3_0] {
            assert!(
                !steps(DynamicContext {
                    version,
                    ..DynamicContext::default()
                }),
                "{version:?}"
            );
        }
        assert!(steps(DynamicContext {
            version: Version::V4_0,
            ..DynamicContext::default()
        }));
    }

    /// A list that never grew is the list of the arguments, and is not
    /// kept.
    #[test]
    fn a_list_with_room_for_its_body_is_left_alone() {
        let spare = Spare::default();
        spare.keep(Vec::with_capacity(Spare::ROOM));
        let args = vec![integer(1), Sequence::empty()];
        let block = args.as_ptr();
        let frames = spare.frames(args, 2);
        assert_eq!(frames.as_ptr(), block);
        assert_eq!(lengths(&frames), [1, 0]);
        spare.keep(frames);
        assert_eq!(spare.0.borrow().len(), 1);
    }

    /// A list that has to grow is given room for more than the body that
    /// asks, and a list that was kept comes back empty of what the run
    /// before left in it, with the arguments first and every place of the
    /// body, and with the room it had.
    #[test]
    fn a_kept_list_comes_back_with_its_room_and_without_its_values() {
        let spare = Spare::default();
        let mut first = spare.frames(vec![integer(1)], 3);
        assert_eq!(lengths(&first), [1, 0, 0]);
        assert!(first.capacity() >= Spare::ROOM);
        // What nested calls and a `let` leave behind.
        first[2] = integer(7);
        first.resize(100, integer(9));
        let (block, room) = (first.as_ptr(), first.capacity());
        spare.keep(first);

        let second = spare.frames(vec![integer(2), Sequence::empty()], 4);
        assert_eq!(lengths(&second), [1, 0, 0, 0]);
        assert_eq!((second.as_ptr(), second.capacity()), (block, room));
        // That list is in use: the next run gets one of its own.
        let third = spare.frames(vec![integer(3)], 2);
        assert_eq!(lengths(&third), [1, 0]);
        assert_ne!(third.as_ptr(), block);
    }

    /// A nested call that needs room takes a kept list too, and keeps the
    /// frames below it; a list that has grown before grows on its own.
    #[test]
    fn a_list_takes_a_kept_one_the_first_time_it_grows() {
        let spare = Spare::default();
        let kept = Vec::with_capacity(Spare::ROOM);
        let block = kept.as_ptr();
        spare.keep(kept);
        spare.keep(Vec::with_capacity(Spare::ROOM));

        let mut frames = vec![integer(1), Sequence::empty()];
        spare.room(&mut frames, 5);
        assert_eq!(lengths(&frames), [1, 0]);
        assert_eq!(spare.0.borrow().len(), 1);
        frames.resize(Spare::ROOM, Sequence::empty());
        spare.room(&mut frames, Spare::ROOM + 3);
        assert!(frames.capacity() >= Spare::ROOM + 3);
        assert_eq!(frames.len(), Spare::ROOM);
        assert_eq!(frames[0].len(), 1);
        // The second kept list was not taken, and the first is the one
        // that was kept last.
        assert_eq!(spare.0.borrow().len(), 1);
        assert_eq!(spare.0.borrow()[0].as_ptr(), block);
    }

    /// The table has a bound: on how many lists, and on how long a list
    /// it keeps.
    #[test]
    fn the_lists_kept_are_bounded() {
        let spare = Spare::default();
        spare.keep(Vec::with_capacity(Spare::PLACES + 1));
        spare.keep(Vec::with_capacity(Spare::ROOM - 1));
        assert!(spare.0.borrow().is_empty());
        for _ in 0..Spare::LISTS + 5 {
            spare.keep(vec![integer(1); Spare::ROOM]);
        }
        assert_eq!(spare.0.borrow().len(), Spare::LISTS);
        assert!(spare.0.borrow().iter().all(Vec::is_empty));
    }
}
