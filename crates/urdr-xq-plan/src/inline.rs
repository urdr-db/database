//! Inlining document sources bound to variables, so that the index hooks
//! see the whole path.
//!
//! The path index hook ([`crate::use_path_index`]) and the full-text hook
//! ([`crate::use_fulltext_indexes`]) answer a path only when they can see
//! that it starts at a call of `fn:doc` or `fn:collection` that the host
//! resolves before the query runs. Written through a variable,
//!
//! ```xquery
//! let $c := collection("db/dict")
//! return ft:search($c//lemma | $c//example, "voda")
//! ```
//!
//! the path starts at `$c`, which the hooks cannot see through: every
//! document of the collection is read and walked. [`inline_document_sources`]
//! puts the call back where the variable is used, so the query above plans
//! as `ft:search(collection("db/dict")//lemma | collection("db/dict")//example,
//! "voda")`.
//!
//! This keeps the query's meaning: the calls are deterministic, so each
//! gives the same nodes wherever it is evaluated, and evaluating one cannot
//! fail differently from evaluating the binding (the binding is dropped
//! only when its declared type, if any, accepts every value the call can
//! give). Updating queries are not special here: whether a document may be
//! read in part is decided on the rewritten plan as a whole
//! ([`crate::changes_nodes_in_place`]), so a query that changes stored
//! nodes still reads the documents whole.

use std::collections::HashMap;
use std::sync::Arc;

use urdr_xdm::NodeKind;

use crate::range::same_expression;
use crate::visit::{any_operator, children, clause_children, map_children, map_clause};
use crate::{
    Clause, ItemTest, NodeTest, Occurrence, Op, OpKind, SeqType, SetOp, UserFunction, VarSource,
};

/// The most copies of declared functions one plan gets, so that a query
/// with many calls cannot grow without bound.
const MAX_SPECIALIZED: usize = 64;

/// Replaces each variable bound to a call of `fn:doc` or `fn:collection`
/// whose argument is a literal or an external variable (a call the host
/// resolves before the query runs) by the call itself, wherever the
/// variable is used:
///
/// - `let $c := collection("x")` in a FLWOR expression, also through other
///   such variables (`let $d := $c`); the `let` clause is dropped;
/// - a global variable, `declare variable $c := collection("x");`;
/// - a parameter of a declared function, at a call that passes such a
///   call: the call goes to a copy of the function without that
///   parameter, whose body uses the call instead.
///
/// A `let` variable bound to a path of axis steps from such a call, or a
/// union of such paths (`let $u := $c//lemma | $c//example`), without a
/// declared type, is replaced too when it is used at most once and never
/// where it could be evaluated more often than the `let` clause (after a
/// `for` clause, in a predicate, in a function body): there the path would
/// run again each time.
///
/// Variables bound to a literal or an external variable, without a
/// declared type, are replaced the same way, so that a search or a
/// value lookup written with them (`ft:search($c//x, $q)`,
/// `$c//entry[@id = $id]`) also has the operand the host must see; a
/// function is copied only for a call that also passes a document source.
///
/// A binding stays when it has a declared type that some value of the
/// call might not match (the check must still fail where it would have),
/// when a `group by` clause regroups the variable, and when the variable
/// is used in a library module's code, where relative URIs resolve
/// differently. `for` variables and quantifiers bind one document at a
/// time and stay as they are.
#[must_use]
pub fn inline_document_sources(op: Op) -> Op {
    let OpKind::Program {
        functions,
        default_collation,
        scope,
        base_uri,
        collations,
        context_item,
        body,
    } = op.kind
    else {
        let mut cx = Inliner::new(Vec::new());
        return cx.walk(op, &mut Subst::new());
    };
    let span = op.span;
    let mut cx = Inliner::new(functions.to_vec());
    let body = cx.walk(*body, &mut HashMap::new());
    let context_item = context_item.map(|mut c| {
        c.value = c.value.map(|v| Box::new(cx.walk(*v, &mut HashMap::new())));
        c
    });
    let declared = cx.functions.len();
    for i in 0..declared {
        if let Some(b) = cx.functions[i].body.clone() {
            let b = cx.walk((*b).clone(), &mut HashMap::new());
            cx.functions[i].body = Some(Arc::new(b));
        }
    }
    // Copies made while walking, and the copies their bodies ask for.
    while let Some((index, subst)) = cx.pending.pop() {
        if let Some(b) = cx.functions[index].body.clone() {
            let mut subst = subst;
            let b = cx.walk((*b).clone(), &mut subst);
            cx.functions[index].body = Some(Arc::new(b));
        }
    }
    Op::new(
        OpKind::Program {
            functions: cx.functions.into(),
            default_collation,
            scope,
            base_uri,
            collations,
            context_item,
            body: Box::new(body),
        },
        span,
    )
}

