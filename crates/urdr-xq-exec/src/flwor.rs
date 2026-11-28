//! FLWOR expressions (XQuery 3.1, section 3.12).
//!
//! The clauses make a stream of tuples: each tuple is a set of variable
//! bindings ([`Env`]). `for`, `let`, `where` and `count` transform the
//! stream one tuple at a time, so a FLWOR whose result is only partly read
//! does only part of the work. `order by` and `group by` must see every
//! tuple first, so they collect the stream; a window clause collects its
//! input sequence.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::iter;

use urdr_collation::Collation;
use urdr_xq_functions::builtins::ordering_with;

use urdr_xdm::{AtomicType, AtomicValue, Item, Payload, Sequence};
use urdr_xq_plan::{Clause, LocalVar, Op, OrderSpec, SeqType, Window, WindowCondition};

use crate::eval::{
    Cx, Env, R, atomize_all, collect, eval, matches_type, may_be_single, same_key, single, truth,
};
use crate::{DynamicError, Items};

/// A stream of tuples.
pub(crate) type Tuples<'a> = Box<dyn Iterator<Item = R<Env>> + 'a>;

/// The tuples the clauses make, in order: the variable bindings each
/// evaluation of the `return` expression sees.
pub(crate) fn tuples<'a>(clauses: &'a [Clause], cx: &Cx<'a>) -> Tuples<'a> {
    let mut tuples: Tuples<'a> = Box::new(iter::once(Ok(cx.env.clone())));
    for c in clauses {
        tuples = clause(c, tuples, cx);
    }
    tuples
}

pub(crate) fn flwor<'a>(clauses: &'a [Clause], ret: &'a Op, cx: Cx<'a>) -> Items<'a> {
    let tuples = tuples(clauses, &cx);
    if !may_be_single(ret) {
        return Box::new(tuples.flat_map(move |t| -> Items<'a> {
            match t {
                Ok(env) => eval(ret, with_env(&cx, env)),
                Err(e) => Box::new(iter::once(Err(e))),
            }
        }));
    }
    Box::new(Returned {
        tuples: tuples.fuse(),
        ret,
        cx,
        rest: None,
    })
}

/// The items of a `return` expression that [`single`] may answer, tuple
/// by tuple.
struct Returned<'a> {
    tuples: iter::Fuse<Tuples<'a>>,
    ret: &'a Op,
    cx: Cx<'a>,
    /// What is left of the current tuple's items, when the expression
    /// gave them as a stream.
    rest: Option<Items<'a>>,
}

impl Iterator for Returned<'_> {
    type Item = R<Item>;

    fn next(&mut self) -> Option<R<Item>> {
        loop {
            if let Some(rest) = &mut self.rest {
                match rest.next() {
                    Some(item) => return Some(item),
                    None => self.rest = None,
                }
            }
            let cx = match self.tuples.next()? {
                Ok(env) => with_env(&self.cx, env),
                Err(e) => return Some(Err(e)),
            };
            // An expression of at most one item, such as `$i + 1`, gives
            // it without making a stream for every tuple.
            match single(self.ret, &cx) {
                Some(Ok(Some(item))) => return Some(Ok(item)),
                Some(Ok(None)) => {}
                Some(Err(e)) => return Some(Err(e)),
                None => self.rest = Some(eval(self.ret, cx)),
            }
        }
    }
}

fn with_env<'a>(cx: &Cx<'a>, env: Env) -> Cx<'a> {
    Cx {
        q: cx.q.clone(),
        focus: cx.focus.clone(),
        env,
        scope: cx.scope.clone(),
        xpath1: cx.xpath1,
        collation: cx.collation.clone(),
    }
}

/// `XPTY0004` for a value of `var`, written at `span`, that does not
/// match the variable's declared type.
fn mismatch(var: &LocalVar, span: urdr_xq_plan::Span) -> DynamicError {
    DynamicError::w3c(
        "XPTY0004",
        format!("the value of {} does not match its declared type", var.name),
        span,
    )
}

/// Checks the value of `var`, written at `span`, against the variable's
/// declared type.
pub(crate) fn check(
    value: &[Item],
    ty: Option<&SeqType>,
    var: &LocalVar,
    span: urdr_xq_plan::Span,
) -> R<()> {
    match ty {
        Some(ty) if !matches_type(value, ty) => Err(mismatch(var, span)),
        _ => Ok(()),
    }
}

