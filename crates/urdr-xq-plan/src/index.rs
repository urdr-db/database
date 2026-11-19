//! The index hook: replacing path steps with path index scans.

use std::sync::Arc;

use urdr_xdm::NodeKind;

use crate::{Axis, NodeTest, Op, OpKind, VarSource};

/// One step of an [`IndexPath`], from the document node down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexStep {
    /// `true` for a step reached through `//` (any depth below the
    /// previous step), `false` for a direct child or attribute.
    pub descendant: bool,
    /// [`NodeKind::Element`] or [`NodeKind::Attribute`].
    pub kind: NodeKind,
    /// Namespace URI to match; `None` matches any, `Some("")` no namespace.
    pub namespace: Option<Arc<str>>,
    /// Local name to match; `None` matches any.
    pub local: Option<Arc<str>>,
}

/// A path from the document node made only of child, attribute and `//`
/// steps with name tests: the shape a structural path index answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexPath {
    /// The steps, from the document node down.
    pub steps: Vec<IndexStep>,
}

impl IndexPath {
    /// The path as XPath text, such as `//lemma/@num`.
    #[must_use]
    pub fn text(&self) -> String {
        let mut s = String::new();
        for step in &self.steps {
            s.push_str(if step.descendant { "//" } else { "/" });
            if step.kind == NodeKind::Attribute {
                s.push('@');
            }
            let local = step.local.as_deref().unwrap_or("*");
            match step.namespace.as_deref() {
                None if local == "*" => s.push('*'),
                None => s.push_str(&format!("*:{local}")),
                Some("") => s.push_str(local),
                Some(ns) => s.push_str(&format!("Q{{{ns}}}{local}")),
            }
        }
        s
    }
}

/// Replaces every path that starts at the document node (`/` or `//`) and
/// continues with child, attribute or `//` name steps by a
/// [`OpKind::IndexScan`] of the longest such prefix. Steps after the
/// prefix, and boolean predicates on its last step, still run on the scan's
/// result. Each scan gets a number, unique in the plan, starting at 0.
///
/// The scan keeps the original operators as its fallback, so the rewritten
/// plan gives the same result whether or not the host supplies index
/// results.
#[must_use]
pub fn use_path_index(op: Op) -> Op {
    let mut next = 0;
    rewrite(op, &mut next)
}

/// The index scans of a plan, for the host to look up before evaluation.
#[must_use]
pub fn index_scans(op: &Op) -> Vec<(usize, &IndexPath)> {
    let mut out = Vec::new();
    collect(op, &mut out);
    out
}

fn collect<'a>(op: &'a Op, out: &mut Vec<(usize, &'a IndexPath)>) {
    if let OpKind::IndexScan { id, path, .. } = &op.kind {
        out.push((*id, path));
    }
    for child in children(op) {
        collect(child, out);
    }
}

/// The operands of `op`, including a range scan's fallback (which holds
/// a path scan).
pub(crate) fn children(op: &Op) -> Vec<&Op> {
    match &op.kind {
        OpKind::Empty
        | OpKind::Literal(_)
        | OpKind::ContextItem
        | OpKind::Root
        | OpKind::IndexScan { .. } => Vec::new(),
        OpKind::RangeScan { fallback, .. } => vec![fallback],
        OpKind::Sequence(ops) => ops.iter().collect(),
        OpKind::AxisStep { predicates, .. } => predicates.iter().collect(),
        OpKind::Path { input, step } => vec![input, step],
        OpKind::Filter { input, predicate } => vec![input, predicate],
        OpKind::GeneralComparison { lhs, rhs, .. } | OpKind::ValueComparison { lhs, rhs, .. } => {
            vec![lhs, rhs]
        }
        OpKind::And(a, b) | OpKind::Or(a, b) => vec![a, b],
        OpKind::Variable { source, .. } => match source {
            VarSource::External { default, .. } => default.iter().map(AsRef::as_ref).collect(),
            VarSource::Declared { value, .. } => vec![value],
        },
    }
}

fn rewrite(op: Op, next: &mut usize) -> Op {
    if let Some(scan) = try_scan(&op, next) {
        return scan;
    }
    map_children(op, &mut |c| rewrite(c, next))
}

/// The largest scan number in a plan, path or range.
pub(crate) fn max_scan_id(op: &Op) -> Option<usize> {
    let own = match &op.kind {
        OpKind::IndexScan { id, .. } | OpKind::RangeScan { id, .. } => Some(*id),
        _ => None,
    };
    children(op)
        .into_iter()
        .filter_map(max_scan_id)
        .chain(own)
        .max()
}