/// One copy of a declared function: the original, and the parameters
/// (by position) fixed to a call.
struct Copy {
    original: usize,
    fixed: Vec<(usize, Op, bool)>,
    index: usize,
}

/// The values of local variables, by number, and whether each replaces
/// every use of its variable (`true`) or only the uses that start a path
/// (`false`): a document source used on its own where it would be
/// evaluated again and again (`for $i in 1 to 1000 return count($c)`)
/// stays in its variable, which holds the documents once.
type Subst = HashMap<u32, (Op, bool)>;

struct Inliner {
    functions: Vec<UserFunction>,
    copies: Vec<Copy>,
    /// Copies whose bodies still need the substitution: the copy's index
    /// and its parameters' values, by variable number.
    pending: Vec<(usize, Subst)>,
}

impl Inliner {
    fn new(functions: Vec<UserFunction>) -> Self {
        Self {
            functions,
            copies: Vec::new(),
            pending: Vec::new(),
        }
    }

    /// Rewrites `op`, replacing the local variables in `subst` (by
    /// number) by their calls.
    fn walk(&mut self, op: Op, subst: &mut Subst) -> Op {
        match op.kind {
            OpKind::LocalVariable(v) => match subst.get(&v.id) {
                Some((value, true)) => value.clone(),
                _ => Op::new(OpKind::LocalVariable(v), op.span),
            },
            OpKind::Path { input, step } => {
                let input = match &input.kind {
                    OpKind::LocalVariable(v) if subst.contains_key(&v.id) => subst[&v.id].0.clone(),
                    OpKind::Variable {
                        source: VarSource::Declared { ty, value },
                        ..
                    } if is_source(value) && accepts(ty.as_ref(), value) => (**value).clone(),
                    _ => self.walk(*input, subst),
                };
                let step = self.walk(*step, subst);
                Op::new(
                    OpKind::Path {
                        input: Box::new(input),
                        step: Box::new(step),
                    },
                    op.span,
                )
            }
            // A library module's code resolves relative URIs against its
            // own base URI: nothing from outside goes in.
            OpKind::Scope { scope, body } => Op::new(
                OpKind::Scope {
                    scope,
                    body: Box::new(self.walk(*body, &mut HashMap::new())),
                },
                op.span,
            ),
            OpKind::Variable {
                name,
                source: VarSource::Declared { ty, value },
            } => {
                let value = self.walk(*value, &mut HashMap::new());
                // A source goes only where it starts a path (above): used
                // on its own, the variable holds the documents once.
                if ty.is_none() && crate::index::is_host_value(&value) {
                    // Keep where the variable is used, for messages.
                    Op::new(value.kind, op.span)
                } else {
                    Op::new(
                        OpKind::Variable {
                            name,
                            source: VarSource::Declared {
                                ty,
                                value: Box::new(value),
                            },
                        },
                        op.span,
                    )
                }
            }
            OpKind::Flwor { clauses, ret } => {
                let mut kept = Vec::with_capacity(clauses.len());
                for (i, clause) in clauses.iter().enumerate() {
                    let clause = map_clause(clause.clone(), &mut |c| self.walk(c, subst));
                    if let Clause::Let { var, ty, value } = &clause
                        && !regrouped(&clauses[i + 1..], var.id)
                        && (inlinable(ty.as_ref(), value)
                            || ty.is_none()
                                && is_document_path(value)
                                && used_once(&clauses[i + 1..], &ret, var.id))
                    {
                        let everywhere = !is_source(value)
                            || !bare_use_repeated(&clauses[i + 1..], &ret, var.id);
                        subst.insert(var.id, (value.clone(), everywhere));
                        if everywhere {
                            continue;
                        }
                    }
                    kept.push(clause);
                }
                let ret = self.walk(*ret, subst);
                if kept.is_empty() {
                    ret
                } else if let Some(path) = for_path(&kept, &ret) {
                    path
                } else {
                    Op::new(
                        OpKind::Flwor {
                            clauses: kept,
                            ret: Box::new(ret),
                        },
                        op.span,
                    )
                }
            }
            OpKind::UserCall { function, args } => {
                let args: Vec<Op> = args.into_iter().map(|a| self.walk(a, subst)).collect();
                self.specialize(function, args, op.span)
            }
            kind => map_children(Op::new(kind, op.span), &mut |c| self.walk(c, subst)),
        }
    }

