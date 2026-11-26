//! Function bodies prepared for [`crate::prepared`] (performance review
//! of 25 Nov 2026, finding Q4, stage 6).
//!
//! The evaluator decided at every operator, on every visit, how to run
//! it, and found a variable by its number in a chain of bindings with
//! one allocation for each. A prepared body is made once for a function,
//! the first time it is called, and kept with the plan
//! ([`urdr_xq_plan::Kept`]), so every run of the plan shares it. Every
//! operator the evaluator runs from it is a [`Step`] that knows its
//! operands and what was decided about it, and every local variable has
//! a numbered place in the frame of a call.
//!
//! The work is staged. An operator that has no step of its own yet is
//! kept as it was ([`StepKind::Old`]), with the list of the variables it
//! reads, and runs the way every operator ran before. So a body is
//! prepared whatever it holds, and each operator moves over on its own.

use std::sync::Arc;
use urdr_xdm::AtomicValue;
use urdr_xq_functions::BuiltinFunction;

use urdr_xq_plan::{
    ArithOp, Clause, Comparison, CopyNamespaces, LocalVar, NodeName, Occurrence, Op, OpKind,
    SeqType, Span, StaticScope, UserFunction,
};

use crate::functions::ArgumentRule;

/// A function body, prepared.
pub(crate) struct Body {
    /// How many places the frame of a call has. The parameters have the
    /// first ones, in order.
    pub(crate) places: usize,
    /// The body.
    pub(crate) root: Step,
}

impl Body {
    /// Whether the body is run from its steps: its outermost operator
    /// has one.
    pub(crate) fn runs(&self) -> bool {
        let mut step = &self.root;
        // The code of a library module is its body in its own static
        // context.
        while let StepKind::Scope { body, .. } = &step.kind {
            step = body;
        }
        !matches!(step.kind, StepKind::Old { .. })
    }
}

/// One prepared operator with the source span it came from.
pub(crate) struct Step {
    /// What the step does.
    pub(crate) kind: StepKind,
    /// Where it is written in the query, for error messages.
    pub(crate) span: Span,
}

/// What `fn:exists`, `fn:empty` and `fn:count` say of a variable.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// `fn:exists`.
    Exists,
    /// `fn:empty`.
    Empty,
    /// `fn:count`.
    Count,
}

