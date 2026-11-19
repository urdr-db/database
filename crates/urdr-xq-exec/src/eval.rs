//! The operators.

use std::iter;

use urdr_xdm::{AtomicType, AtomicValue, Item, NodeHandle, NodeKind, Payload};
use urdr_xq_plan::{
    Axis, Comparison, ItemTest, NodeTest, Op, OpKind, SeqType, Span, VarName, VarSource,
};
use urdr_xsd_types::NoPrefixes;

use crate::{DynamicContext, DynamicError, Items, Reservation, axis, item_size};

type R<T> = Result<T, DynamicError>;

/// Collects `items`, counting each against the query's memory limit. The
/// items stay counted while the returned reservation lives.
pub(crate) fn collect(
    items: Items<'_>,
    ctx: &DynamicContext,
    span: Span,
) -> R<(Vec<Item>, Reservation)> {
    let mut held = ctx.interrupt.reserve(0, span)?;
    let mut out = Vec::new();
    for item in items {
        let item = item?;
        held.grow(item_size(&item), span)?;
        out.push(item);
    }
    Ok((out, held))
}

/// Hands out collected items, keeping them counted until it is dropped.
fn held<'a>(items: impl Iterator<Item = Item> + 'a, reservation: Reservation) -> Items<'a> {
    Box::new(items.map(move |i| {
        let _ = &reservation;
        Ok(i)
    }))
}

/// The focus. Position and size join it with `fn:position` and `fn:last` (P1-05).
#[derive(Clone)]
struct Focus {
    item: Item,
}

pub(crate) fn run<'a>(op: &'a Op, ctx: &'a DynamicContext) -> Items<'a> {
    let focus = ctx.context_item.clone().map(|item| Focus { item });
    eval(op, focus, ctx)
}

fn fail<'a>(e: DynamicError) -> Items<'a> {
    Box::new(iter::once(Err(e)))
}

fn one<'a>(item: Item) -> Items<'a> {
    Box::new(iter::once(Ok(item)))
}

fn absent(span: Span) -> DynamicError {
    DynamicError::w3c("XPDY0002", "the context item is absent", span)
}

fn context_node(focus: Option<&Focus>, span: Span) -> R<NodeHandle> {
    match focus.map(|f| &f.item) {
        None => Err(absent(span)),
        Some(Item::Node(n)) => Ok(n.clone()),
        Some(_) => Err(DynamicError::w3c(
            "XPTY0020",
            "the context item of an axis step is not a node",
            span,
        )),
    }
}

fn eval<'a>(op: &'a Op, focus: Option<Focus>, ctx: &'a DynamicContext) -> Items<'a> {
    let span = op.span;
    match &op.kind {
        OpKind::Empty => Box::new(iter::empty()),
        OpKind::Literal(v) => one(Item::Atomic(v.clone())),
        OpKind::Sequence(ops) => {
            Box::new(ops.iter().flat_map(move |o| eval(o, focus.clone(), ctx)))
        }
        OpKind::ContextItem => match focus {
            Some(f) => one(f.item),
            None => fail(absent(span)),
        },
        OpKind::Root => match context_node(focus.as_ref(), span) {
            Ok(n) => {
                let root = n.root();
                if root.kind() == NodeKind::Document {
                    one(Item::Node(root))
                } else {
                    fail(DynamicError::w3c(
                        "XPDY0050",
                        "the root of the context node is not a document node",
                        span,
                    ))
                }
            }
            Err(e) => fail(e),
        },
        OpKind::IndexScan { id, fallback, .. } | OpKind::RangeScan { id, fallback, .. } => {
            let root = match context_node(focus.as_ref(), span) {
                Ok(n) => n.root(),
                Err(e) => return fail(e),
            };
            if root.kind() == NodeKind::Document
                && let Some(index) = &ctx.index
                && let Some(nodes) = index.scan(*id, &root)
            {
                // Scanned nodes are visited nodes too: each is a chance to stop.
                return Box::new(
                    nodes.map(move |n| ctx.interrupt.check(span).map(|()| Item::Node(n))),
                );
            }
            eval(fallback, focus, ctx)
        }
        OpKind::AxisStep {
            axis,
            test,
            predicates,
        } => match context_node(focus.as_ref(), span) {
            Ok(n) => axis_step(&n, *axis, test, predicates, ctx, span),
            Err(e) => fail(e),
        },
        OpKind::Path { input, step } => path(input, step, focus, ctx, span),
        OpKind::Filter { input, predicate } => filter(eval(input, focus, ctx), predicate, ctx),
        OpKind::GeneralComparison { op: c, lhs, rhs } => {
            boolean(general_comparison(*c, lhs, rhs, focus, ctx, span))
        }
        OpKind::ValueComparison { op: c, lhs, rhs } => {
            match value_comparison(*c, lhs, rhs, focus, ctx, span) {
                Ok(Some(b)) => one(Item::Atomic(AtomicValue::boolean(b))),
                Ok(None) => Box::new(iter::empty()),
                Err(e) => fail(e),
            }
        }
        OpKind::And(a, b) => boolean(ebv(eval(a, focus.clone(), ctx), a.span).and_then(|x| {
            if x {
                ebv(eval(b, focus, ctx), b.span)
            } else {
                Ok(false)
            }
        })),
        OpKind::Or(a, b) => boolean(ebv(eval(a, focus.clone(), ctx), a.span).and_then(|x| {
            if x {
                Ok(true)
            } else {
                ebv(eval(b, focus, ctx), b.span)
            }
        })),
        OpKind::Variable { name, source } => match variable(name, source, ctx, span) {
            Ok(items) => Box::new(items.into_iter().map(Ok)),
            Err(e) => fail(e),
        },
    }
}