fn double(d: f64) -> Sequence {
    Sequence::one(Item::Atomic(AtomicValue::double(d)))
}

fn integer(n: usize) -> Sequence {
    Sequence::one(AtomicValue::integer(i64::try_from(n).unwrap_or(i64::MAX)))
}

/// Binds a window condition's variables for the item at `i`.
fn bind_condition(c: &WindowCondition, items: &[Item], i: usize, mut env: Env) -> Env {
    let at = |j: Option<usize>| {
        j.and_then(|j| items.get(j))
            .map_or_else(Sequence::empty, |item| Sequence::one(item.clone()))
    };
    if let Some(v) = &c.current {
        env = env.bind(v.id, at(Some(i)));
    }
    if let Some(v) = &c.position {
        env = env.bind(v.id, integer(i + 1));
    }
    if let Some(v) = &c.previous {
        env = env.bind(v.id, at(i.checked_sub(1)));
    }
    if let Some(v) = &c.next {
        env = env.bind(v.id, at(Some(i + 1)));
    }
    env
}

/// Whether a window condition holds at `i`; returns the bindings too.
fn holds(c: &WindowCondition, items: &[Item], i: usize, env: &Env, cx: &Cx<'_>) -> R<(bool, Env)> {
    cx.q.ctx.interrupt.check(c.when.span)?;
    let env = bind_condition(c, items, i, env.clone());
    let b = truth(&c.when, &with_env(cx, env.clone()))?;
    Ok((b, env))
}

/// The tuples of a window clause (XQuery 3.1, section 3.12.4), one per
/// window. The input is collected first.
fn windows(w: &Window, env: Env, cx: &Cx<'_>) -> R<Vec<Env>> {
    let Window {
        tumbling,
        var,
        ty,
        input,
        start,
        end,
    } = w;
    let (tumbling, ty, end) = (*tumbling, ty.as_ref(), end.as_ref());
    let (items, _held) = collect(eval(input, with_env(cx, env.clone())), cx.q.ctx, input.span)?;
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let (starts, start_env) = holds(start, &items, i, &env, cx)?;
        if !starts {
            i += 1;
            continue;
        }
        // The window runs from `i` to `last`, with the bindings `bound`.
        let (last, bound) = match end {
            Some((only, e)) => {
                let mut found = None;
                for j in i..items.len() {
                    let (ends, end_env) = holds(e, &items, j, &start_env, cx)?;
                    if ends {
                        found = Some((j, end_env));
                        break;
                    }
                }
                match found {
                    Some(f) => f,
                    None if *only => {
                        if tumbling {
                            break;
                        }
                        i += 1;
                        continue;
                    }
                    None => {
                        let last = items.len() - 1;
                        (last, bind_condition(e, &items, last, start_env))
                    }
                }
            }
            // A tumbling window without an end ends before the next start.
            None => {
                let mut last = items.len() - 1;
                for j in i + 1..items.len() {
                    if holds(start, &items, j, &env, cx)?.0 {
                        last = j - 1;
                        break;
                    }
                }
                (last, start_env)
            }
        };
        let window = items[i..=last].to_vec();
        check(&window, ty, var, input.span)?;
        out.push(bound.bind(var.id, Sequence::from(window)));
        i = if tumbling { last + 1 } else { i + 1 };
    }
    Ok(out)
}

