//! The range index rule: answering comparisons from declared range indexes.
//!
//! A declared range index holds, for every node of a target path, its key
//! values already cast to a type (decision 51). A query uses one only where
//! that gives exactly the result of walking the document (decision 56).
//! In a general comparison an untyped node value is cast to the type of the
//! other operand (to `xs:double` when that is numeric), so an index answers
//! a predicate exactly when its key type is the type the query compares in:
//!
//! | Key type | Operand types it answers |
//! |----------|--------------------------|
//! | `xs:string`, codepoint order | strings, `xs:untypedAtomic`, `xs:anyURI` |
//! | `xs:double` | any numeric type |
//! | `xs:date` | `xs:date` |
//! | `xs:dateTime` | `xs:dateTime` |
//! | `xs:boolean` | `xs:boolean` |
//!
//! Integer and decimal keys never qualify: `@n > 5` compares as
//! `xs:double`, so `"1.5"` matches although no integer key holds it.
//!
//! The scan returns every node that can satisfy the predicate, and may be
//! more: the predicates stay as filters above it. Only one comparison is
//! taken per field, because a node with several key values can satisfy
//! `k > 5 and k < 3` without any one value lying in `(5, 3)`. The one
//! difference from walking: a value that cannot be cast (`"abc"` compared
//! with a number) raises `FORG0001` when walking, and is simply not in the
//! index.

use std::sync::Arc;

use urdr_xdm::AtomicType;
use urdr_xsd_types::Comparison;

use crate::index::max_scan_id;
use crate::visit::children;
use crate::{IndexPath, ItemTest, Op, OpKind, Span, VarSource};

/// How a key field's values compare, as far as the rule is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    /// `xs:string` in codepoint order.
    String,
    /// `xs:double`.
    Double,
    /// `xs:date`. Keys without a timezone are taken as UTC, so the host
    /// must evaluate with an implicit timezone of UTC.
    Date,
    /// `xs:dateTime`, with the same proviso as [`KeyKind::Date`].
    DateTime,
    /// `xs:boolean`.
    Boolean,
    /// A type or order no comparison answers exactly: integer and decimal
    /// keys, and strings in a collation's order.
    Other,
}

/// One key field of a [`RangeIndexSpec`].
#[derive(Debug, Clone, PartialEq)]
pub struct RangeField {
    /// The key expression as a plan, evaluated with the target node as
    /// context item; `None` if it does not lower (the index is then never
    /// used).
    pub key: Option<Op>,
    /// How its values compare.
    pub kind: KeyKind,
}

/// A declared range index, as the host describes it to the planner.
#[derive(Debug, Clone, PartialEq)]
pub struct RangeIndexSpec {
    /// The index's name, for `EXPLAIN`.
    pub name: Arc<str>,
    /// The nodes it indexes.
    pub target: IndexPath,
    /// The key fields, most significant first.
    pub fields: Vec<RangeField>,
}

/// One end of a key range. The values are operators that the host
/// evaluates before the query: literals and external variables.
#[derive(Debug, Clone, PartialEq)]
pub enum RangeBound {
    /// No limit.
    Unbounded,
    /// Keys from (or up to) these values for the first fields, inclusive.
    /// Fewer values than fields make a prefix bound.
    Included(Vec<Op>),
    /// Like [`RangeBound::Included`], but exclusive.
    Excluded(Vec<Op>),
}

impl RangeBound {
    /// The operators of the bound's values.
    #[must_use]
    pub fn values(&self) -> &[Op] {
        match self {
            Self::Unbounded => &[],
            Self::Included(v) | Self::Excluded(v) => v,
        }
    }
}

/// A range scan of a plan, as listed by [`range_scans`].
#[derive(Debug, Clone, Copy)]
pub struct RangeScanRef<'a> {
    /// The scan's number.
    pub id: usize,
    /// The index's position in the list given to [`use_range_indexes`].
    pub index: usize,
    /// The lower end of the range.
    pub lower: &'a RangeBound,
    /// The upper end of the range.
    pub upper: &'a RangeBound,
}