/// Rebuilds `op` with `f` applied to each of its operands. Scans are
/// leaves: their fallbacks are left alone.
pub(crate) fn map_children(op: Op, f: &mut impl FnMut(Op) -> Op) -> Op {
    let span = op.span;
    let mut r = |o: Box<Op>| Box::new(f(*o));
    let kind = match op.kind {
        OpKind::Sequence(ops) => OpKind::Sequence(ops.into_iter().map(&mut *f).collect()),
        OpKind::AxisStep {
            axis,
            test,
            predicates,
        } => OpKind::AxisStep {
            axis,
            test,
            predicates: predicates.into_iter().map(&mut *f).collect(),
        },
        OpKind::Path { input, step } => OpKind::Path {
            input: r(input),
            step: r(step),
        },
        OpKind::Filter { input, predicate } => OpKind::Filter {
            input: r(input),
            predicate: r(predicate),
        },
        OpKind::GeneralComparison { op, lhs, rhs } => OpKind::GeneralComparison {
            op,
            lhs: r(lhs),
            rhs: r(rhs),
        },
        OpKind::ValueComparison { op, lhs, rhs } => OpKind::ValueComparison {
            op,
            lhs: r(lhs),
            rhs: r(rhs),
        },
        OpKind::And(a, b) => OpKind::And(r(a), r(b)),
        OpKind::Or(a, b) => OpKind::Or(r(a), r(b)),
        OpKind::Variable { name, source } => OpKind::Variable {
            name,
            source: match source {
                VarSource::External { ty, default } => VarSource::External {
                    ty,
                    default: default.map(&mut r),
                },
                VarSource::Declared { ty, value } => VarSource::Declared {
                    ty,
                    value: r(value),
                },
            },
        },
        other => other,
    };
    Op::new(kind, span)
}

/// Flattens a left-nested path into its first operand and its steps.
fn flatten(op: &Op) -> (&Op, Vec<&Op>) {
    let mut steps = Vec::new();
    let mut current = op;
    while let OpKind::Path { input, step } = &current.kind {
        steps.push(step.as_ref());
        current = input;
    }
    steps.reverse();
    (current, steps)
}

fn is_dos_node(op: &Op) -> bool {
    matches!(
        &op.kind,
        OpKind::AxisStep {
            axis: Axis::DescendantOrSelf,
            test: NodeTest::AnyKind,
            predicates,
        } if predicates.is_empty()
    )
}

/// The index step for an axis step, if it has the right shape. Boolean
/// predicates are returned to be applied after the scan.
fn index_step(op: &Op, descendant: bool) -> Option<(IndexStep, &[Op])> {
    let OpKind::AxisStep {
        axis,
        test,
        predicates,
    } = &op.kind
    else {
        return None;
    };
    let (descendant, kind) = match (axis, descendant) {
        (Axis::Child, d) => (d, NodeKind::Element),
        (Axis::Attribute, d) => (d, NodeKind::Attribute),
        (Axis::Descendant, false) => (true, NodeKind::Element),
        _ => return None,
    };
    let (namespace, local) = match test {
        NodeTest::Name {
            kind: k,
            namespace,
            local,
        } if *k == kind => (namespace.clone(), local.clone()),
        NodeTest::Kind(k) if *k == kind => (None, None),
        _ => return None,
    };
    if !predicates.iter().all(|p| p.kind.is_boolean()) {
        return None;
    }
    Some((
        IndexStep {
            descendant,
            kind,
            namespace,
            local,
        },
        predicates,
    ))
}

fn try_scan(op: &Op, next: &mut usize) -> Option<Op> {
    if !matches!(op.kind, OpKind::Path { .. }) {
        return None;
    }
    let (first, steps) = flatten(op);
    if first.kind != OpKind::Root {
        return None;
    }
    // Take steps while they fit the index; stop after a step with
    // predicates (they apply to that step's nodes) or an attribute step.
    let mut path = Vec::new();
    let mut used = 0;
    let mut descendant = false;
    let mut predicates: &[Op] = &[];
    for (i, s) in steps.iter().enumerate() {
        if is_dos_node(s) && !descendant {
            descendant = true;
            continue;
        }
        let Some((step, preds)) = index_step(s, descendant) else {
            break;
        };
        let attribute = step.kind == NodeKind::Attribute;
        path.push(step);
        used = i + 1;
        descendant = false;
        predicates = preds;
        if !predicates.is_empty() || attribute {
            break;
        }
    }
    if path.is_empty() {
        return None;
    }
    // The fallback: the original operators for the steps taken, without
    // the last step's predicates, which apply to either result below.
    let mut fallback = first.clone();
    for (i, s) in steps[..used].iter().enumerate() {
        let mut s = (*s).clone();
        if i + 1 == used
            && let OpKind::AxisStep { predicates, .. } = &mut s.kind
        {
            predicates.clear();
        }
        let span = fallback.span.to(s.span);
        fallback = Op::new(
            OpKind::Path {
                input: Box::new(fallback),
                step: Box::new(s),
            },
            span,
        );
    }
    let span = fallback.span;
    let id = *next;
    *next += 1;
    // Boolean predicates do not depend on position, so filtering the
    // scan's nodes gives what the step's predicates gave.
    let mut result = Op::new(
        OpKind::IndexScan {
            id,
            path: IndexPath { steps: path },
            fallback: Box::new(fallback),
        },
        span,
    );
    for p in predicates {
        let p = rewrite(p.clone(), next);
        result = Op::new(
            OpKind::Filter {
                input: Box::new(result),
                predicate: Box::new(p),
            },
            span,
        );
    }
    for s in &steps[used..] {
        let s = rewrite((*s).clone(), next);
        let span = result.span.to(s.span);
        result = Op::new(
            OpKind::Path {
                input: Box::new(result),
                step: Box::new(s),
            },
            span,
        );
    }
    Some(result)
}
