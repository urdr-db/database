//! Building a prepared function body ([`crate::steps`]) straight into
//! an open node of the tree a constructor makes (performance review of
//! 25 Nov 2026, finding Q4, stage 6).
//!
//! This is [`Builder::walk`] for steps: a sequence, a conditional, the
//! `let` and `for` clauses, a simple map, the code of a library module
//! and a call of a declared function are gone through, and an element constructor found there
//! builds its element into the open node. Every other step gives its
//! items ([`Run::push`]), which are added as the items of any value are.
//! An operator that has no step of its own ([`StepKind::Old`]) is walked
//! as it was before.
//!
//! What is computed, in which order, the errors and the nodes are those
//! of [`Builder::walk`] for the operators the steps were made from.

use std::rc::Rc;
use std::sync::Arc;

use urdr_xdm::{Item, Sequence};
use urdr_xq_plan::{CopyNamespaces, Span};

use crate::DynamicError;
use crate::construct::{
    Builder, Outer, atomic_string, attribute_name, joined_atoms, lone_attribute_name, placed,
};
use crate::eval::Focus;
use crate::prepared::{Flow, Run, body};
use crate::steps::{Step, StepKind};

type R<T> = Result<T, DynamicError>;

/// Where the value of a step goes: what [`Builder::walk`] is told about
/// the enclosed expression it walks.
pub(crate) struct Walk<'w> {
    /// The static context of the constructor of the open node.
    pub(crate) outer: &'w Outer,
    /// The `copy-namespaces` mode of that constructor.
    pub(crate) copy: CopyNamespaces,
    /// The place of the enclosed expression.
    pub(crate) at: Span,
}

impl<'a> Run<'a> {
    /// Adds the value of `step` to the open node of `b`, as
    /// [`Builder::walk`] adds the value of the operator the step was
    /// made from. `previous_atomic` is whether the item before the
    /// value, in the same enclosed expression, was an atomic value.
    ///
    /// Each kind of step is a function of its own, as for
    /// [`Run::push`].
    pub(crate) fn build(
        &mut self,
        mut step: &Step,
        b: &mut Builder<'_>,
        w: &Walk<'_>,
        previous_atomic: &mut bool,
    ) -> R<()> {
        loop {
            let span = step.span;
            return match &step.kind {
                StepKind::Empty => Ok(()),
                StepKind::Old { op, reads } => self.with_old(reads, |cx| {
                    b.walk(op, cx, w.outer, w.copy, w.at, previous_atomic)
                }),
                StepKind::Sequence(steps) => {
                    for s in steps {
                        self.build(s, b, w, previous_atomic)?;
                    }
                    Ok(())
                }
                StepKind::If {
                    cond,
                    then,
                    otherwise,
                } => {
                    step = self.branch(cond, then, otherwise)?;
                    continue;
                }
                StepKind::Let { .. } => self.build_let(step, b, w, previous_atomic),
                StepKind::For { .. } => self.build_for(step, b, w, previous_atomic),
                StepKind::SimpleMap { .. } => self.build_map(step, b, w, previous_atomic),
                StepKind::Call {
                    lead: true, args, ..
                } if b.takes_lead() && args.len() == 1 => {
                    let open = b.lead_opens(span, &self.cx.scope);
                    self.build(&args[0], b, w, previous_atomic)?;
                    // The argument ends: the leading nodes are all there
                    // is.
                    b.leading_ends(w.copy, w.at)
                        .map_err(|e| placed(e, &self.cx, w.outer))?;
                    b.lead_closes(open);
                    Ok(())
                }
                StepKind::Call {
                    function,
                    args,
                    rules,
                    bindings: true,
                    ..
                } if b.takes_bindings() && args.len() == 1 => {
                    let given = self.argument(&args[0])?;
                    b.bindings_of(
                        function,
                        *rules,
                        given,
                        &self.cx,
                        w.outer,
                        w.copy,
                        (span, w.at),
                        previous_atomic,
                    )
                }
                StepKind::UserCall {
                    function,
                    args,
                    walks: true,
                    ..
                } if b.builds_as(&self.cx.q.scope) => {
                    self.call_built(*function, args, span, b, w, previous_atomic)
                }
                StepKind::Scope { scope, body } if b.builds_as(scope) => {
                    let outer = self.cx.scope.replace(Arc::clone(scope));
                    let out = self.build(body, b, w, previous_atomic);
                    self.cx.scope = outer;
                    out.map_err(|e| e.raised_in(scope.module.as_ref()))
                }
                StepKind::Collation { .. } => self.build_collation(step, b, w, previous_atomic),
                // The case is chosen as `push` chooses it; its result is
                // built here like the branch of a conditional.
                StepKind::Typeswitch {
                    operand,
                    cases,
                    named,
                    default,
                } => {
                    step = self.case(operand, cases, named.as_deref(), default)?;
                    continue;
                }
                // A document node in the content gives its children, so
                // its content is built as the children of the open node.
                StepKind::Document {
                    content,
                    copy: within,
                } if within.preserve && within.inherit && b.takes_document(self.cx.scope()) => {
                    // A node built in place takes the count a tree of
                    // its own would take, so that the trees made after
                    // it have the same places either way.
                    urdr_xdm::Place::skip();
                    *previous_atomic = false;
                    b.leading_ends(w.copy, w.at)
                        .map_err(|e| placed(e, &self.cx, w.outer))?;
                    self.build_document(content, *within, b)
                }
                StepKind::Element { .. } => {
                    urdr_xdm::Place::skip();
                    *previous_atomic = false;
                    b.leading_ends(w.copy, w.at)
                        .map_err(|e| placed(e, &self.cx, w.outer))?;
                    self.element(step, b, true)
                }
                StepKind::Attribute { .. } | StepKind::Text(_) => {
                    urdr_xdm::Place::skip();
                    self.build_node(step, b, w, previous_atomic)
                }
                _ => self.items(step, b, w, previous_atomic),
            };
        }
    }

