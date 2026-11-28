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
    ArithOp, Axis, Catch, Clause, Comparison, CopyNamespaces, ErrorTest, LocalVar, NamedCases,
    NodeName, NodeTest, Occurrence, Op, OpKind, SeqType, Span, StaticScope, TypeCase, UserFunction,
    VarName, VarSource,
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
        // context, with its own default collation.
        while let StepKind::Scope { body, .. } | StepKind::Collation { body, .. } = &step.kind {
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

/// What a `for` loop computes for one item: the part of
/// [`StepKind::For`] that a turn of the loop needs. It is held by a
/// count of its own, so that a thread that helps with the loop
/// ([`crate::division`]) holds it for as long as it runs the loop's
/// turns, whatever becomes of the steps around it.
pub(crate) struct Turn {
    /// The variable.
    pub(crate) var: LocalVar,
    /// The declared type of one item.
    pub(crate) item_ty: Option<SeqType>,
    /// What follows the clause.
    pub(crate) body: Step,
    /// The places of the call's frame the body reads that are filled
    /// before the loop begins, in order: all a thread that runs turns
    /// of the loop apart needs of the call's variables
    /// ([`crate::division`]). The other places it reads are filled
    /// inside the turn.
    pub(crate) reads: Box<[usize]>,
}

/// A predicate of an axis step or of a filter, told apart as
/// [`crate::eval::filter`] tells them apart each time it starts.
pub(crate) struct Predicate {
    /// How it keeps or drops an item.
    pub(crate) test: Test,
    /// Where it is written in the query.
    pub(crate) span: Span,
}

impl Predicate {
    /// Whether the predicate reads the context size: the items it is
    /// asked of are collected before the first is tested.
    pub(crate) fn sized(&self) -> bool {
        matches!(
            self.test,
            Test::Truth { sized: true, .. } | Test::Value { sized: true, .. }
        )
    }
}

/// How a predicate keeps or drops an item.
pub(crate) enum Test {
    /// `[k]` with an integer literal: the item at that position, after
    /// which no more is asked for. `[0]` asks for nothing.
    At(usize),
    /// `[position() le n]`: the first `n` items, after which no more is
    /// asked for.
    First(usize),
    /// A predicate that is never a number
    /// ([`crate::eval::never_a_number`]): its effective boolean value
    /// decides.
    Truth {
        /// The predicate.
        step: Step,
        /// Whether it reads the context size.
        sized: bool,
    },
    /// Any other predicate: one number is compared with the position,
    /// anything else decides by its effective boolean value.
    Value {
        /// The predicate.
        step: Step,
        /// Whether it reads the context size.
        sized: bool,
    },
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

/// One case of a `typeswitch`, or its default.
pub(crate) struct Case {
    /// The types; the case matches if any does. The default has none.
    pub(crate) types: Vec<SeqType>,
    /// The place of the case variable.
    pub(crate) place: Option<usize>,
    /// The result.
    pub(crate) body: Step,
}

/// One `catch` clause.
pub(crate) struct Handler {
    /// The error names it catches.
    pub(crate) tests: Vec<ErrorTest>,
    /// The places of `$err:code` and the other variables, in the order
    /// of [`Catch::vars`].
    pub(crate) places: Vec<usize>,
    /// The handler.
    pub(crate) body: Step,
}

/// One variable of a quantified expression.
pub(crate) struct Ranging {
    /// The variable's place in the frame.
    pub(crate) place: usize,
    /// The variable.
    pub(crate) var: LocalVar,
    /// The declared type.
    pub(crate) ty: Option<SeqType>,
    /// The sequence it ranges over.
    pub(crate) input: Step,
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
    /// A global variable or an external one: its value is computed the
    /// first time it is asked for and kept with the run.
    Global {
        /// The variable.
        name: VarName,
        /// Where its value comes from.
        source: VarSource,
    },
    /// `input/step`, where no index of the step's nodes may answer
    /// ([`crate::keyed::may_answer`]).
    Path {
        /// The nodes to start from.
        input: Box<Step>,
        /// The step run for each of them.
        step: Box<Step>,
        /// Whether the step reads the context size: the input is
        /// collected first.
        sized: bool,
        /// Whether the nodes come in document order without duplicates
        /// as the step gives them ([`crate::eval::streams`]).
        streams: bool,
        /// Whether the path is the left side of another.
        left: bool,
    },
    /// One axis step from the context node, such as `@id`, `..` and
    /// `ancestor::div[@type][1]`.
    Axis {
        /// The axis.
        axis: Axis,
        /// The node test.
        test: NodeTest,
        /// The predicates, in order.
        predicates: Vec<Predicate>,
    },
    /// `input[p1][p2]`, where neither a position taken directly from a
    /// variable nor an index of the values compared may answer
    /// ([`crate::eval::filters_plainly`]).
    Filter {
        /// The items to filter.
        input: Box<Step>,
        /// The predicates, in order.
        predicates: Vec<Predicate>,
    },
    /// `$v[k]` with an integer literal `k`: the item at that position of
    /// a local variable.
    PlaceAt {
        /// The place of the variable.
        place: usize,
        /// The position, from 1; 0 selects nothing.
        at: usize,
    },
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
        /// The declared type.
        ty: Option<SeqType>,
        /// `allowing empty`.
        allowing_empty: bool,
        /// The sequence.
        input: Box<Step>,
        /// The variable and what follows.
        turn: Arc<Turn>,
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
        /// `urdr:in-scope-namespaces` of one argument, whose bindings
        /// go straight to an open element, without a namespace node for
        /// each ([`crate::building`]).
        bindings: bool,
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
    /// A document constructor that copies no base URI.
    Document {
        /// The content.
        content: Box<Step>,
        /// The `copy-namespaces` mode for copied nodes.
        copy: CopyNamespaces,
    },
    /// `map { key: value, … }`: the entries.
    Map(Vec<(Step, Step)>),
    /// `some $v in input satisfies cond`, or `every`.
    Quantified {
        /// `true` for `every`.
        every: bool,
        /// The variables, in order.
        bindings: Vec<Ranging>,
        /// The condition.
        satisfies: Box<Step>,
    },
    /// `typeswitch (operand) case … default …`.
    Typeswitch {
        /// The value the cases are tried on.
        operand: Box<Step>,
        /// The cases, in order.
        cases: Vec<Case>,
        /// The table of the cases that each match one element of one
        /// name ([`NamedCases`]).
        named: Option<Arc<NamedCases>>,
        /// The default.
        default: Box<Case>,
    },
    /// `try { body } catch …`.
    TryCatch {
        /// The body, which runs whole before any of its items is handed
        /// on.
        body: Box<Step>,
        /// The clauses, in order.
        catches: Vec<Handler>,
    },
    /// The code of a library module: `body` in the static context
    /// `scope`. An error that leaves it is marked with the module.
    Scope {
        /// The static context.
        scope: Arc<StaticScope>,
        /// The code.
        body: Box<Step>,
    },
    /// `body` with another default collation; `None` is the codepoint
    /// collation.
    Collation {
        /// The collation URI.
        uri: Option<Arc<str>>,
        /// The expression.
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
                | StepKind::Global { .. }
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
                | StepKind::Map(_)
                | StepKind::Quantified { .. }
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
                | StepKind::Typeswitch { .. }
                | StepKind::Scope { .. }
                | StepKind::Collation { .. }
                | StepKind::UserCall { .. }
                | StepKind::Call { lead: true, .. }
        ) || matches!(self, StepKind::Document { copy, .. } if copy.preserve && copy.inherit)
    }
}

/// Whether the path `input/step` has a step of its own: neither it nor a
/// path it starts from is one an index of nodes may answer.
fn has_path_steps(input: &Op, step: &Op) -> bool {
    !crate::keyed::may_answer(step)
        && match &input.kind {
            OpKind::Path {
                input: first,
                step: second,
            } => has_path_steps(first, second),
            _ => true,
        }
}

/// Prepares the body `body` of a query whose functions are `functions`:
/// a body without parameters. `None` where its outermost operator has no
/// step, so that the body is not run from steps ([`Body::runs`]); that
/// operator, which is the whole body, is then not copied.
pub(crate) fn prepare_main(body: &Op, functions: &[UserFunction]) -> Option<Body> {
    let mut places = Places {
        scope: Vec::new(),
        count: 0,
        functions,
        outermost: Some(body),
        unstepped: false,
        read: std::cell::RefCell::default(),
    };
    let root = places.step(body);
    let body = Body {
        places: places.count,
        root,
    };
    (!places.unstepped && body.runs()).then_some(body)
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
        outermost: None,
        unstepped: false,
        read: std::cell::RefCell::default(),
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
    /// The outermost operator of the body of a query
    /// ([`prepare_main`]).
    outermost: Option<&'f Op>,
    /// [`Self::outermost`] has no step.
    unstepped: bool,
    /// Every place a step prepared so far reads, in the order the steps
    /// were prepared: what was added while the body of a loop was
    /// prepared is what its turns read ([`Turn::reads`]).
    read: std::cell::RefCell<Vec<usize>>,
}

impl Places<'_> {
    /// The place of the variable numbered `id`.
    fn place(&self, id: u32) -> Option<usize> {
        let place = self
            .scope
            .iter()
            .rev()
            .find_map(|(v, place)| (*v == id).then_some(*place))?;
        self.read.borrow_mut().push(place);
        Some(place)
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
    fn old(&mut self, op: &Op) -> StepKind {
        // The body of a query whose outermost operator has no step is
        // not run from steps: nothing would read the copy.
        if self
            .outermost
            .is_some_and(|outermost| std::ptr::eq(outermost, op))
        {
            self.unstepped = true;
            return StepKind::Empty;
        }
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
            OpKind::Variable { name, source } => StepKind::Global {
                name: name.clone(),
                source: source.clone(),
            },
            OpKind::AxisStep {
                axis,
                test,
                predicates,
            } => StepKind::Axis {
                axis: *axis,
                test: test.clone(),
                predicates: predicates.iter().map(|p| self.predicate(p)).collect(),
            },
            OpKind::Filter { input, predicate } => return self.filter(op, input, predicate),
            OpKind::Path { input, step } if has_path_steps(input, step) => {
                return self.path(op, input, step, false);
            }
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
            OpKind::DocumentConstructor {
                content,
                copy,
                copy_base: None,
            } => StepKind::Document {
                content: self.boxed(content),
                copy: *copy,
            },
            OpKind::MapConstructor(entries) => StepKind::Map(
                entries
                    .iter()
                    .map(|(k, v)| (self.step(k), self.step(v)))
                    .collect(),
            ),
            OpKind::Quantified {
                every,
                bindings,
                satisfies,
            } => {
                let outer = self.scope.len();
                let bindings = bindings
                    .iter()
                    .map(|(var, ty, input)| {
                        // A sequence is computed before its variable is
                        // in scope.
                        let input = self.step(input);
                        Ranging {
                            place: self.bind(var),
                            var: var.clone(),
                            ty: ty.clone(),
                            input,
                        }
                    })
                    .collect();
                let satisfies = self.boxed(satisfies);
                self.scope.truncate(outer);
                StepKind::Quantified {
                    every: *every,
                    bindings,
                    satisfies,
                }
            }
            OpKind::Typeswitch {
                operand,
                cases,
                named,
                default_var,
                default,
            } => StepKind::Typeswitch {
                operand: self.boxed(operand),
                cases: cases.iter().map(|c| self.case(c)).collect(),
                named: named.clone(),
                default: Box::new(self.case_of(&[], default_var.as_ref(), default)),
            },
            OpKind::TryCatch { body, catches } => StepKind::TryCatch {
                body: self.boxed(body),
                catches: catches.iter().map(|c| self.handler(c)).collect(),
            },
            OpKind::Scope { scope, body } => StepKind::Scope {
                scope: Arc::clone(scope),
                body: self.boxed(body),
            },
            OpKind::Collation { uri, body } => StepKind::Collation {
                uri: uri.clone(),
                body: self.boxed(body),
            },
            _ => self.old(op),
        };
        Step {
            kind,
            span: op.span,
        }
    }

    /// The predicate `p` of an axis step or a filter.
    fn predicate(&mut self, p: &Op) -> Predicate {
        let test = if let Some(k) = crate::eval::literal_position(p) {
            Test::At(k)
        } else if let Some(n) = urdr_xq_plan::position_limit(p) {
            Test::First(n)
        } else {
            let (step, sized) = (self.step(p), crate::eval::reads_size(p));
            if crate::eval::never_a_number(p) {
                Test::Truth { step, sized }
            } else {
                Test::Value { step, sized }
            }
        };
        Predicate { test, span: p.span }
    }

    /// The filter `input[predicate]` at `op`. Filters of a filter are
    /// one step with all their predicates, so that each is begun in the
    /// order the old way begins them.
    fn filter(&mut self, op: &Op, input: &Op, predicate: &Op) -> Step {
        let kind = if let OpKind::LocalVariable(v) = &input.kind
            && let Some(place) = self.place(v.id)
            && let Some(at) = crate::eval::literal_position(predicate)
        {
            StepKind::PlaceAt { place, at }
        } else if crate::eval::filters_plainly(input, predicate) {
            let mut written = vec![predicate];
            let mut from = input;
            while let OpKind::Filter { input, predicate } = &from.kind
                && crate::eval::filters_plainly(input, predicate)
            {
                written.push(predicate);
                from = input;
            }
            StepKind::Filter {
                input: self.boxed(from),
                predicates: written.iter().rev().map(|p| self.predicate(p)).collect(),
            }
        } else {
            self.old(op)
        };
        Step {
            kind,
            span: op.span,
        }
    }

    /// The path `input/step` at `op`; `left` when it is the left side of
    /// another path, which then asks for it here as [`crate::eval`] does.
    fn path(&mut self, op: &Op, input: &Op, step: &Op, left: bool) -> Step {
        let from = match &input.kind {
            OpKind::Path {
                input: first,
                step: second,
            } => self.path(input, first, second, true),
            _ => self.step(input),
        };
        Step {
            kind: StepKind::Path {
                input: Box::new(from),
                step: self.boxed(step),
                sized: crate::eval::reads_size(step),
                streams: crate::eval::streams(input, step),
                left,
            },
            span: op.span,
        }
    }

    /// A case of a `typeswitch`.
    fn case(&mut self, case: &TypeCase) -> Case {
        self.case_of(&case.types, case.var.as_ref(), &case.ret)
    }

    /// A case of a `typeswitch` or its default: the variable is in scope
    /// in the result only.
    fn case_of(&mut self, types: &[SeqType], var: Option<&LocalVar>, ret: &Op) -> Case {
        let outer = self.scope.len();
        let place = var.map(|v| self.bind(v));
        let body = self.step(ret);
        self.scope.truncate(outer);
        Case {
            types: types.to_vec(),
            place,
            body,
        }
    }

    /// A `catch` clause: its variables are in scope in the handler only.
    fn handler(&mut self, catch: &Catch) -> Handler {
        let outer = self.scope.len();
        let places = catch.vars.iter().map(|v| self.bind(v)).collect();
        let body = self.step(&catch.body);
        self.scope.truncate(outer);
        Handler {
            tests: catch.tests.clone(),
            places,
            body,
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
                    bindings: args.len() == 1 && crate::construct::is_in_scope_namespaces(function),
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
                let before = self.read.borrow().len();
                let body = self.clauses(rest, ret);
                // The places bound from here on are filled in the turn
                // that reads them; a turn needs the earlier ones.
                let mut reads: Vec<usize> = self.read.borrow()[before..]
                    .iter()
                    .copied()
                    .filter(|read| *read < place)
                    .collect();
                reads.sort_unstable();
                reads.dedup();
                Step {
                    span: input.span,
                    kind: StepKind::For {
                        place,
                        position,
                        ty: ty.clone(),
                        allowing_empty: *allowing_empty,
                        input,
                        turn: Arc::new(Turn {
                            var: var.clone(),
                            item_ty: ty.as_ref().map(|t| SeqType {
                                item: t.item.clone(),
                                occurrence: Occurrence::One,
                            }),
                            body,
                            reads: reads.into(),
                        }),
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
