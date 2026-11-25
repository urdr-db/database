//! Predicates a filter can answer from a hash index of its input.
//!
//! A query that looks up the same sequence again and again, once for each
//! value of an outer loop,
//!
//! ```xquery
//! declare variable $tracks := //track;
//! for $a in distinct-values($tracks/artist)
//! return count($tracks[artist = $a])
//! ```
//!
//! compares every track with every artist: the work grows with the
//! product of the two. The predicate `artist = $a` has two sides of
//! different kinds. `artist` depends on the track being tested (the
//! focus) and on nothing else that changes, so it gives each track the
//! same values however often the filter runs; `$a` changes from one
//! evaluation of the filter to the next, but is the same for every track
//! within one. The evaluator can then compute the first side once per
//! track, keep the tracks in a hash table by those values, and answer
//! each later lookup by probing the table with the second side.
//!
//! [`keyed_predicate`] recognises such predicates; the evaluator decides
//! at run time whether an index pays off (`urdr-xq-exec`, module
//! `keyed`).
//!
//! The sequence looked up need not sit in a variable. In
//!
//! ```xquery
//! for $p in $d/p return $d/q[@n = $p/@n]
//! ```
//!
//! the path `$d/q` gives the same nodes on every turn of the loop,
//! because nothing it reads changes there. [`repeatable`] recognises
//! such inputs and lists what they read (the focus, local variables), so
//! that the evaluator can keep the nodes, and an index of them, for as
//! long as those stay the same.

use urdr_xq_functions::Namespace;

use crate::visit::{children, map_children};
use crate::{Clause, Comparison, Op, OpKind, UserFunction};

/// The two sides of a predicate `key = probe` (or `probe = key`) that a
/// filter can answer from an index of its input by `key`.
#[derive(Debug, Clone, Copy)]
pub struct KeyedPredicate<'a> {
    /// The side evaluated against each item of the filter's input: it
    /// reads the focus, and otherwise only global variables, literals
    /// and functions without side effects, so it gives an item the same
    /// values every time.
    pub key: &'a Op,
    /// The other side, which does not read the focus: one evaluation
    /// serves every item of one filtering.
    pub probe: &'a Op,
    /// The key reads the context position or size (`fn:position`,
    /// `fn:last`), so it depends on where the item stands in the
    /// filter's input and not on the item alone. In a step's predicate
    /// those count within the nodes of one context node, which an index
    /// of the whole step does not know.
    pub positional: bool,
}

/// What a walk found out about an expression.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Facts {
    /// It reads the focus it is evaluated with.
    focus: bool,
    /// It reads the context position or size of that focus.
    position: bool,
    /// It may make new nodes, whose identity differs on every
    /// evaluation.
    constructs: bool,
    /// It reads a host's index scan.
    scans: bool,
    /// It refers to a local variable (one bound by a FLWOR clause, a
    /// quantifier, a function parameter, ...).
    locals: bool,
    /// It may give different results for the same focus and variables,
    /// or have an effect beyond its value (`fn:trace`, updates,
    /// function items whose body cannot be seen here, ...).
    impure: bool,
}

impl Facts {
    fn join(self, other: Facts) -> Facts {
        Facts {
            focus: self.focus || other.focus,
            position: self.position || other.position,
            constructs: self.constructs || other.constructs,
            scans: self.scans || other.scans,
            locals: self.locals || other.locals,
            impure: self.impure || other.impure,
        }
    }

    const NONE: Facts = Facts {
        focus: false,
        position: false,
        constructs: false,
        scans: false,
        locals: false,
        impure: false,
    };

    const IMPURE: Facts = Facts {
        impure: true,
        ..Facts::NONE
    };

    const FOCUS: Facts = Facts {
        focus: true,
        ..Facts::NONE
    };

    /// Reads the focus, its position or size included.
    const POSITION: Facts = Facts {
        focus: true,
        position: true,
        ..Facts::NONE
    };