fn clause<'a>(c: &'a Clause, tuples: Tuples<'a>, cx: &Cx<'a>) -> Tuples<'a> {
    let cx = cx.clone();
    match c {
        Clause::For {
            var,
            position,
            score: Some(score),
            allowing_empty,
            ty,
            input,
        } => Box::new(tuples.flat_map(move |t| -> Tuples<'a> {
            // With a score variable the items come with their scores.
            let r = t.and_then(|env| {
                let scored = crate::xqft::item_scores(input, &with_env(&cx, env.clone()))?;
                if *allowing_empty && scored.is_empty() {
                    check(&[], ty.as_ref(), var, input.span)?;
                    let mut env = env.bind(var.id, Sequence::empty());
                    if let Some(p) = position {
                        env = env.bind(p.id, integer(0));
                    }
                    return Ok(vec![env.bind(score.id, double(0.0))]);
                }
                let item_ty = ty.as_ref().map(|t| SeqType {
                    item: t.item.clone(),
                    occurrence: urdr_xq_plan::Occurrence::One,
                });
                scored
                    .into_iter()
                    .enumerate()
                    .map(|(i, (item, s))| {
                        check(
                            std::slice::from_ref(&item),
                            item_ty.as_ref(),
                            var,
                            input.span,
                        )?;
                        let mut env = env.bind(var.id, Sequence::one(item));
                        if let Some(p) = position {
                            env = env.bind(p.id, integer(i + 1));
                        }
                        Ok(env.bind(score.id, double(s)))
                    })
                    .collect::<R<Vec<_>>>()
            });
            match r {
                Ok(v) => Box::new(v.into_iter().map(Ok)),
                Err(e) => Box::new(iter::once(Err(e))),
            }
        })),
        Clause::For {
            var,
            position,
            score: None,
            allowing_empty,
            ty,
            input,
        } => Box::new(tuples.flat_map(move |t| -> Tuples<'a> {
            let env = match t {
                Ok(env) => env,
                Err(e) => return Box::new(iter::once(Err(e))),
            };
            let mut items = eval(input, with_env(&cx, env.clone())).peekable();
            if *allowing_empty && items.peek().is_none() {
                // An empty input still gives one tuple, with the variable
                // bound to the empty sequence and position 0. The
                // declared type must allow the empty sequence.
                if let Err(e) = check(&[], ty.as_ref(), var, input.span) {
                    return Box::new(iter::once(Err(e)));
                }
                let mut env = env.bind(var.id, Sequence::empty());
                if let Some(p) = position {
                    env = env.bind(p.id, integer(0));
                }
                return Box::new(iter::once(Ok(env)));
            }
            let item_ty = ty.as_ref().map(|t| SeqType {
                item: t.item.clone(),
                occurrence: urdr_xq_plan::Occurrence::One,
            });
            let mut seen = 0usize;
            let interrupt = &cx.q.ctx.interrupt;
            Box::new(items.map(move |item| {
                let item = item?;
                // Each tuple is a chance to stop a long-running query.
                interrupt.check(input.span)?;
                seen += 1;
                check(
                    std::slice::from_ref(&item),
                    item_ty.as_ref(),
                    var,
                    input.span,
                )?;
                let mut env = env.bind(var.id, Sequence::one(item));
                if let Some(p) = position {
                    env = env.bind(p.id, integer(seen));
                }
                Ok(env)
            }))
        })),
        Clause::Let { var, ty, value } => Box::new(tuples.map(move |t| {
            let env = t?;
            let inner = with_env(&cx, env.clone());
            // Counted against the memory limit while it is collected. A
            // variable gives the sequence it is bound to, and a value of
            // at most one item comes without a stream and a list.
            let bound = crate::eval::argument(value, &inner)?;
            check(bound.as_slice(), ty.as_ref(), var, value.span)?;
            Ok(env.bind(var.id, bound))
        })),
        Clause::Where(cond) => Box::new(tuples.filter_map(move |t| {
            let env = match t {
                Ok(env) => env,
                Err(e) => return Some(Err(e)),
            };
            match truth(cond, &with_env(&cx, env.clone())) {
                Ok(true) => Some(Ok(env)),
                Ok(false) => None,
                Err(e) => Some(Err(e)),
            }
        })),
        Clause::Window(w) => Box::new(tuples.flat_map(move |t| -> Tuples<'a> {
            let r = t.and_then(|env| windows(w, env, &cx));
            match r {
                Ok(v) => Box::new(v.into_iter().map(Ok)),
                Err(e) => Box::new(iter::once(Err(e))),
            }
        })),
        Clause::Count(var) => {
            let mut n = 0usize;
            Box::new(tuples.map(move |t| {
                let env = t?;
                n += 1;
                Ok(env.bind(var.id, integer(n)))
            }))
        }
        Clause::OrderBy { specs, .. } => match order_by(specs, tuples, &cx) {
            Ok(v) => Box::new(v.into_iter().map(Ok)),
            Err(e) => Box::new(iter::once(Err(e))),
        },
        Clause::GroupBy { keys, others } => match group_by(keys, others, tuples, &cx) {
            Ok(v) => Box::new(v.into_iter().map(Ok)),
            Err(e) => Box::new(iter::once(Err(e))),
        },
    }
}

/// One tuple's sort key: an atomic value or the empty sequence.
type Key = Option<AtomicValue>;