/// What a [`Step`] does. Each kind but [`StepKind::Old`] is the operator
/// of the same name in [`OpKind`], or the call of the function named,
/// with its operands prepared.
pub(crate) enum StepKind {
    /// An operator with no step of its own yet: run as it was before,
    /// with the variables it reads bound for it.
    Old {
        /// The operator.
        op: Op,
        /// The variables of the body the operator reads: the number of
        /// each and its place.
        reads: Box<[(u32, usize)]>,
    },
    /// `()`.
    Empty,
    /// A literal.
    Literal(AtomicValue),
    /// A local variable: its place in the frame.
    Place(usize),
    /// `.`.
    ContextItem,
    /// `e1, e2`.
    Sequence(Vec<Step>),
    /// `if (cond) then then else otherwise`, and a `where` clause, whose
    /// other branch is empty.
    If {
        /// The condition, by its effective boolean value.
        cond: Box<Step>,
        /// The `then` branch.
        then: Box<Step>,
        /// The `else` branch.
        otherwise: Box<Step>,
    },
    /// `lhs and rhs`.
    And(Box<Step>, Box<Step>),
    /// `lhs or rhs`.
    Or(Box<Step>, Box<Step>),
    /// `fn:boolean(input)`, or `fn:not(input)` with `negate`.
    Truth {
        /// The argument.
        input: Box<Step>,
        /// `fn:not`.
        negate: bool,
    },
    /// `fn:exists`, `fn:empty` or `fn:count` of a local variable.
    Holds {
        /// The function.
        what: Holds,
        /// The variable's place.
        place: usize,
    },
    /// `let $var := value` and what follows it in its FLWOR expression:
    /// the next clause, or the `return` expression.
    Let {
        /// The variable's place in the frame.
        place: usize,
        /// The variable.
        var: LocalVar,
        /// The declared type.
        ty: Option<SeqType>,
        /// The value.
        value: Box<Step>,
        /// What follows.
        body: Box<Step>,
    },
    /// `for $var at $position in input` and what follows it in its FLWOR
    /// expression.
    For {
        /// The variable's place in the frame.
        place: usize,
        /// The place of the position variable.
        position: Option<usize>,
        /// The variable.
        var: LocalVar,
        /// The declared type.
        ty: Option<SeqType>,
        /// The declared type of one item.
        item_ty: Option<SeqType>,
        /// `allowing empty`.
        allowing_empty: bool,
        /// The sequence.
        input: Box<Step>,
        /// What follows.
        body: Box<Step>,
    },
    /// `lhs op rhs` on numbers, dates and durations.
    Arithmetic {
        /// The operator.
        op: ArithOp,
        /// Left operand.
        lhs: Box<Step>,
        /// Right operand.
        rhs: Box<Step>,
    },
    /// Unary `-` (`negate`) or `+`.
    Unary {
        /// `true` for minus.
        negate: bool,
        /// The operand.
        operand: Box<Step>,
    },
    /// A general comparison.
    General {
        /// The comparison.
        op: Comparison,
        /// Left operand.
        lhs: Box<Step>,
        /// Right operand.
        rhs: Box<Step>,
    },
    /// A value comparison.
    Value {
        /// The comparison.
        op: Comparison,
        /// Left operand.
        lhs: Box<Step>,
        /// Right operand.
        rhs: Box<Step>,
    },
    /// `input instance of ty`.
    InstanceOf {
        /// The operand.
        input: Box<Step>,
        /// The type.
        ty: SeqType,
    },
    /// A call of a built-in function that the function library answers
    /// from its arguments whole ([`crate::functions::library_shape`]).
    Call {
        /// The function.
        function: &'static BuiltinFunction,
        /// The arguments.
        args: Vec<Step>,
        /// What to do with each argument before the call.
        rules: Option<&'static [ArgumentRule]>,
        /// Whether the function's type allows one item at most.
        single: bool,
        /// `urdr:attributes-first` of one argument, which is built
        /// straight into an open element under the rules the function
        /// stands for ([`crate::building`]).
        lead: bool,
    },
    /// A call of a declared function.
    UserCall {
        /// Index into the program's functions.
        function: usize,
        /// The arguments.
        args: Vec<Step>,
        /// Whether the function gives one item at most whatever it is
        /// called with ([`crate::eval::gives_at_most_one`]).
        single: bool,
        /// Whether its body may be built straight into an open node
        /// ([`crate::construct::may_walk_into`]).
        walks: bool,
    },
    /// `input ! mapping`.
    SimpleMap {
        /// The items to map.
        input: Box<Step>,
        /// The expression evaluated for each.
        mapping: Box<Step>,
        /// Whether `mapping` may read the context size, so that the
        /// input is collected first.
        sized: bool,
    },
    /// An element constructor whose name is written in the query and
    /// that copies no base URI.
    Element {
        /// The name.
        name: NodeName,
        /// The namespace declaration attributes of a direct constructor.
        namespaces: Vec<(Arc<str>, Arc<str>)>,
        /// Those of the direct constructors that enclose this one.
        inherited: Arc<[(Arc<str>, Arc<str>)]>,
        /// The content, one step for each enclosed expression or run of
        /// literal text.
        content: Vec<Step>,
        /// The `copy-namespaces` mode for copied nodes.
        copy: CopyNamespaces,
    },
    /// An attribute constructor whose name is written in the query.
    Attribute {
        /// The name.
        name: NodeName,
        /// The parts of the value, which are atomized, joined with
        /// spaces each and put together.
        value: Vec<Step>,
    },
    /// A text node constructor: its content.
    Text(Box<Step>),
    /// The code of a library module: `body` in the static context
    /// `scope`. An error that leaves it is marked with the module.
    Scope {
        /// The static context.
        scope: Arc<StaticScope>,
        /// The code.
        body: Box<Step>,
    },
}

impl StepKind {
    /// Whether the step's value is computed at once, without a stream:
    /// what [`crate::prepared`] calls a value at hand.
    pub(crate) fn at_hand(&self) -> bool {
        matches!(
            self,
            StepKind::Empty
                | StepKind::Literal(_)
                | StepKind::Place(_)
                | StepKind::ContextItem
                | StepKind::And(..)
                | StepKind::Or(..)
                | StepKind::Truth { .. }
                | StepKind::Holds { .. }
                | StepKind::Arithmetic { .. }
                | StepKind::Unary { .. }
                | StepKind::General { .. }
                | StepKind::Value { .. }
                | StepKind::InstanceOf { .. }
                | StepKind::Call { .. }
                | StepKind::UserCall { .. }
        )
    }

    /// Whether [`crate::building`] goes through the step to the steps
    /// below it, as [`crate::construct::walked`] says of the operator
    /// the step was made from.
    pub(crate) fn walked(&self) -> bool {
        matches!(
            self,
            StepKind::Sequence(_)
                | StepKind::If { .. }
                | StepKind::Let { .. }
                | StepKind::For { .. }
                | StepKind::SimpleMap { .. }
                | StepKind::Scope { .. }
                | StepKind::UserCall { .. }
                | StepKind::Call { lead: true, .. }
        )
    }
}