    const CONSTRUCTS: Facts = Facts {
        constructs: true,
        ..Facts::NONE
    };

    const SCANS: Facts = Facts {
        scans: true,
        ..Facts::NONE
    };

    /// What a call of a function whose body has these facts adds to the
    /// calling expression: the body has no focus and binds its own
    /// variables.
    fn of_call(self) -> Facts {
        Facts {
            impure: self.impure,
            constructs: self.constructs,
            scans: self.scans,
            ..Facts::NONE
        }
    }
}

/// What calling each declared function of a program adds to an
/// expression: whether it has an effect beyond its value or may give
/// another value for the same arguments, whether it makes new nodes, and
/// whether it reads an index scan, in its own body or in a function that
/// body calls, however they call each other. Worked out once for a
/// program ([`FunctionFacts::of`]) and given to [`keyed_predicate`] and
/// [`repeatable`].
#[derive(Debug, Clone, Default)]
pub struct FunctionFacts {
    table: Vec<Facts>,
}

impl FunctionFacts {
    /// The facts of `functions`, a program's declared functions
    /// ([`OpKind::Program`]).
    #[must_use]
    pub fn of(functions: &[UserFunction]) -> Self {
        let n = functions.len();
        let mut table = vec![Facts::NONE; n];
        // Who calls each function.
        let mut callers: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, f) in functions.iter().enumerate() {
            let body = match &f.body {
                Some(body) if !f.updating => body,
                // An external function is the host's code.
                _ => {
                    if let Some(t) = table.get_mut(i) {
                        *t = Facts::IMPURE;
                    }
                    continue;
                }
            };
            let mut walk = Walk {
                functions: None,
                callees: Vec::new(),
                locals: Vec::new(),
            };
            let mut facts = walk.facts(body).of_call();
            for callee in walk.callees {
                match callers.get_mut(callee) {
                    Some(list) => list.push(i),
                    None => facts.impure = true,
                }
            }
            if let Some(t) = table.get_mut(i) {
                *t = facts;
            }
        }
        // A function has what the functions it calls have.
        let mut work: Vec<usize> = (0..n).collect();
        while let Some(callee) = work.pop() {
            let Some(&facts) = table.get(callee) else {
                continue;
            };
            for &caller in callers.get(callee).map_or(&[][..], Vec::as_slice) {
                let Some(t) = table.get_mut(caller) else {
                    continue;
                };
                let joined = t.join(facts);
                if joined != *t {
                    *t = joined;
                    work.push(caller);
                }
            }
        }
        FunctionFacts { table }
    }

    fn call(&self, function: usize) -> Facts {
        self.table.get(function).copied().unwrap_or(Facts::IMPURE)
    }
}

/// The sides of `predicate` when a filter can answer it from an index of
/// its input: the predicate is a general comparison `=` with one side
/// that reads the focus but no local variable (the key) and one side
/// that does not read the focus (the probe), neither with side effects
/// or results that may change between evaluations. `functions` says
/// what the program's declared functions do, which decides whether a call
/// of one is pure.
///
/// The comparison's meaning still depends on the run (XPath 1.0
/// compatibility mode, the default collation, the types of the values):
/// the evaluator checks those before it uses an index.
#[must_use]
pub fn keyed_predicate<'a>(
    predicate: &'a Op,
    functions: &FunctionFacts,
) -> Option<KeyedPredicate<'a>> {
    let OpKind::GeneralComparison {
        op: Comparison::Eq,
        lhs,
        rhs,
    } = &predicate.kind
    else {
        return None;
    };
    let mut walk = Walk::new(functions);
    let l = walk.facts(lhs);
    let r = walk.facts(rhs);
    // Index scans read documents the host chose: kept out of keys and
    // probes rather than judged.
    if l.impure || r.impure || l.scans || r.scans {
        return None;
    }
    let is_key = |f: Facts| f.focus && !f.locals;
    if is_key(l) && !r.focus {
        Some(KeyedPredicate {
            key: lhs,
            probe: rhs,
            positional: l.position,
        })
    } else if is_key(r) && !l.focus {
        Some(KeyedPredicate {
            key: rhs,
            probe: lhs,
            positional: r.position,
        })
    } else {
        None
    }
}