/// Whether a value of type `ty`, compared with an untyped key value in a
/// general comparison, compares the way keys of `kind` are ordered.
#[must_use]
pub fn operand_fits(kind: KeyKind, ty: AtomicType) -> bool {
    let is = |t: AtomicType| ty.is_subtype_of(t);
    match kind {
        KeyKind::String => {
            is(AtomicType::String) || is(AtomicType::UntypedAtomic) || is(AtomicType::AnyUri)
        }
        KeyKind::Double => {
            is(AtomicType::Double) || is(AtomicType::Float) || is(AtomicType::Decimal)
        }
        KeyKind::Date => is(AtomicType::Date),
        KeyKind::DateTime => is(AtomicType::DateTime),
        KeyKind::Boolean => is(AtomicType::Boolean),
        KeyKind::Other => false,
    }
}

/// Whether two plans are the same expression, ignoring where they are
/// written.
#[must_use]
pub fn same_expression(a: &Op, b: &Op) -> bool {
    without_spans(a) == without_spans(b)
}

fn without_spans(op: &Op) -> Op {
    crate::visit::map_children(Op::new(op.kind.clone(), Span::default()), &mut |c| {
        without_spans(&c)
    })
}

/// Whether a key expression yields nodes only, so atomizing it gives
/// `xs:untypedAtomic` values in an untyped document.
fn is_node_path(op: &Op) -> bool {
    match &op.kind {
        OpKind::ContextItem | OpKind::Root | OpKind::AxisStep { .. } => true,
        OpKind::Path { input, step } => is_node_path(input) && is_node_path(step),
        _ => false,
    }
}

/// Replaces each filtered path scan that a declared range index can answer
/// exactly by a [`OpKind::RangeScan`] under the same filters. Run it after
/// [`crate::use_path_index`]: the rule looks for an
/// [`OpKind::IndexScan`] whose path is an index's target, under filters
/// that compare every key field with a literal or an external variable
/// (`=`, `<`, `<=`, `>`, `>=`; equality for all fields but the last). New
/// scans are numbered after the plan's existing ones.
#[must_use]
pub fn use_range_indexes(op: Op, indexes: &[RangeIndexSpec]) -> Op {
    if indexes.is_empty() {
        return op;
    }
    let mut next = max_scan_id(&op).map_or(0, |m| m + 1);
    rewrite(op, indexes, &mut next)
}

/// The range scans of a plan, for the host to look up before evaluation.
#[must_use]
pub fn range_scans(op: &Op) -> Vec<RangeScanRef<'_>> {
    let mut out = Vec::new();
    collect(op, &mut out);
    out
}

fn collect<'a>(op: &'a Op, out: &mut Vec<RangeScanRef<'a>>) {
    if let OpKind::RangeScan {
        id,
        index,
        lower,
        upper,
        ..
    } = &op.kind
    {
        out.push(RangeScanRef {
            id: *id,
            index: *index,
            lower,
            upper,
        });
    }
    for child in children(op) {
        collect(child, out);
    }
}

fn rewrite(op: Op, indexes: &[RangeIndexSpec], next: &mut usize) -> Op {
    if matches!(op.kind, OpKind::Filter { .. })
        && let Some(scan) = try_range(&op, indexes, next)
    {
        return scan;
    }
    crate::visit::map_children(op, &mut |c| rewrite(c, indexes, next))
}

/// The scan under a chain of filters, and the filters' predicates.
fn filter_chain(op: &Op) -> Option<(&Op, Vec<&Op>)> {
    let mut predicates = Vec::new();
    let mut current = op;
    while let OpKind::Filter { input, predicate } = &current.kind {
        predicates.push(predicate.as_ref());
        current = input;
    }
    matches!(current.kind, OpKind::IndexScan { .. }).then_some((current, predicates))
}

fn conjuncts<'a>(op: &'a Op, out: &mut Vec<&'a Op>) {
    if let OpKind::And(a, b) = &op.kind {
        conjuncts(a, out);
        conjuncts(b, out);
    } else {
        out.push(op);
    }
}

/// A usable comparison `key op value`, with the key on the left.
struct Condition<'a> {
    op: Comparison,
    value: &'a Op,
}

fn flip(op: Comparison) -> Comparison {
    match op {
        Comparison::Lt => Comparison::Gt,
        Comparison::Le => Comparison::Ge,
        Comparison::Gt => Comparison::Lt,
        Comparison::Ge => Comparison::Le,
        other => other,
    }
}