    /// [`Self::build`] for a `let` clause and what follows it.
    #[inline]
    fn build_let(
        &mut self,
        step: &Step,
        b: &mut Builder<'_>,
        w: &Walk<'_>,
        previous_atomic: &mut bool,
    ) -> R<()> {
        let StepKind::Let {
            place,
            var,
            ty,
            value,
            body,
        } = &step.kind
        else {
            return Ok(());
        };
        self.bind(*place, var, ty.as_ref(), value)?;
        let out = self.build(body, b, w, previous_atomic);
        self.set(*place, Sequence::empty());
        out
    }

    /// [`Self::build`] for a `for` clause and what follows it.
    #[inline]
    fn build_for(
        &mut self,
        step: &Step,
        b: &mut Builder<'_>,
        w: &Walk<'_>,
        previous_atomic: &mut bool,
    ) -> R<()> {
        let StepKind::For {
            place,
            position,
            ty,
            allowing_empty,
            input,
            turn,
        } = &step.kind
        else {
            return Ok(());
        };
        let (var, item_ty, body) = (&turn.var, &turn.item_ty, &turn.body);
        let at = input.span;
        // The turns of a loop over a variable's value may run on several
        // threads ([`crate::division`]): a turn in place builds into the
        // open node, and what a turn apart gave is added item by item.
        if self.cx.divides()
            && let StepKind::Place(from) = &input.kind
            && !(*allowing_empty && self.place(*from).is_empty())
        {
            let items = self.place(*from).clone();
            let each = crate::division::Each {
                place: *place,
                position: *position,
                at,
                turn,
            };
            return self
                .turns(&items, &each, &mut |run, out| {
                    match out {
                        crate::division::Out::Here(_) => {
                            run.build(body, b, w, previous_atomic)?;
                        }
                        crate::division::Out::Item(item) => {
                            b.item(item, previous_atomic, w.copy, w.at)
                                .map_err(|e| placed(e, &run.cx, w.outer))?;
                        }
                    }
                    Ok(Flow::More)
                })
                .map(|_| ());
        }
        let interrupt = &self.ctx().interrupt;
        let mut seen = 0usize;
        self.push(input, &mut |run, item| {
            // Each turn is a chance to stop a long-running query.
            interrupt.check(at)?;
            seen += 1;
            crate::flwor::check(std::slice::from_ref(&item), item_ty.as_ref(), var, at)?;
            run.set(*place, Sequence::one(item));
            if let Some(p) = position {
                run.set(*p, crate::prepared::integer(seen));
            }
            run.build(body, b, w, previous_atomic)?;
            Ok(Flow::More)
        })?;
        if *allowing_empty && seen == 0 {
            crate::flwor::check(&[], ty.as_ref(), var, at)?;
            self.set(*place, Sequence::empty());
            if let Some(p) = position {
                self.set(*p, crate::prepared::integer(0));
            }
            return self.build(body, b, w, previous_atomic);
        }
        Ok(())
    }