/// What a [`repeatable`] expression reads from where it is evaluated.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reads {
    /// It reads the context item (not its position or size).
    pub focus: bool,
    /// The local variables it refers to, by [`crate::LocalVar::id`],
    /// without duplicates. Variables the expression binds itself may be
    /// among them; they have no value where it is evaluated.
    pub locals: Vec<u32>,
}

/// What `input`, filtered by `predicates` as a step's or a filter's
/// predicates, reads, when evaluating it again gives the very same items
/// as long as those are the same: the context item and the values of the
/// local variables in [`Reads`]. `None` when it may not, because it
///
/// - has an effect beyond its value or calls code the plan cannot see
///   (as for [`keyed_predicate`]; index scans count as readers of the
///   context document here, since a host gives a scan the same nodes
///   each time);
/// - makes new nodes, which are different nodes each time (constructors,
///   `fn:parse-xml`, `fn:analyze-string`, ...), directly or in a declared
///   function it calls;
/// - reads the context position or size, which this does not track.
///
/// Global variables, documents and the current date are the same for the
/// whole run, so they need no entry.
#[must_use]
pub fn repeatable(input: &Op, predicates: &[Op], functions: &FunctionFacts) -> Option<Reads> {
    let mut walk = Walk::new(functions);
    let mut f = walk.facts(input);
    for p in predicates {
        f = f.join(walk.inner(p));
    }
    if f.impure || f.constructs || f.position {
        return None;
    }
    let mut locals = walk.locals;
    locals.sort_unstable();
    locals.dedup();
    Some(Reads {
        focus: f.focus,
        locals,
    })
}

/// Whether `predicate` keeps or drops an item whatever its position: it
/// never gives a number (it always gives one `xs:boolean`, or only
/// nodes) and does not read the context position or size, so a step's
/// nodes may be tested with it in any grouping.
#[must_use]
pub fn position_free(predicate: &Op) -> bool {
    if !(predicate.kind.is_boolean() || only_nodes(predicate)) {
        return false;
    }
    // Calls of declared functions cannot read the predicate's focus.
    let mut walk = Walk {
        functions: None,
        callees: Vec::new(),
        locals: Vec::new(),
    };
    let f = walk.facts(predicate);
    // A function item may keep the position for later (`position#0`).
    !f.impure && !f.position
}

/// Whether `op` gives nodes and nothing else: a step, or a path that
/// ends in one.
fn only_nodes(op: &Op) -> bool {
    match &op.kind {
        OpKind::AxisStep { .. } | OpKind::Root => true,
        OpKind::Path { step, .. } => only_nodes(step),
        _ => false,
    }
}