/// The single atomic value of a sort or grouping key; untyped values are
/// compared as strings.
fn key(op: &Op, cx: &Cx<'_>, what: &str) -> R<Key> {
    let mut v = atomize_all(eval(op, cx.clone()), op.span)?;
    if v.len() > 1 {
        return Err(DynamicError::w3c(
            "XPTY0004",
            format!("{what} key has more than one item"),
            op.span,
        ));
    }
    Ok(v.pop().map(|a| {
        if a.type_annotation() == AtomicType::UntypedAtomic {
            AtomicValue::string(a.as_str().unwrap_or_default())
        } else {
            a
        }
    }))
}

fn is_nan(v: &AtomicValue) -> bool {
    match v.payload() {
        Payload::Double(d) => d.is_nan(),
        Payload::Float(f) => f.is_nan(),
        _ => false,
    }
}

/// Orders two keys of one `order by` spec, ascending and with empty
/// least; NaN sorts just above the empty sequence.
pub(crate) fn compare_keys(
    a: &Key,
    b: &Key,
    tz: i16,
    empty_greatest: bool,
    collation: &Collation,
) -> Result<Ordering, String> {
    // Rank: empty, then NaN, then values (empty least); or values, NaN,
    // empty (empty greatest).
    let rank = |k: &Key| match k {
        None => {
            if empty_greatest {
                3
            } else {
                0
            }
        }
        Some(v) if is_nan(v) => {
            if empty_greatest {
                2
            } else {
                1
            }
        }
        Some(_) => {
            if empty_greatest {
                1
            } else {
                2
            }
        }
    };
    let (ra, rb) = (rank(a), rank(b));
    if ra != rb {
        return Ok(ra.cmp(&rb));
    }
    let (Some(x), Some(y)) = (a, b) else {
        return Ok(Ordering::Equal);
    };
    if is_nan(x) {
        return Ok(Ordering::Equal);
    }
    // One answer for each pair: a sort asks about a pair many times over.
    let order = ordering_with(x, y, tz, collation).map_err(|e| e.message().to_owned())?;
    Ok(order.unwrap_or(Ordering::Equal))
}

fn order_by<'a>(specs: &'a [OrderSpec], tuples: Tuples<'a>, cx: &Cx<'a>) -> R<Vec<Env>> {
    let tz = cx.q.ctx.implicit_timezone;
    // The planner resolved each spec's collation (the default included)
    // and checked it.
    let collations: Vec<Collation> = specs
        .iter()
        .map(|s| resolve(s.collation.as_deref(), cx))
        .collect();
    let mut rows: Vec<(Hint, Vec<Key>, Env)> = Vec::new();
    for t in tuples {
        let env = t?;
        let inner = with_env(cx, env.clone());
        let keys = specs
            .iter()
            .map(|s| key(&s.key, &inner, "an order by"))
            .collect::<R<Vec<_>>>()?;
        let hint = match (keys.first(), collations.first()) {
            (Some(first), Some(collation)) => Hint::of(first, collation),
            _ => Hint::None,
        };
        rows.push((hint, keys, env));
    }
    // A stable sort, as `stable order by` requires (and plain `order by`
    // allows).
    let rows = try_sort(rows, |(ha, a, _), (hb, b, _)| {
        // The hints of the first keys sit in the rows themselves. Where
        // they settle the first spec, neither key is read.
        let settled = match ha.order(*hb) {
            Some(Ordering::Equal) => 1,
            Some(o) => {
                let descending = specs.first().is_some_and(|s| s.descending);
                return Ok(if descending { o.reverse() } else { o });
            }
            None => 0,
        };
        for (i, s) in specs.iter().enumerate().skip(settled) {
            match compare_keys(&a[i], &b[i], tz, s.empty_greatest, &collations[i])? {
                Ordering::Equal => {}
                o => return Ok(if s.descending { o.reverse() } else { o }),
            }
        }
        Ok(Ordering::Equal)
    })
    .map_err(|m: String| {
        let span = specs.first().map(|s| s.key.span).unwrap_or_default();
        DynamicError::w3c(
            "XPTY0004",
            format!("{ORDER_KEYS} cannot be compared: {m}"),
            span,
        )
    })?;
    Ok(rows.into_iter().map(|(_, _, env)| env).collect())
}

