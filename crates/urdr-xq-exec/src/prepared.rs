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

use std::rc::Rc;
use std::sync::Arc;

use urdr_xdm::{AtomicValue, Item, Sequence};
use urdr_xq_functions::ops;
use urdr_xq_plan::{Comparison, LocalVar, Op, SeqType, Span, UserFunction};

use crate::eval::{self, Cx, Env, Few, Focus, Right};
use crate::functions::{self, Returned};
use crate::steps::{Body, Holds, Step, StepKind};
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
    /// the body. `cx` is the context of the body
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

    fn place(&self, place: usize) -> &Sequence {
        &self.frame[self.base + place]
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

    /// [`Self::few`] for a step whose items come one at a time: they are
    /// collected, each counted as it comes, as `eval::collect_few`
    /// collects a stream.
    #[inline(never)]
    fn collected(&mut self, step: &Step) -> R<Few> {
        let span = step.span;
        let mut held = self.ctx().interrupt.reserve(0, span)?;
        let mut one = None;
        let mut out = Vec::new();
        self.push(step, &mut |_, item| {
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
            StepKind::And(..)
            | StepKind::Or(..)
            | StepKind::Truth { .. }
            | StepKind::General { .. }
            | StepKind::InstanceOf { .. } => boolean(self.truth(step, span)?),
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
                StepKind::Scope { scope, body } => self.push_scope(scope, body, sink),
                StepKind::Attribute { .. } | StepKind::Text(_) | StepKind::Element { .. } => {
                    self.push_node(step, sink)
                }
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
            var,
            ty,
            item_ty,
            allowing_empty,
            input,
            body,
        } = &step.kind
        else {
            return Ok(Flow::More);
        };
        let interrupt = &self.ctx().interrupt;
        let at = input.span;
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

    /// [`Self::push`] for a node constructor: the node as a tree of its
    /// own, as `eval` gives it. A text constructor of no content gives
    /// none, and after an element come the maps that rose out of its
    /// content.
    #[inline]
    fn push_node(&mut self, step: &Step, sink: Sink<'_, 'a>) -> R<Flow> {
        if !matches!(step.kind, StepKind::Element { .. }) {
            return match self.node_alone(step)? {
                Some(node) => sink(self, node),
                None => Ok(Flow::More),
            };
        }
        let mut risen = Vec::new();
        let node = self.element_alone(step, &mut risen)?;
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