    /// A call of declared function `function` with `args`, to a copy
    /// without the parameters that are passed a document source.
    fn specialize(&mut self, function: usize, args: Vec<Op>, span: crate::Span) -> Op {
        let call = |function, args| Op::new(OpKind::UserCall { function, args }, span);
        let Some(f) = self.functions.get(function) else {
            return call(function, args);
        };
        // Library module functions resolve URIs against their own base.
        let local = f
            .body
            .as_deref()
            .is_some_and(|b| !matches!(b.kind, OpKind::Scope { .. }));
        // Each fixed parameter, with whether it goes away (`true`), or
        // stays for a source used on its own where it would be evaluated
        // again and again, with only the paths from it replaced.
        let fixed: Vec<(usize, Op, bool)> = args
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                let p = f.params.get(i)?;
                inlinable(p.ty.as_ref(), a).then(|| {
                    let repeated = is_source(a)
                        && f.body
                            .as_deref()
                            .is_some_and(|b| bare_repeated(b, p.var.id, false));
                    (i, a.clone(), !repeated)
                })
            })
            .collect();
        // Only a document source makes a copy worth it; host values go
        // along with one, so that `ft:search($c//x, $q)` sees its query.
        if !local || !fixed.iter().any(|(_, a, _)| is_source(a)) || f.params.len() != args.len() {
            return call(function, args);
        }
        let gone = |i: usize| {
            fixed
                .iter()
                .any(|(j, _, everywhere)| *j == i && *everywhere)
        };
        let rest: Vec<Op> = args
            .iter()
            .enumerate()
            .filter(|(i, _)| !gone(*i))
            .map(|(_, a)| a.clone())
            .collect();
        let known = self.copies.iter().find(|c| {
            c.original == function
                && c.fixed.len() == fixed.len()
                && c.fixed
                    .iter()
                    .zip(&fixed)
                    .all(|((i, a, x), (j, b, y))| i == j && x == y && same_expression(a, b))
        });
        if let Some(c) = known {
            return call(c.index, rest);
        }
        if self.copies.len() >= MAX_SPECIALIZED {
            return call(function, args);
        }
        let mut copy = f.clone();
        let subst: Subst = fixed
            .iter()
            .map(|(i, a, everywhere)| (copy.params[*i].var.id, (a.clone(), *everywhere)))
            .collect();
        copy.params = copy
            .params
            .into_iter()
            .enumerate()
            .filter(|(i, _)| !gone(*i))
            .map(|(_, p)| p)
            .collect();
        let index = self.functions.len();
        self.functions.push(copy);
        self.copies.push(Copy {
            original: function,
            fixed,
            index,
        });
        self.pending.push((index, subst));
        call(index, rest)
    }
}

/// `for $d in collection("x") return $d//entry` as the path
/// `collection("x")//entry`, which gives the same nodes in the same order:
/// each document's nodes in document order, the documents in the order
/// the collection gives them, which is their document order. Only for a
/// single `for` clause over a document source, without a position or
/// `allowing empty`, whose `return` is a path of axis steps from the
/// variable that uses the variable nowhere else.
fn for_path(clauses: &[Clause], ret: &Op) -> Option<Op> {
    let [
        Clause::For {
            var,
            position: None,
            score: None,
            allowing_empty: false,
            ty,
            input,
        },
    ] = clauses
    else {
        return None;
    };
    if !is_source(input) || !ty.as_ref().is_none_or(one_document) {
        return None;
    }
    let mut steps = Vec::new();
    let mut at = ret;
    while let OpKind::Path { input, step } = &at.kind {
        if !matches!(step.kind, OpKind::AxisStep { .. }) {
            return None;
        }
        steps.push(step.as_ref());
        at = input;
    }
    let starts_at_var = matches!(&at.kind, OpKind::LocalVariable(v) if v.id == var.id);
    let used_elsewhere = steps.iter().any(|s| {
        any_operator(
            s,
            &|o| matches!(&o.kind, OpKind::LocalVariable(v) if v.id == var.id),
        )
    });
    if steps.is_empty() || !starts_at_var || used_elsewhere {
        return None;
    }
    let mut path = input.clone();
    for step in steps.into_iter().rev() {
        let span = path.span.to(step.span);
        path = Op::new(
            OpKind::Path {
                input: Box::new(path),
                step: Box::new(step.clone()),
            },
            span,
        );
    }
    Some(path)
}