/// Adds `where cond` to the clauses of a FLWOR expression. A join
/// written with `where`,
///
/// ```xquery
/// for $p in $d/p, $q in $d/q where $q/@n = $p/@n return ...
/// ```
///
/// tests every `$q` for every `$p`. Where the clause just before is the
/// `for` of a variable that only one side of an `=` in the condition
/// mentions, that test moves into the `for` as a predicate with the
/// variable as its context item, `for $q in ($d/q)[./@n = $p/@n]`,
/// which keeps the same items and is the shape an index of the input
/// can answer ([`keyed_predicate`]). The rest of an `and` stays in the
/// `where`.
///
/// The move leaves the condition's meaning alone only if
///
/// - the `for` binds nothing but its variable (no `at`, `score`,
///   `allowing empty` or type, which see every item or the empty
///   sequence);
/// - the side that mentions the variable can take `.` in its place:
///   every mention stands where the context item is the predicate's
///   own (not inside a step, a predicate, a `!` or a function item);
/// - neither side reads the context item the FLWOR is evaluated with,
///   which the predicate would hide.
pub(crate) fn push_where(clauses: &mut Vec<Clause>, cond: Op) {
    let Some(Clause::For {
        var,
        position: None,
        score: None,
        allowing_empty: false,
        ty: None,
        input,
    }) = clauses.last_mut()
    else {
        clauses.push(Clause::Where(cond));
        return;
    };
    let span = cond.span;
    let mut rest = Vec::new();
    let mut moved = false;
    for c in conjuncts(cond) {
        if !moved && let Some(predicate) = as_predicate(&c, var.id) {
            moved = true;
            let taken = std::mem::replace(input, Op::new(OpKind::Empty, span));
            let filter_span = taken.span;
            *input = Op::new(
                OpKind::Filter {
                    input: Box::new(taken),
                    predicate: Box::new(predicate),
                },
                filter_span,
            );
        } else {
            rest.push(c);
        }
    }
    if let Some(cond) = rest
        .into_iter()
        .reduce(|a, b| Op::new(OpKind::And(Box::new(a), Box::new(b)), span))
    {
        clauses.push(Clause::Where(cond));
    }
}

/// The operands of a chain of `and`, in order; `cond` itself if it is
/// not one.
fn conjuncts(cond: Op) -> Vec<Op> {
    match cond.kind {
        OpKind::And(a, b) => {
            let mut out = conjuncts(*a);
            out.extend(conjuncts(*b));
            out
        }
        _ => vec![cond],
    }
}

/// `cond`, a condition on the `for` variable `var`, as a predicate on
/// that variable's items, when it is an `=` only one side of which
/// mentions the variable and the move is sound ([`push_where`]).
fn as_predicate(cond: &Op, var: u32) -> Option<Op> {
    let OpKind::GeneralComparison {
        op: Comparison::Eq,
        lhs,
        rhs,
    } = &cond.kind
    else {
        return None;
    };
    let (l, r) = (mentions(lhs, var), mentions(rhs, var));
    if l == r {
        return None;
    }
    for side in [lhs, rhs] {
        // Calls of declared functions are judged when the query runs.
        let mut walk = Walk {
            functions: None,
            callees: Vec::new(),
            locals: Vec::new(),
        };
        let f = walk.facts(side);
        if f.impure || f.focus {
            return None;
        }
    }
    if !takes_focus(if l { lhs } else { rhs }, var) {
        return None;
    }
    let (mut lhs, mut rhs) = (lhs.as_ref().clone(), rhs.as_ref().clone());
    if l {
        lhs = with_focus(lhs, var);
    } else {
        rhs = with_focus(rhs, var);
    }
    Some(Op::new(
        OpKind::GeneralComparison {
            op: Comparison::Eq,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
        },
        cond.span,
    ))
}

/// Whether `op` refers to local variable `var`.
fn mentions(op: &Op, var: u32) -> bool {
    match &op.kind {
        OpKind::LocalVariable(v) => v.id == var,
        // A global variable's initializer sees no local variable.
        OpKind::Variable { .. } => false,
        _ => children(op).into_iter().any(|c| mentions(c, var)),
    }
}

/// Whether every mention of `var` in `op` stands where the context item
/// is the one `op` itself is evaluated with, through operators that
/// hand that context item on to their operands unchanged.
fn takes_focus(op: &Op, var: u32) -> bool {
    match &op.kind {
        OpKind::LocalVariable(_) => true,
        OpKind::Path { input, step: inner }
        | OpKind::Filter {
            input,
            predicate: inner,
        }
        | OpKind::SimpleMap {
            input,
            mapping: inner,
        } => !mentions(inner, var) && takes_focus(input, var),
        kind if hands_focus_on(kind) => children(op).into_iter().all(|c| takes_focus(c, var)),
        _ => !mentions(op, var),
    }
}