/// Whether `op` is a literal or external variable whose type, as far as
/// the plan knows it, compares like keys of `kind`. The host checks a
/// variable's value again before it uses the index.
fn operand(op: &Op, kind: KeyKind) -> bool {
    match &op.kind {
        OpKind::Literal(v) => operand_fits(kind, v.type_annotation()),
        OpKind::Variable {
            source: VarSource::External { ty, .. },
            ..
        } => match ty.as_ref().and_then(|t| t.item.as_ref()) {
            Some(ItemTest::Atomic(t)) => operand_fits(kind, *t),
            Some(_) => false,
            None => ty.is_none() && kind != KeyKind::Other,
        },
        _ => false,
    }
}

fn condition<'a>(c: &'a Op, field: &RangeField) -> Option<Condition<'a>> {
    let OpKind::GeneralComparison { op, lhs, rhs } = &c.kind else {
        return None;
    };
    if *op == Comparison::Ne {
        return None;
    }
    let key = field.key.as_ref()?;
    let (cmp, value) = if same_expression(lhs, key) {
        (*op, rhs.as_ref())
    } else if same_expression(rhs, key) {
        (flip(*op), lhs.as_ref())
    } else {
        return None;
    };
    operand(value, field.kind).then_some(Condition { op: cmp, value })
}

/// The key range for an index, if the predicates constrain every field:
/// equality on all but the last, any comparison on the last.
fn bounds(spec: &RangeIndexSpec, conds: &[&Op]) -> Option<(RangeBound, RangeBound)> {
    let (last, prefix) = spec.fields.split_last()?;
    if spec
        .fields
        .iter()
        .any(|f| f.kind == KeyKind::Other || !f.key.as_ref().is_some_and(is_node_path))
    {
        return None;
    }
    let mut values = Vec::new();
    for f in prefix {
        let c = conds
            .iter()
            .filter_map(|c| condition(c, f))
            .find(|c| c.op == Comparison::Eq)?;
        values.push(c.value.clone());
    }
    let found: Vec<Condition<'_>> = conds.iter().filter_map(|c| condition(c, last)).collect();
    let c = found
        .iter()
        .find(|c| c.op == Comparison::Eq)
        .or_else(|| found.first())?;
    let mut full = values.clone();
    full.push(c.value.clone());
    let open = |v: Vec<Op>| {
        if v.is_empty() {
            RangeBound::Unbounded
        } else {
            RangeBound::Included(v)
        }
    };
    Some(match c.op {
        Comparison::Eq => (
            RangeBound::Included(full.clone()),
            RangeBound::Included(full),
        ),
        Comparison::Lt => (open(values), RangeBound::Excluded(full)),
        Comparison::Le => (open(values), RangeBound::Included(full)),
        Comparison::Gt => (RangeBound::Excluded(full), open(values)),
        Comparison::Ge => (RangeBound::Included(full), open(values)),
        Comparison::Ne => return None,
    })
}

fn try_range(op: &Op, indexes: &[RangeIndexSpec], next: &mut usize) -> Option<Op> {
    let (scan, predicates) = filter_chain(op)?;
    // Range scans read the context node's document only.
    let OpKind::IndexScan {
        path, source: None, ..
    } = &scan.kind
    else {
        return None;
    };
    let mut conds = Vec::new();
    for p in &predicates {
        conjuncts(p, &mut conds);
    }
    let (index, spec, (lower, upper)) = indexes
        .iter()
        .enumerate()
        .filter(|(_, s)| s.target == *path)
        .find_map(|(i, s)| bounds(s, &conds).map(|b| (i, s, b)))?;
    let id = *next;
    *next += 1;
    let range = Op::new(
        OpKind::RangeScan {
            id,
            index,
            name: spec.name.clone(),
            lower,
            upper,
            fallback: Box::new(scan.clone()),
        },
        scan.span,
    );
    // The same filters, innermost first, over the range scan; nested
    // paths in the predicates may use indexes too.
    let mut result = range;
    for p in predicates.into_iter().rev() {
        let p = rewrite(p.clone(), indexes, next);
        result = Op::new(
            OpKind::Filter {
                input: Box::new(result),
                predicate: Box::new(p),
            },
            op.span,
        );
    }
    Some(result)
}