/// The value of a global variable. Initializers and defaults run with the
/// initial context item as focus; they are deterministic, so evaluating
/// them at each reference gives the same value.
fn variable(name: &VarName, source: &VarSource, ctx: &DynamicContext, span: Span) -> R<Vec<Item>> {
    let (ty, value) = match source {
        VarSource::External { ty, default } => match (ctx.variables.get(name), default) {
            (Some(v), _) => (ty, v.iter().cloned().collect()),
            (None, Some(d)) => (ty, collect(run(d, ctx), ctx, span)?.0),
            (None, None) => {
                return Err(DynamicError::w3c(
                    "XPDY0002",
                    format!("no value was supplied for the external variable {name}"),
                    span,
                ));
            }
        },
        VarSource::Declared { ty, value } => (ty, collect(run(value, ctx), ctx, span)?.0),
    };
    if let Some(ty) = ty {
        if !matches_type(&value, ty) {
            return Err(DynamicError::w3c(
                "XPTY0004",
                format!("the value of {name} does not match its declared type"),
                span,
            ));
        }
    }
    Ok(value)
}

/// SequenceType matching.
fn matches_type(items: &[Item], ty: &SeqType) -> bool {
    let Some(test) = &ty.item else {
        return items.is_empty();
    };
    ty.occurrence.allows(items.len()) && items.iter().all(|i| matches_item(i, test))
}

fn matches_item(item: &Item, test: &ItemTest) -> bool {
    match (test, item) {
        (ItemTest::Any, _) => true,
        (ItemTest::Atomic(t), Item::Atomic(a)) => a.type_annotation().is_subtype_of(*t),
        (ItemTest::Node(t), Item::Node(n)) => matches(n, t),
        (ItemTest::AnyMap, Item::Map(_)) | (ItemTest::AnyArray, Item::Array(_)) => true,
        // Maps and arrays are functions too.
        (ItemTest::AnyFunction, i) => i.is_function(),
        _ => false,
    }
}

fn boolean<'a>(r: R<bool>) -> Items<'a> {
    match r {
        Ok(b) => one(Item::Atomic(AtomicValue::boolean(b))),
        Err(e) => fail(e),
    }
}

fn matches(node: &NodeHandle, test: &NodeTest) -> bool {
    match test {
        NodeTest::AnyKind => true,
        NodeTest::Kind(k) => node.kind() == *k,
        NodeTest::Pi(target) => {
            node.kind() == NodeKind::ProcessingInstruction
                && node.name().is_some_and(|n| n.local_name() == &**target)
        }
        NodeTest::Name {
            kind,
            namespace,
            local,
        } => {
            if node.kind() != *kind {
                return false;
            }
            let Some(name) = node.name() else {
                return false;
            };
            local.as_deref().is_none_or(|l| l == name.local_name())
                && namespace
                    .as_deref()
                    .is_none_or(|ns| ns == name.namespace().unwrap_or(""))
        }
    }
}

fn axis_step<'a>(
    node: &NodeHandle,
    ax: Axis,
    test: &'a NodeTest,
    predicates: &'a [Op],
    ctx: &'a DynamicContext,
    span: Span,
) -> Items<'a> {
    // Every node visited is a chance to stop: a cancelled or timed-out
    // query ends here, whatever operator is pulling.
    let mut items: Items<'a> = Box::new(
        axis::axis(node, ax)
            .map(move |n| ctx.interrupt.check(span).map(|()| n))
            .filter(move |r| r.as_ref().is_ok_and(|n| matches(n, test)) || r.is_err())
            .map(|r| r.map(Item::Node)),
    );
    for p in predicates {
        items = filter(items, p, ctx);
    }
    if ax.is_reverse() {
        // Predicates number reverse axes backwards; results are in document order.
        match collect(items, ctx, span) {
            Ok((mut v, reservation)) => {
                v.reverse();
                held(v.into_iter(), reservation)
            }
            Err(e) => fail(e),
        }
    } else {
        items
    }
}