    /// [`Self::build`] for a simple map.
    #[inline]
    fn build_map(
        &mut self,
        step: &Step,
        b: &mut Builder<'_>,
        w: &Walk<'_>,
        previous_atomic: &mut bool,
    ) -> R<()> {
        let StepKind::SimpleMap {
            input,
            mapping,
            sized,
        } = &step.kind
        else {
            return Ok(());
        };
        let mut each = |run: &mut Self, focus: Focus| -> R<()> {
            let outer = run.cx.focus.replace(focus);
            let out = run.build(mapping, b, w, previous_atomic);
            run.cx.focus = outer;
            out
        };
        if *sized {
            // The mapping reads the context size: the input is collected
            // first.
            let (items, _held) = self.collect(input, step.span)?;
            let size = items.len();
            for (i, item) in items.into_iter().enumerate() {
                each(self, Focus::sized(item, i + 1, size))?;
            }
            return Ok(());
        }
        let mut position = 0;
        self.push(input, &mut |run, item| {
            position += 1;
            each(run, Focus::new(item, position))?;
            Ok(Flow::More)
        })
        .map(|_| ())
    }

    /// [`Self::build`] for an expression with a default collation of its
    /// own. Not part of `build`, whose frame every level of a recursion
    /// through a constructor pays for.
    #[inline(never)]
    fn build_collation(
        &mut self,
        step: &Step,
        b: &mut Builder<'_>,
        w: &Walk<'_>,
        previous_atomic: &mut bool,
    ) -> R<()> {
        let StepKind::Collation { uri, body } = &step.kind else {
            return Ok(());
        };
        let collation = crate::eval::collation_named(uri.as_deref(), &self.cx, step.span)?;
        let outer = self.cx.collation.replace(collation);
        let out = self.build(body, b, w, previous_atomic);
        self.cx.collation = outer;
        out
    }

    /// [`Self::build`] for a document constructor whose content is built
    /// as the children of the open node, under its own `copy-namespaces`
    /// mode `within`.
    #[inline(never)]
    fn build_document(
        &mut self,
        content: &Step,
        within: CopyNamespaces,
        b: &mut Builder<'_>,
    ) -> R<()> {
        let open = b.document_within_opens(&self.cx);
        let mut atomic = false;
        let outer = self.cx.scope.clone();
        let w = Walk {
            outer: &outer,
            copy: within,
            at: content.span,
        };
        self.build(content, b, &w, &mut atomic)?;
        b.document_within_closes(open);
        Ok(())
    }