/// `op` with the context item in place of `var`, where [`takes_focus`]
/// holds.
fn with_focus(op: Op, var: u32) -> Op {
    let span = op.span;
    match op.kind {
        OpKind::LocalVariable(v) if v.id == var => Op::new(OpKind::ContextItem, span),
        OpKind::Path { input, step } => Op::new(
            OpKind::Path {
                input: Box::new(with_focus(*input, var)),
                step,
            },
            span,
        ),
        OpKind::Filter { input, predicate } => Op::new(
            OpKind::Filter {
                input: Box::new(with_focus(*input, var)),
                predicate,
            },
            span,
        ),
        OpKind::SimpleMap { input, mapping } => Op::new(
            OpKind::SimpleMap {
                input: Box::new(with_focus(*input, var)),
                mapping,
            },
            span,
        ),
        kind if hands_focus_on(&kind) => {
            map_children(Op::new(kind, span), &mut |c| with_focus(c, var))
        }
        kind => Op::new(kind, span),
    }
}

/// Operators whose operands are all evaluated with the operator's own
/// context item, and are all reached by `children` and `map_children`.
fn hands_focus_on(kind: &OpKind) -> bool {
    matches!(
        kind,
        OpKind::Call { .. }
            | OpKind::UserCall { .. }
            | OpKind::Sequence(_)
            | OpKind::Concat(_)
            | OpKind::Arithmetic { .. }
            | OpKind::Unary { .. }
            | OpKind::Cast { .. }
            | OpKind::TreatAs { .. }
            | OpKind::If { .. }
    )
}

struct Walk<'f> {
    /// The facts of the program's declared functions; `None` while
    /// those are being worked out, when calls are listed in `callees`
    /// instead.
    functions: Option<&'f FunctionFacts>,
    /// The declared functions called so far, when `functions` is `None`.
    callees: Vec<usize>,
    /// The local variables referred to so far.
    locals: Vec<u32>,
}

impl<'f> Walk<'f> {
    fn new(functions: &'f FunctionFacts) -> Self {
        Walk {
            functions: Some(functions),
            callees: Vec::new(),
            locals: Vec::new(),
        }
    }
}

