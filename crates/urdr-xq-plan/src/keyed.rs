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

use std::collections::HashMap;

use urdr_xq_functions::Namespace;

use crate::visit::children;
use crate::{Comparison, Op, OpKind, UserFunction};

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
}

/// What a walk found out about an expression.
#[derive(Debug, Clone, Copy, Default)]
struct Facts {
    /// It reads the focus it is evaluated with.
    focus: bool,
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
            locals: self.locals || other.locals,
            impure: self.impure || other.impure,
        }
    }

    const IMPURE: Facts = Facts {
        focus: false,
        locals: false,
        impure: true,
    };

    const FOCUS: Facts = Facts {
        focus: true,
        locals: false,
        impure: false,
    };
}

/// The sides of `predicate` when a filter can answer it from an index of
/// its input: the predicate is a general comparison `=` with one side
/// that reads the focus but no local variable (the key) and one side
/// that does not read the focus (the probe), neither with side effects
/// or results that may change between evaluations. `functions` are the
/// program's declared functions, whose bodies decide whether a call of
/// one is pure.
///
/// The comparison's meaning still depends on the run (XPath 1.0
/// compatibility mode, the default collation, the types of the values):
/// the evaluator checks those before it uses an index.
#[must_use]
pub fn keyed_predicate<'a>(
    predicate: &'a Op,
    functions: &[UserFunction],
) -> Option<KeyedPredicate<'a>> {
    let OpKind::GeneralComparison {
        op: Comparison::Eq,
        lhs,
        rhs,
    } = &predicate.kind
    else {
        return None;
    };
    let mut walk = Walk {
        functions,
        pure: HashMap::new(),
    };
    let l = walk.facts(lhs);
    let r = walk.facts(rhs);
    if l.impure || r.impure {
        return None;
    }
    let is_key = |f: Facts| f.focus && !f.locals;
    if is_key(l) && !r.focus {
        Some(KeyedPredicate {
            key: lhs,
            probe: rhs,
        })
    } else if is_key(r) && !l.focus {
        Some(KeyedPredicate {
            key: rhs,
            probe: lhs,
        })
    } else {
        None
    }
}

struct Walk<'f> {
    functions: &'f [UserFunction],
    /// Whether each declared function is pure, by index: `true` while
    /// its body is being walked, so a recursive call does not loop.
    pure: HashMap<usize, bool>,
}

impl Walk<'_> {
    fn facts(&mut self, op: &Op) -> Facts {
        match &op.kind {
            OpKind::ContextItem | OpKind::Position | OpKind::Last | OpKind::Root => Facts::FOCUS,
            // A step reads the context node; its predicates have their
            // own focus.
            OpKind::AxisStep { predicates, .. } => predicates
                .iter()
                .fold(Facts::FOCUS, |f, p| f.join(self.inner(p))),
            OpKind::LocalVariable(_) => Facts {
                locals: true,
                ..Facts::default()
            },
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
                if pure_builtin(function, args.len()) {
                    self.operands(op)
                } else {
                    Facts::IMPURE
                }
            }
            OpKind::UserCall { function, args } => {
                let mut f = Facts::default();
                for a in args {
                    f = f.join(self.facts(a));
                }
                if self.pure_function(*function) {
                    f
                } else {
                    Facts::IMPURE
                }
            }
            // Function items may run code this walk cannot see, or read
            // the focus where they were made (`position#0`).
            OpKind::FunctionRef(_)
            | OpKind::InlineFunction(_)
            | OpKind::DynamicCall { .. }
            | OpKind::PartialApply { .. }
            // Index scans read documents the host chose, and full-text
            // operators read thesauri and keep scores.
            | OpKind::IndexScan { .. }
            | OpKind::RangeScan { .. }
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
            ..self.facts(op)
        }
    }

    fn operands(&mut self, op: &Op) -> Facts {
        children(op)
            .into_iter()
            .fold(Facts::default(), |f, c| f.join(self.facts(c)))
    }

    /// Whether calling declared function `index` has no effect beyond its
    /// value and gives the same value for the same arguments. Its body has
    /// no focus and binds its own variables, so only purity matters.
    fn pure_function(&mut self, index: usize) -> bool {
        if let Some(&p) = self.pure.get(&index) {
            return p;
        }
        let Some(f) = self.functions.get(index) else {
            return false;
        };
        let Some(body) = &f.body else {
            // An external function: the host's code.
            return false;
        };
        if f.updating {
            return false;
        }
        self.pure.insert(index, true);
        let p = !self.facts(body).impure;
        self.pure.insert(index, p);
        p
    }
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