/// What the first sort key of a tuple says of its order, kept in the
/// tuple's row so that a comparison the hints settle reads neither key.
/// A sort compares each key many times, and each key is somewhere else in
/// memory: going there is most of what a comparison costs.
///
/// A hint is made only for keys whose comparison cannot fail and is a
/// plain order of bytes or numbers, so sorting by hints gives the order
/// and the errors that sorting by the keys gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hint {
    /// The key says nothing short: the keys are compared.
    None,
    /// The first eight bytes of a string compared by code points, the
    /// first byte highest, zeros after a shorter string. UTF-8 orders by
    /// bytes as its code points do.
    Text(u64),
    /// A double that is no NaN, as bits that order as doubles do.
    Double(u64),
    /// An integer of 64 bits, as bits that order as integers do.
    Integer(u64),
}

impl Hint {
    const SIGN: u64 = 1 << 63;

    fn of(key: &Key, collation: &Collation) -> Hint {
        let Some(value) = key else {
            return Hint::None;
        };
        match value.payload() {
            Payload::String(s) if collation.is_codepoint() && stringish(value) => {
                let bytes = s.as_bytes();
                let mut eight = [0; 8];
                let n = bytes.len().min(8);
                eight[..n].copy_from_slice(&bytes[..n]);
                Hint::Text(u64::from_be_bytes(eight))
            }
            Payload::Double(d) if !d.is_nan() => {
                // Adding 0 turns -0 into 0, which it equals.
                let bits = (d + 0.0).to_bits();
                Hint::Double(if bits & Hint::SIGN == 0 {
                    bits | Hint::SIGN
                } else {
                    !bits
                })
            }
            Payload::Integer(i) => match i.to_i64() {
                Some(i) => Hint::Integer(i.cast_unsigned() ^ Hint::SIGN),
                None => Hint::None,
            },
            _ => Hint::None,
        }
    }

    /// How the two keys are ordered, ascending, where the hints say:
    /// numbers always, strings where they differ within eight bytes.
    /// `None` where the keys have to be compared.
    fn order(self, other: Hint) -> Option<Ordering> {
        match (self, other) {
            (Hint::Text(a), Hint::Text(b)) if a != b => Some(a.cmp(&b)),
            (Hint::Double(a), Hint::Double(b)) | (Hint::Integer(a), Hint::Integer(b)) => {
                Some(a.cmp(&b))
            }
            _ => None,
        }
    }
}

/// The start of the message of the `XPTY0004` error for `order by` keys
/// that cannot be compared, which XSLT reports as `XTDE1030` for the
/// sort keys it runs as `order by`.
pub const ORDER_KEYS: &str = "order by keys";

fn group_by<'a>(
    keys: &'a [(LocalVar, Option<std::sync::Arc<str>>)],
    others: &'a [LocalVar],
    tuples: Tuples<'a>,
    cx: &Cx<'a>,
) -> R<Vec<Env>> {
    let tz = cx.q.ctx.implicit_timezone;
    let collations: Vec<Collation> = keys
        .iter()
        .map(|(_, c)| resolve(c.as_deref(), cx))
        .collect();
    // Each group: its key values, the first tuple, and the collected
    // values of the other variables.
    let mut groups: Vec<(Vec<Key>, Env, Vec<Vec<Item>>)> = Vec::new();
    // The groups by a hash of their keys that equal keys share, so a new
    // tuple is compared only with the groups that may match it.
    let mut buckets: HashMap<u64, Vec<usize>> = HashMap::new();
    for t in tuples {
        let env = t?;
        let mut k = Vec::with_capacity(keys.len());
        for (var, _) in keys {
            let value = env.get(var.id).cloned().unwrap_or_default();
            let span = urdr_xq_plan::Span::default();
            let mut atoms = atomize_all(Box::new(value.iter().cloned().map(Ok)), span)?;
            if atoms.len() > 1 {
                return Err(DynamicError::w3c(
                    "XPTY0004",
                    format!("the grouping key {} has more than one item", var.name),
                    span,
                ));
            }
            k.push(atoms.pop());
        }
        let bucket = {
            let mut h = DefaultHasher::new();
            for (a, c) in k.iter().zip(&collations) {
                key_class(a.as_ref(), c).hash(&mut h);
            }
            h.finish()
        };
        let candidates = buckets.entry(bucket).or_default();
        let found = candidates.iter().copied().find(|&i| {
            groups[i]
                .0
                .iter()
                .zip(&k)
                .zip(&collations)
                .all(|((a, b), c)| match (a, b) {
                    (None, None) => true,
                    (Some(a), Some(b)) if !c.is_codepoint() && stringish(a) && stringish(b) => c
                        .equals(
                            a.as_str().unwrap_or_default(),
                            b.as_str().unwrap_or_default(),
                        ),
                    (Some(a), Some(b)) => same_key(a, b, tz),
                    _ => false,
                })
        });
        let values = others
            .iter()
            .map(|v| env.get(v.id).cloned().unwrap_or_default());
        match found {
            Some(i) => {
                for (c, v) in groups[i].2.iter_mut().zip(values) {
                    c.extend(v.iter().cloned());
                }
            }
            None => {
                let collected = values.map(|v| v.iter().cloned().collect()).collect();
                candidates.push(groups.len());
                groups.push((k, env, collected));
            }
        }
    }
    Ok(groups
        .into_iter()
        .map(|(k, mut env, collected)| {
            for ((var, _), value) in keys.iter().zip(k) {
                env = env.bind(var.id, value.map_or_else(Sequence::empty, Sequence::one));
            }
            for (var, value) in others.iter().zip(collected) {
                env = env.bind(var.id, Sequence::from(value));
            }
            env
        })
        .collect())
}