/// Whether a `for` variable's declared type `ty` accepts any document
/// node: each binding is one item, which every occurrence allows.
fn one_document(ty: &SeqType) -> bool {
    matches!(
        ty.item,
        Some(
            ItemTest::Any | ItemTest::Node(NodeTest::AnyKind | NodeTest::Kind(NodeKind::Document))
        )
    )
}

/// Whether `op` is a path of axis steps from a document source, such as
/// `collection("x")//entry[@id = "a"]/lemma`, or a union of such paths.
fn is_document_path(op: &Op) -> bool {
    match &op.kind {
        OpKind::Path { input, step } => {
            matches!(step.kind, OpKind::AxisStep { .. })
                && (is_source(input) || is_document_path(input))
        }
        OpKind::SetOperation {
            op: SetOp::Union,
            lhs,
            rhs,
        } => is_document_path(lhs) && is_document_path(rhs),
        _ => false,
    }
}

/// Whether the clauses after a `let` clause and the `return` expression
/// use its variable `id` at most once, and never where it could be
/// evaluated more often than the `let` clause: after a `for` clause, in a
/// predicate or a later path step, in a function body and so on. Putting
/// a path there would run it again each time, where the variable held its
/// nodes.
fn used_once(clauses: &[Clause], ret: &Op, id: u32) -> bool {
    let mut uses = 0;
    let mut repeated = false;
    for c in clauses {
        if !matches!(c, Clause::Let { .. } | Clause::Where(_)) {
            repeated = true;
        }
        for op in clause_children(c) {
            if !count_uses(op, id, repeated, &mut uses) {
                return false;
            }
        }
    }
    count_uses(ret, id, repeated, &mut uses) && uses <= 1
}

/// Whether the clauses after a `let` clause and the `return` expression
/// use its variable `id` other than as the start of a path where it may
/// be evaluated more often than the `let` clause (see [`used_once`]).
fn bare_use_repeated(clauses: &[Clause], ret: &Op, id: u32) -> bool {
    let mut repeated = false;
    for c in clauses {
        if !matches!(c, Clause::Let { .. } | Clause::Where(_)) {
            repeated = true;
        }
        if clause_children(c)
            .into_iter()
            .any(|o| bare_repeated(o, id, repeated))
        {
            return true;
        }
    }
    bare_repeated(ret, id, repeated)
}

/// Whether `op` uses variable `id` other than as the start of a path
/// where the use may be evaluated more than once per evaluation of `op`
/// (or `repeated` says `op` itself may be).
fn bare_repeated(op: &Op, id: u32, repeated: bool) -> bool {
    match &op.kind {
        OpKind::LocalVariable(v) => v.id == id && repeated,
        OpKind::Path { input, step } if matches!(&input.kind, OpKind::LocalVariable(v) if v.id == id) => {
            bare_repeated(step, id, true)
        }
        OpKind::Flwor { clauses, ret } => {
            let mut again = repeated;
            for c in clauses {
                if !matches!(c, Clause::Let { .. } | Clause::Where(_)) {
                    again = true;
                }
                if clause_children(c)
                    .into_iter()
                    .any(|o| bare_repeated(o, id, again))
                {
                    return true;
                }
            }
            bare_repeated(ret, id, again)
        }
        _ => {
            let once = once_operands(op);
            children(op).into_iter().any(|c| {
                let here = repeated || !once.iter().any(|o| std::ptr::eq(*o, c));
                bare_repeated(c, id, here)
            })
        }
    }
}