    /// [`Self::build`] for an attribute or a text constructor.
    #[inline]
    fn build_node(
        &mut self,
        step: &Step,
        b: &mut Builder<'_>,
        w: &Walk<'_>,
        previous_atomic: &mut bool,
    ) -> R<()> {
        match &step.kind {
            StepKind::Attribute { name, value } => {
                let name = lone_attribute_name(attribute_name(name, &self.cx, step.span)?);
                let value = self.parts(value)?;
                *previous_atomic = false;
                match b.leading_attribute(name, value)? {
                    Some((name, value)) => b
                        .attribute(name, &value, w.at)
                        .map_err(|e| placed(e, &self.cx, w.outer)),
                    None => Ok(()),
                }
            }
            StepKind::Text(content) => match self.joined(content)? {
                Some(text) => {
                    *previous_atomic = false;
                    b.leading_ends(w.copy, w.at)
                        .and_then(|()| b.text(&text, w.at))
                        .map_err(|e| placed(e, &self.cx, w.outer))
                }
                None => Ok(()),
            },
            _ => Ok(()),
        }
    }

    /// Adds the value of `step` item by item, as `Builder::items` adds
    /// the value of an operator.
    fn items(
        &mut self,
        step: &Step,
        b: &mut Builder<'_>,
        w: &Walk<'_>,
        previous_atomic: &mut bool,
    ) -> R<()> {
        self.push(step, &mut |run, item| {
            b.item(item, previous_atomic, w.copy, w.at)
                .map_err(|e| placed(e, &run.cx, w.outer))?;
            Ok(Flow::More)
        })
        .map(|_| ())
    }

    /// Adds the result of a call of declared function number `function`
    /// by building its body, as `Builder::call` walks it: the arguments
    /// in order, each computed before the body runs. A body that runs
    /// from its steps is built from them, its frame after the caller's.
    #[inline(never)]
    fn call_built(
        &mut self,
        function: usize,
        args: &[Step],
        span: Span,
        b: &mut Builder<'_>,
        w: &Walk<'_>,
        previous_atomic: &mut bool,
    ) -> R<()> {
        let q = Rc::clone(&self.cx.q);
        let Some(f) = q.functions.get(function) else {
            return Ok(());
        };
        let entered =
            body(f, &q.functions).filter(|body| args.len() == f.params.len() && body.runs());
        let Some(body) = entered else {
            let args = args
                .iter()
                .map(|a| self.argument(a))
                .collect::<R<Vec<_>>>()?;
            return b.call_given(
                function,
                args,
                &self.cx,
                w.outer,
                w.copy,
                (span, w.at),
                previous_atomic,
            );
        };
        let top = self.frame.len();
        let out = self.enter(f, body, args, top, span, |run, body| {
            run.build(&body.root, b, w, previous_atomic)
        });
        self.frame.truncate(top);
        out
    }

    /// Builds the element of the [`StepKind::Element`] `step` into the
    /// tree of `b`, as `Builder::element` builds an element constructor:
    /// as the root of the tree or the child its parent's constructor
    /// holds directly, or, with `apart`, in place of a copy of the
    /// element it makes on its own.
    fn element(&mut self, step: &Step, b: &mut Builder<'_>, apart: bool) -> R<()> {
        let StepKind::Element {
            name,
            namespaces,
            inherited,
            content,
            copy,
        } = &step.kind
        else {
            return Ok(());
        };
        let outside = b.element_opens(name, namespaces, inherited, &self.cx, apart, step.span)?;
        for c in content {
            self.content(c, b, *copy)?;
        }
        b.element_closes(outside, step.span)
    }

    /// Adds one operand of an element constructor's content, as
    /// [`Builder::content`] does. Part of [`Self::element`], so that an
    /// element in the content of another takes one frame of the stack
    /// and not two.
    #[inline(always)]
    fn content(&mut self, step: &Step, b: &mut Builder<'_>, copy: CopyNamespaces) -> R<()> {
        match &step.kind {
            StepKind::Empty => Ok(()),
            StepKind::Old { op, reads } => self.with_old(reads, |cx| b.content(op, cx, copy)),
            // Every constructor takes one count when it begins, also
            // one its parent's constructor holds directly.
            StepKind::Element { .. } => {
                urdr_xdm::Place::skip();
                self.element(step, b, false)
            }
            StepKind::Attribute { name, value } => {
                urdr_xdm::Place::skip();
                let name = attribute_name(name, &self.cx, step.span)?;
                let value = self.parts(value)?;
                b.attribute(name, &value, step.span)
            }
            StepKind::Text(content) => {
                urdr_xdm::Place::skip();
                match self.joined(content)? {
                    Some(text) => b.text(&text, step.span),
                    None => Ok(()),
                }
            }
            kind => {
                let mut previous_atomic = false;
                let outer = self.cx.scope.clone();
                let w = Walk {
                    outer: &outer,
                    copy,
                    at: step.span,
                };
                // Only where a copy keeps and inherits namespaces is a
                // node built in place the node its copy would be. The
                // bindings of namespace nodes are the same in every
                // mode.
                let bindings = matches!(kind, StepKind::Call { bindings: true, .. });
                if bindings || (copy.preserve && copy.inherit && kind.walked()) {
                    self.build(step, b, &w, &mut previous_atomic)
                } else {
                    self.items(step, b, &w, &mut previous_atomic)
                }
            }
        }
    }