/// A stable merge sort whose comparison may fail. Unlike `sort_by`, an
/// inconsistent comparison (values that cannot all be compared) never
/// panics: the first error ends the sort.
pub(crate) fn try_sort<T, E>(
    v: Vec<T>,
    mut cmp: impl FnMut(&T, &T) -> Result<Ordering, E>,
) -> Result<Vec<T>, E> {
    fn merge_sort<T, E>(
        mut v: Vec<T>,
        cmp: &mut impl FnMut(&T, &T) -> Result<Ordering, E>,
    ) -> Result<Vec<T>, E> {
        if v.len() <= 1 {
            return Ok(v);
        }
        let right = v.split_off(v.len() / 2);
        let left = merge_sort(v, cmp)?;
        let right = merge_sort(right, cmp)?;
        let mut out = Vec::with_capacity(left.len() + right.len());
        let mut l = left.into_iter().peekable();
        let mut r = right.into_iter().peekable();
        while let (Some(a), Some(b)) = (l.peek(), r.peek()) {
            // Take from the left on ties, which keeps the sort stable.
            if cmp(b, a)? == Ordering::Less {
                out.extend(r.next());
            } else {
                out.extend(l.next());
            }
        }
        out.extend(l);
        out.extend(r);
        Ok(out)
    }
    merge_sort(v, &mut cmp)
}

/// A collation the planner checked; the codepoint collation for `None`.
fn resolve(uri: Option<&str>, cx: &Cx<'_>) -> Collation {
    uri.and_then(|u| cx.q.find_collation(u).ok())
        .unwrap_or_else(Collation::codepoint)
}

/// What a grouping key hashes as: equal keys (by [`same_key`], or by a
/// collation) always give the same class, unequal ones may share one.
/// Strings under the codepoint collation hash their text and numbers their
/// value as a double, which is how unlike numeric types compare; every
/// other key falls in one class per kind of value.
#[derive(Hash)]
enum KeyClass<'k> {
    Empty,
    Text(&'k str),
    Number(u64),
    Other(u8),
}

fn key_class<'k>(a: Option<&'k AtomicValue>, c: &Collation) -> KeyClass<'k> {
    let Some(a) = a else {
        return KeyClass::Empty;
    };
    match a.payload() {
        Payload::String(s) if c.is_codepoint() => KeyClass::Text(s),
        Payload::String(_) => KeyClass::Other(0),
        Payload::Integer(_) | Payload::Decimal(_) | Payload::Float(_) | Payload::Double(_) => {
            match urdr_xsd_types::cast(a, AtomicType::Double, &urdr_xsd_types::NoPrefixes)
                .ok()
                .and_then(|d| match d.payload() {
                    Payload::Double(d) => Some(*d),
                    _ => None,
                }) {
                // NaN equals NaN as a key, and adding 0 turns -0 into 0.
                Some(d) if d.is_nan() => KeyClass::Other(1),
                Some(d) => KeyClass::Number((d + 0.0).to_bits()),
                None => KeyClass::Other(1),
            }
        }
        _ => KeyClass::Other(2),
    }
}