/// Prepares the body `body` of `f`, a function of `functions`.
pub(crate) fn prepare(f: &UserFunction, body: &Op, functions: &[UserFunction]) -> Body {
    let mut places = Places {
        scope: f
            .params
            .iter()
            .enumerate()
            .map(|(place, p)| (p.var.id, place))
            .collect(),
        count: f.params.len(),
        functions,
    };
    let root = places.step(body);
    Body {
        places: places.count,
        root,
    }
}

/// The variables in scope where a step is prepared, innermost last, each
/// with its place. Every variable of a body has a place of its own: the
/// items of a sequence are handed on one at a time, so the variables of
/// the expression that makes them are still read while those of the
/// expression that takes them are bound.
struct Places<'f> {
    scope: Vec<(u32, usize)>,
    count: usize,
    functions: &'f [UserFunction],
}

impl Places<'_> {
    /// The place of the variable numbered `id`.
    fn place(&self, id: u32) -> Option<usize> {
        self.scope
            .iter()
            .rev()
            .find_map(|(v, place)| (*v == id).then_some(*place))
    }

    /// Brings `var` into scope, in a new place.
    fn bind(&mut self, var: &LocalVar) -> usize {
        let place = self.count;
        self.count += 1;
        self.scope.push((var.id, place));
        place
    }

    fn boxed(&mut self, op: &Op) -> Box<Step> {
        Box::new(self.step(op))
    }

    /// `op` as an operator run the old way.
    fn old(&self, op: &Op) -> StepKind {
        let seen = std::cell::RefCell::new(Vec::new());
        urdr_xq_plan::any_operator(op, &|o| {
            if let OpKind::LocalVariable(v) = &o.kind {
                seen.borrow_mut().push(v.id);
            }
            false
        });
        // In the order of the scope, outermost first, as the old way
        // bound them.
        let seen = seen.into_inner();
        let mut reads: Vec<(u32, usize)> = Vec::new();
        for (id, _) in &self.scope {
            if seen.contains(id)
                && !reads.iter().any(|(r, _)| r == id)
                && let Some(place) = self.place(*id)
            {
                reads.push((*id, place));
            }
        }
        StepKind::Old {
            op: op.clone(),
            reads: reads.into(),
        }
    }

    #[allow(clippy::too_many_lines)] // One arm per operator.
    fn step(&mut self, op: &Op) -> Step {
        let kind = match &op.kind {
            OpKind::Empty => StepKind::Empty,
            OpKind::Literal(v) => StepKind::Literal(v.clone()),
            OpKind::LocalVariable(v) => match self.place(v.id) {
                Some(place) => StepKind::Place(place),
                // Not a variable of this body: the evaluator reports it.
                None => self.old(op),
            },
            OpKind::ContextItem => StepKind::ContextItem,
            OpKind::Sequence(ops) => StepKind::Sequence(ops.iter().map(|o| self.step(o)).collect()),
            OpKind::If {
                cond,
                then,
                otherwise,
            } => StepKind::If {
                cond: self.boxed(cond),
                then: self.boxed(then),
                otherwise: self.boxed(otherwise),
            },
            OpKind::And(a, b) => StepKind::And(self.boxed(a), self.boxed(b)),
            OpKind::Or(a, b) => StepKind::Or(self.boxed(a), self.boxed(b)),
            OpKind::Flwor { clauses, ret }
                if clauses.iter().all(|c| {
                    matches!(
                        c,
                        Clause::Let { .. } | Clause::For { score: None, .. } | Clause::Where(_)
                    )
                }) =>
            {
                let outer = self.scope.len();
                let mut step = self.clauses(clauses, ret);
                self.scope.truncate(outer);
                // Its value counts against the memory limit where the
                // whole expression is written.
                step.span = op.span;
                return step;
            }
            OpKind::Arithmetic { op: o, lhs, rhs } => StepKind::Arithmetic {
                op: *o,
                lhs: self.boxed(lhs),
                rhs: self.boxed(rhs),
            },
            OpKind::Unary { negate, operand } => StepKind::Unary {
                negate: *negate,
                operand: self.boxed(operand),
            },
            // A range on either side is compared by its bounds, which
            // the old way does.
            OpKind::GeneralComparison { op: c, lhs, rhs }
                if !crate::eval::may_be_known_range(lhs)
                    && !crate::eval::may_be_known_range(rhs) =>
            {
                StepKind::General {
                    op: *c,
                    lhs: self.boxed(lhs),
                    rhs: self.boxed(rhs),
                }
            }
            OpKind::ValueComparison { op: c, lhs, rhs } => StepKind::Value {
                op: *c,
                lhs: self.boxed(lhs),
                rhs: self.boxed(rhs),
            },
            OpKind::InstanceOf { input, ty } => StepKind::InstanceOf {
                input: self.boxed(input),
                ty: ty.clone(),
            },
            OpKind::Call { function, args } => return self.call(op, function, args),
            OpKind::UserCall { function, args } => StepKind::UserCall {
                function: *function,
                args: args.iter().map(|a| self.step(a)).collect(),
                single: self
                    .functions
                    .get(*function)
                    .is_some_and(crate::eval::gives_at_most_one),
                walks: self
                    .functions
                    .get(*function)
                    .is_some_and(crate::construct::may_walk_into),
            },
            OpKind::SimpleMap { input, mapping } => StepKind::SimpleMap {
                input: self.boxed(input),
                mapping: self.boxed(mapping),
                sized: crate::eval::reads_size(mapping),
            },
            OpKind::ElementConstructor {
                name: name @ NodeName::Static(_),
                namespaces,
                inherited,
                content,
                copy,
                copy_base: None,
            } => StepKind::Element {
                name: name.clone(),
                namespaces: namespaces.clone(),
                inherited: Arc::clone(inherited),
                content: content.iter().map(|c| self.step(c)).collect(),
                copy: *copy,
            },
            OpKind::AttributeConstructor {
                name: name @ NodeName::Static(_),
                value,
            } => StepKind::Attribute {
                name: name.clone(),
                value: value.iter().map(|v| self.step(v)).collect(),
            },
            OpKind::TextConstructor(content) => StepKind::Text(self.boxed(content)),
            OpKind::Scope { scope, body } => StepKind::Scope {
                scope: Arc::clone(scope),
                body: self.boxed(body),
            },
            _ => self.old(op),
        };
        Step {
            kind,
            span: op.span,
        }
    }

    /// A call of a built-in function.
    fn call(&mut self, op: &Op, function: &'static BuiltinFunction, args: &[Op]) -> Step {
        let fn_namespace = function.namespace == urdr_xq_functions::Namespace::Fn;
        let kind = match (function.local, args) {
            ("not" | "boolean", [input]) if fn_namespace => StepKind::Truth {
                input: self.boxed(input),
                negate: function.local == "not",
            },
            (
                "exists" | "empty" | "count",
                [
                    Op {
                        kind: OpKind::LocalVariable(v),
                        ..
                    },
                ],
            ) if fn_namespace && self.place(v.id).is_some() => StepKind::Holds {
                what: match function.local {
                    "exists" => Holds::Exists,
                    "empty" => Holds::Empty,
                    _ => Holds::Count,
                },
                place: self.place(v.id).unwrap_or_default(),
            },
            _ => match crate::functions::library_shape(function, args.len()) {
                Some((rules, single)) => StepKind::Call {
                    function,
                    args: args.iter().map(|a| self.step(a)).collect(),
                    rules,
                    single,
                    lead: args.len() == 1 && crate::construct::is_attributes_first(function),
                },
                None => self.old(op),
            },
        };
        Step {
            kind,
            span: op.span,
        }
    }

    /// The clauses `clauses` of a FLWOR expression and its `return`
    /// expression `ret`. The variables stay in scope: the caller takes
    /// them out.
    fn clauses(&mut self, clauses: &[Clause], ret: &Op) -> Step {
        let Some((first, rest)) = clauses.split_first() else {
            return self.step(ret);
        };
        match first {
            Clause::Let { var, ty, value } => {
                // The value is computed before the variable is in scope.
                let value = self.boxed(value);
                let place = self.bind(var);
                let body = Box::new(self.clauses(rest, ret));
                Step {
                    span: value.span,
                    kind: StepKind::Let {
                        place,
                        var: var.clone(),
                        ty: ty.clone(),
                        value,
                        body,
                    },
                }
            }
            Clause::For {
                var,
                position,
                allowing_empty,
                ty,
                input,
                ..
            } => {
                let input = self.boxed(input);
                let place = self.bind(var);
                let position = position.as_ref().map(|p| self.bind(p));
                let body = Box::new(self.clauses(rest, ret));
                Step {
                    span: input.span,
                    kind: StepKind::For {
                        place,
                        position,
                        var: var.clone(),
                        item_ty: ty.as_ref().map(|t| SeqType {
                            item: t.item.clone(),
                            occurrence: Occurrence::One,
                        }),
                        ty: ty.clone(),
                        allowing_empty: *allowing_empty,
                        input,
                        body,
                    },
                }
            }
            Clause::Where(cond) => {
                let cond = self.boxed(cond);
                let span = cond.span;
                let then = Box::new(self.clauses(rest, ret));
                Step {
                    span,
                    kind: StepKind::If {
                        cond,
                        then,
                        otherwise: Box::new(Step {
                            kind: StepKind::Empty,
                            span,
                        }),
                    },
                }
            }
            // The caller prepares no other clause.
            _ => self.step(ret),
        }
    }
}