    /// The value of `step`, atomized, as text with its items joined by
    /// spaces, as `construct::joined` gives the value of an operator;
    /// `None` for the empty sequence.
    fn joined(&mut self, step: &Step) -> R<Option<String>> {
        match &step.kind {
            StepKind::Old { op, reads } => {
                self.with_old(reads, |cx| crate::construct::joined(op, cx))
            }
            // A run of literal text.
            StepKind::Literal(v) => Ok(Some(atomic_string(v))),
            _ => {
                let span = step.span;
                let mut atoms = Vec::new();
                self.push(step, &mut |_, item| {
                    crate::eval::atomize(item, &mut atoms, span)?;
                    Ok(Flow::More)
                })?;
                Ok(joined_atoms(&atoms))
            }
        }
    }

    /// An attribute value: the parts put together, as `construct::parts`
    /// does.
    fn parts(&mut self, value: &[Step]) -> R<String> {
        let mut out = String::new();
        for p in value {
            if let Some(s) = self.joined(p)? {
                out.push_str(&s);
            }
        }
        Ok(out)
    }

    /// The node of the [`StepKind::Attribute`] or [`StepKind::Text`]
    /// `step` as a tree of its own, as [`crate::construct::construct`]
    /// makes it; a text constructor of no content gives no node.
    ///
    /// Never inlined, like [`Self::tree_alone`]: who hands the node on
    /// ([`Run::push`]) is still on the stack while everything that takes
    /// the node runs, and must not hold what building it needed.
    #[inline(never)]
    pub(crate) fn node_alone(&mut self, step: &Step) -> R<Option<Item>> {
        let span = step.span;
        let b = Builder::new(&self.cx, span)?;
        match &step.kind {
            StepKind::Attribute { name, value } => {
                let name = lone_attribute_name(attribute_name(name, &self.cx, span)?);
                let value = self.parts(value)?;
                b.attribute_alone(name, &value, span).map(Some)
            }
            StepKind::Text(content) => match self.joined(content)? {
                Some(text) => b.text_alone(&text, span).map(Some),
                None => Ok(None),
            },
            _ => Ok(None),
        }
    }

    /// The element of the [`StepKind::Element`] `step`, or the document
    /// of the [`StepKind::Document`] `step`, as a tree of its own, as
    /// [`crate::construct::construct`] makes it. The maps that rose out
    /// of its content are left in `risen`.
    ///
    /// Never inlined: who hands the node on ([`Run::push`]) is still on
    /// the stack while everything that takes the node runs, a function
    /// that calls itself among it. Inlined, building held 2 KB of every
    /// such level.
    #[inline(never)]
    pub(crate) fn tree_alone(&mut self, step: &Step, risen: &mut Vec<Item>) -> R<Item> {
        let span = step.span;
        let mut b = Builder::new(&self.cx, span)?;
        match &step.kind {
            StepKind::Document { content, copy } => {
                b.document_opens(span)?;
                self.content(content, &mut b, *copy)?;
                b.document_closes(span)?;
            }
            _ => self.element(step, &mut b, false)?,
        }
        b.finished(risen, span)
    }
}