fn stringish(a: &AtomicValue) -> bool {
    matches!(
        a.type_annotation().primitive(),
        AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyUri
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use super::*;

    fn keys() -> Vec<Key> {
        let mut keys: Vec<Key> = vec![None];
        let texts = [
            "",
            "a",
            "a\0",
            "ab",
            "abcdefg",
            "abcdefgh",
            "abcdefgh\0",
            "abcdefghi",
            "abcdefgz",
            "B",
            "e\u{301}",
            "\u{e9}",
            "\u{ffff}",
            "\u{10000}",
            "z",
        ];
        keys.extend(texts.iter().map(|t| Some(AtomicValue::string(*t))));
        keys.push(Some(AtomicValue::any_uri("ab")));
        keys.push(Some(AtomicValue::any_uri("b")));
        let doubles = [
            f64::NEG_INFINITY,
            f64::MIN,
            -1.5,
            -5e-324,
            -0.0,
            0.0,
            5e-324,
            1.0,
            1.5,
            f64::MAX,
            f64::INFINITY,
            f64::NAN,
        ];
        keys.extend(doubles.iter().map(|d| Some(AtomicValue::double(*d))));
        let integers = [i64::MIN, -2, -1, 0, 1, 2, i64::MAX];
        keys.extend(integers.iter().map(|i| Some(AtomicValue::integer(*i))));
        keys.push(Some(AtomicValue::integer(u64::MAX)));
        keys.push(Some(AtomicValue::float(1.5)));
        keys.push(Some(AtomicValue::decimal(urdr_xdm::Decimal::from(1_i64))));
        keys
    }

    #[test]
    fn a_hint_orders_two_keys_as_the_keys_do() {
        let codepoint = Collation::codepoint();
        let keys = keys();
        let mut settled = 0;
        for a in &keys {
            for b in &keys {
                let Some(order) = Hint::of(a, &codepoint).order(Hint::of(b, &codepoint)) else {
                    continue;
                };
                settled += 1;
                for empty_greatest in [false, true] {
                    assert_eq!(
                        compare_keys(a, b, 0, empty_greatest, &codepoint),
                        Ok(order),
                        "{a:?} and {b:?}"
                    );
                }
            }
        }
        // Most pairs of strings, and every pair of doubles and of integers.
        assert!(settled > 400, "{settled}");
    }

    #[test]
    fn a_hint_settles_only_what_cannot_fail_or_differ() {
        let codepoint = Collation::codepoint();
        let hint = |k: &Key| Hint::of(k, &codepoint);
        let text = |t: &str| Some(AtomicValue::string(t));
        let double = |d: f64| Some(AtomicValue::double(d));
        let order = |a: &Key, b: &Key| hint(a).order(hint(b));

        assert_eq!(order(&text("a"), &text("b")), Some(Ordering::Less));
        assert_eq!(order(&text("ab"), &text("a")), Some(Ordering::Greater));
        // Equal within eight bytes says nothing, equal strings included.
        assert_eq!(order(&text("abcdefgh1"), &text("abcdefgh2")), None);
        assert_eq!(order(&text("a"), &text("a\0")), None);
        assert_eq!(order(&text("a"), &text("a")), None);
        // Numbers are settled, equal ones too.
        assert_eq!(order(&double(-0.0), &double(0.0)), Some(Ordering::Equal));
        assert_eq!(order(&double(-1.0), &double(-2.0)), Some(Ordering::Greater));
        assert_eq!(order(&double(f64::NAN), &double(1.0)), None);
        let whole = |i: i64| Some(AtomicValue::integer(i));
        assert_eq!(order(&whole(-1), &whole(1)), Some(Ordering::Less));
        assert_eq!(order(&whole(7), &whole(7)), Some(Ordering::Equal));
        // Keys of two kinds, an empty key and an integer beyond 64 bits
        // are left to the comparison, which may fail.
        assert_eq!(order(&text("1"), &double(1.0)), None);
        assert_eq!(order(&whole(1), &double(1.0)), None);
        assert_eq!(order(&None, &text("a")), None);
        assert_eq!(hint(&Some(AtomicValue::integer(u64::MAX))), Hint::None);
        // A collation orders strings its own way.
        let fold = Collation::fold();
        assert_eq!(Hint::of(&text("a"), &fold), Hint::None);
        assert_ne!(Hint::of(&double(1.0), &fold), Hint::None);
    }
}