/// Whether evaluating `step` from a single node gives results that are
/// already in document order without duplicates.
fn streams(input: &Op, step: &Op) -> bool {
    let single = matches!(input.kind, OpKind::Root | OpKind::ContextItem);
    let forward = matches!(&step.kind, OpKind::AxisStep { axis, .. } if !axis.is_reverse());
    single && forward
}

fn path<'a>(
    input: &'a Op,
    step: &'a Op,
    focus: Option<Focus>,
    ctx: &'a DynamicContext,
    span: Span,
) -> Items<'a> {
    let inputs = eval(input, focus, ctx);
    let results = inputs.flat_map(move |r| -> Items<'a> {
        match r {
            Ok(item @ Item::Node(_)) => eval(step, Some(Focus { item }), ctx),
            Ok(_) => fail(DynamicError::w3c(
                "XPTY0019",
                "the left side of '/' contains an item that is not a node",
                span,
            )),
            Err(e) => fail(e),
        }
    });
    if streams(input, step) {
        return Box::new(results);
    }
    // Node results must come out in document order without duplicates.
    let (items, reservation) = match collect(Box::new(results), ctx, span) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let nodes = items.iter().filter(|i| matches!(i, Item::Node(_))).count();
    if nodes == 0 {
        return held(items.into_iter(), reservation);
    }
    if nodes != items.len() {
        return fail(DynamicError::w3c(
            "XPTY0018",
            "the last step of a path returns both nodes and other items",
            step.span,
        ));
    }
    let mut nodes: Vec<NodeHandle> = items
        .into_iter()
        .filter_map(|i| match i {
            Item::Node(n) => Some(n),
            _ => None,
        })
        .collect();
    nodes.sort();
    nodes.dedup();
    held(nodes.into_iter().map(Item::Node), reservation)
}

/// A positional predicate written as an integer literal: `[3]`.
fn literal_position(p: &Op) -> Option<usize> {
    match &p.kind {
        OpKind::Literal(v) => match v.payload() {
            Payload::Integer(i) => i.to_string().parse().ok(),
            _ => None,
        },
        _ => None,
    }
}

fn filter<'a>(items: Items<'a>, predicate: &'a Op, ctx: &'a DynamicContext) -> Items<'a> {
    if let Some(k) = literal_position(predicate) {
        // Stop pulling input once position k has been seen.
        if k == 0 {
            return Box::new(iter::empty());
        }
        return Box::new(items.skip(k - 1).take(1));
    }
    let mut position = 0;
    Box::new(items.filter_map(move |r| {
        let item = match r {
            Ok(i) => i,
            Err(e) => return Some(Err(e)),
        };
        position += 1;
        let focus = Focus { item: item.clone() };
        match predicate_truth(eval(predicate, Some(focus), ctx), position, predicate.span) {
            Ok(true) => Some(Ok(item)),
            Ok(false) => None,
            Err(e) => Some(Err(e)),
        }
    }))
}

fn numeric_value(v: &AtomicValue) -> Option<f64> {
    match v.payload() {
        Payload::Integer(_) | Payload::Decimal(_) | Payload::Float(_) | Payload::Double(_) => {
            urdr_xsd_types::cast(v, AtomicType::Double, &NoPrefixes)
                .ok()
                .and_then(|d| match d.payload() {
                    Payload::Double(d) => Some(*d),
                    _ => None,
                })
        }
        _ => None,
    }
}

/// A predicate's value: a single number selects by position, anything else
/// by its effective boolean value.
fn predicate_truth(mut items: Items<'_>, position: usize, span: Span) -> R<bool> {
    let first = match items.next() {
        None => return Ok(false),
        Some(r) => r?,
    };
    if let Item::Atomic(a) = &first
        && let Some(n) = numeric_value(a)
    {
        if items.next().is_some() {
            return Err(ebv_error(span));
        }
        #[allow(clippy::cast_precision_loss)] // Positions beyond 2^53 are unreachable.
        return Ok(n == position as f64);
    }
    ebv(Box::new(iter::once(Ok(first)).chain(items)), span)
}

fn ebv_error(span: Span) -> DynamicError {
    DynamicError::w3c(
        "FORG0006",
        "the effective boolean value is not defined for this sequence",
        span,
    )
}