impl Walk<'_> {
    fn facts(&mut self, op: &Op) -> Facts {
        match &op.kind {
            OpKind::ContextItem | OpKind::Root => Facts::FOCUS,
            OpKind::Position | OpKind::Last => Facts::POSITION,
            // A step reads the context node; its predicates have their
            // own focus.
            OpKind::AxisStep { predicates, .. } => predicates
                .iter()
                .fold(Facts::FOCUS, |f, p| f.join(self.inner(p))),
            OpKind::LocalVariable(v) => {
                self.locals.push(v.id);
                Facts {
                    locals: true,
                    ..Facts::NONE
                }
            }
            // A global variable has one value for the whole run.
            OpKind::Variable { .. } => Facts::default(),
            // The right side of `/`, `[]` and `!` is evaluated with a
            // focus of its own.
            OpKind::Path { input, step } => {
                let s = self.inner(step);
                self.facts(input).join(s)
            }
            OpKind::Filter { input, predicate } => {
                let p = self.inner(predicate);
                self.facts(input).join(p)
            }
            OpKind::SimpleMap { input, mapping } => {
                let m = self.inner(mapping);
                self.facts(input).join(m)
            }
            // The unary lookup `?key` reads the context item.
            OpKind::Lookup { base: None, .. } => Facts::FOCUS.join(self.operands(op)),
            OpKind::Call { function, args } => {
                if !pure_builtin(function, args.len()) {
                    Facts::IMPURE
                } else if makes_nodes(function) {
                    Facts::CONSTRUCTS.join(self.operands(op))
                } else {
                    self.operands(op)
                }
            }
            OpKind::UserCall { function, args } => {
                let mut f = match self.functions {
                    Some(known) => known.call(*function),
                    None => {
                        self.callees.push(*function);
                        Facts::NONE
                    }
                };
                for a in args {
                    f = f.join(self.facts(a));
                }
                f
            }
            OpKind::ElementConstructor { .. }
            | OpKind::AttributeConstructor { .. }
            | OpKind::DocumentConstructor { .. }
            | OpKind::TextConstructor(_)
            | OpKind::CommentConstructor(_)
            | OpKind::PiConstructor { .. }
            | OpKind::NamespaceConstructor { .. } => Facts::CONSTRUCTS.join(self.operands(op)),
            // A scan gives the nodes its path would: those of the
            // context node's document, or of the documents its source
            // names.
            OpKind::IndexScan { source, .. } => Facts::SCANS.join(match source {
                Some(source) => self.facts(source),
                None => Facts::FOCUS,
            }),
            OpKind::RangeScan { fallback, .. } => {
                Facts::SCANS.join(Facts::FOCUS).join(self.facts(fallback))
            }
            // Function items may run code this walk cannot see, or read
            // the focus where they were made (`position#0`).
            OpKind::FunctionRef(_)
            | OpKind::InlineFunction(_)
            | OpKind::DynamicCall { .. }
            | OpKind::PartialApply { .. }
            // Full-text operators read thesauri and keep scores.
            | OpKind::FullTextScan { .. }
            | OpKind::FtContains { .. }
            | OpKind::FtScore(_)
            | OpKind::Validate { .. }
            // Updates.
            | OpKind::Insert { .. }
            | OpKind::Delete(_)
            | OpKind::ReplaceNode { .. }
            | OpKind::ReplaceValue { .. }
            | OpKind::Rename { .. }
            | OpKind::CopyModify { .. }
            | OpKind::TransformWith { .. }
            | OpKind::Put { .. }
            | OpKind::DeleteDocument { .. }
            | OpKind::RenameDocument { .. }
            | OpKind::InvokeUpdating { .. }
            | OpKind::Program { .. } => Facts::IMPURE,
            _ => self.operands(op),
        }
    }

    /// An operand evaluated with a focus of its own: whether it reads
    /// that focus does not matter outside.
    fn inner(&mut self, op: &Op) -> Facts {
        Facts {
            focus: false,
            position: false,
            ..self.facts(op)
        }
    }

    fn operands(&mut self, op: &Op) -> Facts {
        children(op)
            .into_iter()
            .fold(Facts::default(), |f, c| f.join(self.facts(c)))
    }
}

/// Whether a built-in function returns nodes it makes, which are new
/// nodes on every call.
fn makes_nodes(f: &urdr_xq_functions::BuiltinFunction) -> bool {
    f.namespace == Namespace::Fn
        && matches!(
            f.local,
            "analyze-string" | "json-to-xml" | "parse-xml" | "parse-xml-fragment"
        )
}

/// Whether a built-in function gives the same result for the same
/// arguments within one run and has no effect beyond it. Functions that
/// read documents (`fn:doc`) or the clock are stable within a run (F&O
/// 3.1, section 1.7.4), so they count. Higher-order functions do not:
/// the function items they call may come from variables, whose code
/// this walk cannot see.
fn pure_builtin(f: &urdr_xq_functions::BuiltinFunction, arity: usize) -> bool {
    match f.namespace {
        Namespace::Fn => match f.local {
            "trace"
            | "random-number-generator"
            | "function-lookup"
            | "load-xquery-module"
            | "transform"
            | "apply"
            | "filter"
            | "fold-left"
            | "fold-right"
            | "for-each"
            | "for-each-pair" => false,
            "sort" => arity < 3,
            _ => true,
        },
        Namespace::Math => true,
        Namespace::Map => f.local != "for-each",
        Namespace::Array => match f.local {
            "filter" | "fold-left" | "fold-right" | "for-each" | "for-each-pair" => false,
            "sort" => arity < 3,
            _ => true,
        },
        // Full-text scores, validation reports, dynamic XPath and file
        // access: kept out rather than judged one by one.
        Namespace::Ft
        | Namespace::Validate
        | Namespace::Xpath
        | Namespace::Urdr
        | Namespace::File => false,
    }
}