/// Adds the uses of variable `id` in `op` to `uses`; `false` if one of
/// them may be evaluated more than once per evaluation of `op` (or
/// `repeated` says `op` itself may be).
fn count_uses(op: &Op, id: u32, repeated: bool, uses: &mut usize) -> bool {
    if let OpKind::LocalVariable(v) = &op.kind {
        if v.id == id {
            *uses += 1;
            return !repeated;
        }
        return true;
    }
    if let OpKind::Flwor { clauses, ret } = &op.kind {
        let mut again = repeated;
        for c in clauses {
            if !matches!(c, Clause::Let { .. } | Clause::Where(_)) {
                again = true;
            }
            if !clause_children(c)
                .into_iter()
                .all(|o| count_uses(o, id, again, uses))
            {
                return false;
            }
        }
        return count_uses(ret, id, again, uses);
    }
    let once = once_operands(op);
    children(op).into_iter().all(|c| {
        let here = repeated || !once.iter().any(|o| std::ptr::eq(*o, c));
        count_uses(c, id, here, uses)
    })
}

/// The operands of `op` evaluated at most once each time `op` is: all of
/// them for the operators listed, only the input of a path, filter or
/// simple map (the step, predicate or mapping runs once per item), and
/// none for any other operator, to be safe.
fn once_operands(op: &Op) -> Vec<&Op> {
    match &op.kind {
        OpKind::Path { input, .. }
        | OpKind::Filter { input, .. }
        | OpKind::SimpleMap { input, .. } => vec![input],
        OpKind::Sequence(_)
        | OpKind::Concat(_)
        | OpKind::Call { .. }
        | OpKind::UserCall { .. }
        | OpKind::SetOperation { .. }
        | OpKind::GeneralComparison { .. }
        | OpKind::ValueComparison { .. }
        | OpKind::NodeComparison { .. }
        | OpKind::And(..)
        | OpKind::Or(..)
        | OpKind::Range(..)
        | OpKind::Arithmetic { .. }
        | OpKind::Unary { .. }
        | OpKind::If { .. }
        | OpKind::InstanceOf { .. }
        | OpKind::TreatAs { .. }
        | OpKind::Cast { .. }
        | OpKind::CastNumeric { .. } => children(op),
        _ => Vec::new(),
    }
}

/// Whether a later `group by` clause rebinds variable `id`.
fn regrouped(later: &[Clause], id: u32) -> bool {
    later.iter().any(|c| match c {
        Clause::GroupBy { keys, others } => {
            keys.iter().any(|(k, _)| k.id == id) || others.iter().any(|v| v.id == id)
        }
        _ => false,
    })
}

/// Whether a binding of type `ty` to `value` may be replaced by `value`
/// where it is used: a document source its type accepts, or a literal or
/// an external variable without a declared type (a declared type may
/// convert the value).
fn inlinable(ty: Option<&SeqType>, value: &Op) -> bool {
    if is_source(value) {
        accepts(ty, value)
    } else {
        ty.is_none() && crate::index::is_host_value(value)
    }
}

/// Whether `op` is a call of `fn:doc` or `fn:collection` the host resolves
/// before the query runs, as the path index hook takes it.
fn is_source(op: &Op) -> bool {
    crate::index::is_source(op)
}

/// Whether declared type `ty` accepts every value of document source
/// `source`: no type, or `item()`, `node()` or `document-node()` with
/// `*`, and for `fn:doc`, which gives at most one document node, also
/// with `?`.
fn accepts(ty: Option<&SeqType>, source: &Op) -> bool {
    let Some(ty) = ty else {
        return true;
    };
    let doc = matches!(&source.kind, OpKind::Call { function, .. } if function.local == "doc");
    let occurrence = match ty.occurrence {
        Occurrence::ZeroOrMore => true,
        Occurrence::Optional => doc,
        Occurrence::One | Occurrence::OneOrMore => false,
    };
    // Both functions give document nodes: the index scans the host
    // answers start at the document node too.
    let item = matches!(
        ty.item,
        Some(
            ItemTest::Any | ItemTest::Node(NodeTest::AnyKind | NodeTest::Kind(NodeKind::Document))
        )
    );
    occurrence && item
}