/// The effective boolean value of a sequence (XPath 3.1, section 2.4.3).
fn ebv(mut items: Items<'_>, span: Span) -> R<bool> {
    let first = match items.next() {
        None => return Ok(false),
        Some(r) => r?,
    };
    let a = match first {
        Item::Node(_) => return Ok(true),
        Item::Atomic(a) => a,
        _ => return Err(ebv_error(span)),
    };
    if items.next().is_some() {
        return Err(ebv_error(span));
    }
    match a.payload() {
        Payload::Boolean(b) => Ok(*b),
        Payload::String(s) => Ok(!s.is_empty()),
        _ => match numeric_value(&a) {
            Some(n) => Ok(n != 0.0 && !n.is_nan()),
            None => Err(ebv_error(span)),
        },
    }
}

/// Atomizes one item. Nodes of untyped trees give `xs:untypedAtomic`.
fn atomize(item: Item, out: &mut Vec<AtomicValue>, span: Span) -> R<()> {
    match item {
        Item::Atomic(a) => out.push(a),
        Item::Node(n) => out.push(AtomicValue::untyped(n.string_value())),
        Item::Array(a) => {
            for member in a.members() {
                for i in member.iter() {
                    atomize(i.clone(), out, span)?;
                }
            }
        }
        Item::Map(_) | Item::Function(_) => {
            return Err(DynamicError::w3c(
                "FOTY0013",
                "a function item or map cannot be atomized",
                span,
            ));
        }
    }
    Ok(())
}

pub(crate) fn atomize_all(items: Items<'_>, span: Span) -> R<Vec<AtomicValue>> {
    let mut out = Vec::new();
    for i in items {
        atomize(i?, &mut out, span)?;
    }
    Ok(out)
}

fn is_untyped(a: &AtomicValue) -> bool {
    a.type_annotation() == AtomicType::UntypedAtomic
}

fn is_stringish(a: &AtomicValue) -> bool {
    matches!(
        a.type_annotation().primitive(),
        AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyUri
    )
}

/// Converts an `xs:untypedAtomic` operand of a general comparison to the
/// type it is compared with (XPath 3.1, section 3.7.2).
fn convert_untyped(a: &AtomicValue, other: &AtomicValue, span: Span) -> R<AtomicValue> {
    if !is_untyped(a) || is_stringish(other) {
        return Ok(a.clone());
    }
    let target = if other.is_numeric() {
        AtomicType::Double
    } else {
        other.type_annotation().primitive()
    };
    urdr_xsd_types::cast(a, target, &NoPrefixes).map_err(|e| DynamicError::from_xdm(&e, span))
}

fn compare(
    a: &AtomicValue,
    b: &AtomicValue,
    c: Comparison,
    ctx: &DynamicContext,
    span: Span,
) -> R<bool> {
    urdr_xsd_types::compare(a, b, c, ctx.implicit_timezone)
        .map_err(|e| DynamicError::from_xdm(&e, span))
}

fn general_comparison(
    c: Comparison,
    lhs: &Op,
    rhs: &Op,
    focus: Option<Focus>,
    ctx: &DynamicContext,
    span: Span,
) -> R<bool> {
    let right = atomize_all(eval(rhs, focus.clone(), ctx), rhs.span)?;
    if right.is_empty() {
        return Ok(false);
    }
    // The left side streams, so the first match ends the comparison.
    for item in eval(lhs, focus, ctx) {
        let mut left = Vec::new();
        atomize(item?, &mut left, lhs.span)?;
        for l in &left {
            for r in &right {
                let l2 = convert_untyped(l, r, span)?;
                let r2 = convert_untyped(r, l, span)?;
                if compare(&l2, &r2, c, ctx, span)? {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn single_atom(items: Items<'_>, span: Span) -> R<Option<AtomicValue>> {
    let mut v = atomize_all(items, span)?;
    match v.len() {
        0 => Ok(None),
        1 => Ok(v.pop()),
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            "a value comparison operand has more than one item",
            span,
        )),
    }
}

fn value_comparison(
    c: Comparison,
    lhs: &Op,
    rhs: &Op,
    focus: Option<Focus>,
    ctx: &DynamicContext,
    span: Span,
) -> R<Option<bool>> {
    let Some(l) = single_atom(eval(lhs, focus.clone(), ctx), lhs.span)? else {
        return Ok(None);
    };
    let Some(r) = single_atom(eval(rhs, focus, ctx), rhs.span)? else {
        return Ok(None);
    };
    // Untyped operands of value comparisons are compared as strings.
    let as_string = |a: AtomicValue| {
        if is_untyped(&a) {
            AtomicValue::string(a.as_str().unwrap_or_default())
        } else {
            a
        }
    };
    compare(&as_string(l), &as_string(r), c, ctx, span).map(Some)
}
