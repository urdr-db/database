//! FLWOR expressions (XQuery 3.1, section 3.12).
//!
//! The clauses make a stream of tuples: each tuple is a set of variable
//! bindings ([`Env`]). `for`, `let`, `where` and `count` transform the
//! stream one tuple at a time, so a FLWOR whose result is only partly read
//! does only part of the work. `order by` and `group by` must see every
//! tuple first, so they collect the stream.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::iter;

use urdr_xdm::{AtomicType, AtomicValue, Item, Payload, Sequence};
use urdr_xq_plan::{Clause, Comparison, LocalVar, Op, OrderSpec, SeqType};

use crate::eval::{Cx, Env, R, atomize_all, collect, ebv, eval, matches_type, same_key};
use crate::{DynamicError, Items};

/// A stream of tuples.
type Tuples<'a> = Box<dyn Iterator<Item = R<Env>> + 'a>;

pub(crate) fn flwor<'a>(clauses: &'a [Clause], ret: &'a Op, cx: Cx<'a>) -> Items<'a> {
    let mut tuples: Tuples<'a> = Box::new(iter::once(Ok(cx.env.clone())));
    for c in clauses {
        tuples = clause(c, tuples, &cx);
    }
    Box::new(tuples.flat_map(move |t| -> Items<'a> {
        match t {
            Ok(env) => eval(ret, with_env(&cx, env)),
            Err(e) => Box::new(iter::once(Err(e))),
        }
    }))
}

fn with_env<'a>(cx: &Cx<'a>, env: Env) -> Cx<'a> {
    Cx {
        q: cx.q.clone(),
        focus: cx.focus.clone(),
        env,
    }
}

fn type_mismatch(var: &LocalVar, op: &Op) -> DynamicError {
    DynamicError::w3c(
        "XPTY0004",
        format!("the value of {} does not match its declared type", var.name),
        op.span,
    )
}

fn check(value: &[Item], ty: Option<&SeqType>, var: &LocalVar, op: &Op) -> R<()> {
    match ty {
        Some(ty) if !matches_type(value, ty) => Err(type_mismatch(var, op)),
        _ => Ok(()),
    }
}

fn integer(n: usize) -> Sequence {
    Sequence::one(AtomicValue::integer(i64::try_from(n).unwrap_or(i64::MAX)))
}

fn clause<'a>(c: &'a Clause, tuples: Tuples<'a>, cx: &Cx<'a>) -> Tuples<'a> {
    let cx = cx.clone();
    match c {
        Clause::For {
            var,
            position,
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
                // bound to the empty sequence and position 0.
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
            Box::new(items.map(move |item| {
                let item = item?;
                seen += 1;
                check(std::slice::from_ref(&item), item_ty.as_ref(), var, input)?;
                let mut env = env.bind(var.id, Sequence::one(item));
                if let Some(p) = position {
                    env = env.bind(p.id, integer(seen));
                }
                Ok(env)
            }))
        })),
        Clause::Let { var, ty, value } => Box::new(tuples.map(move |t| {
            let env = t?;
            // Counted against the memory limit while it is collected.
            let (v, _) = collect(
                eval(value, with_env(&cx, env.clone())),
                cx.q.ctx,
                value.span,
            )?;
            check(&v, ty.as_ref(), var, value)?;
            Ok(env.bind(var.id, Sequence::from(v)))
        })),
        Clause::Where(cond) => Box::new(tuples.filter_map(move |t| {
            let env = match t {
                Ok(env) => env,
                Err(e) => return Some(Err(e)),
            };
            match ebv(eval(cond, with_env(&cx, env.clone())), cond.span) {
                Ok(true) => Some(Ok(env)),
                Ok(false) => None,
                Err(e) => Some(Err(e)),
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
fn compare_keys(a: &Key, b: &Key, tz: i16, empty_greatest: bool) -> Result<Ordering, String> {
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
    let lt =
        urdr_xsd_types::compare(x, y, Comparison::Lt, tz).map_err(|e| e.message().to_owned())?;
    if lt {
        return Ok(Ordering::Less);
    }
    let gt =
        urdr_xsd_types::compare(x, y, Comparison::Gt, tz).map_err(|e| e.message().to_owned())?;
    Ok(if gt {
        Ordering::Greater
    } else {
        Ordering::Equal
    })
}

fn order_by<'a>(specs: &'a [OrderSpec], tuples: Tuples<'a>, cx: &Cx<'a>) -> R<Vec<Env>> {
    let tz = cx.q.ctx.implicit_timezone;
    let mut rows: Vec<(Vec<Key>, Env)> = Vec::new();
    for t in tuples {
        let env = t?;
        let inner = with_env(cx, env.clone());
        let keys = specs
            .iter()
            .map(|s| key(&s.key, &inner, "an order by"))
            .collect::<R<Vec<_>>>()?;
        rows.push((keys, env));
    }
    let error: RefCell<Option<String>> = RefCell::new(None);
    // A stable sort, as `stable order by` requires (and plain `order by`
    // allows).
    rows.sort_by(|(a, _), (b, _)| {
        for (i, s) in specs.iter().enumerate() {
            match compare_keys(&a[i], &b[i], tz, s.empty_greatest) {
                Ok(Ordering::Equal) => {}
                Ok(o) => return if s.descending { o.reverse() } else { o },
                Err(m) => {
                    error.borrow_mut().get_or_insert(m);
                    return Ordering::Equal;
                }
            }
        }
        Ordering::Equal
    });
    if let Some(m) = error.into_inner() {
        let span = specs.first().map(|s| s.key.span).unwrap_or_default();
        return Err(DynamicError::w3c(
            "XPTY0004",
            format!("order by keys cannot be compared: {m}"),
            span,
        ));
    }
    Ok(rows.into_iter().map(|(_, env)| env).collect())
}

fn group_by<'a>(
    keys: &'a [(LocalVar, Option<std::sync::Arc<str>>)],
    others: &'a [LocalVar],
    tuples: Tuples<'a>,
    cx: &Cx<'a>,
) -> R<Vec<Env>> {
    let tz = cx.q.ctx.implicit_timezone;
    // Each group: its key values, the first tuple, and the collected
    // values of the other variables.
    let mut groups: Vec<(Vec<Key>, Env, Vec<Vec<Item>>)> = Vec::new();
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
        let found = groups.iter_mut().find(|(gk, _, _)| {
            gk.iter().zip(&k).all(|(a, b)| match (a, b) {
                (None, None) => true,
                (Some(a), Some(b)) => same_key(a, b, tz),
                _ => false,
            })
        });
        let values = others
            .iter()
            .map(|v| env.get(v.id).cloned().unwrap_or_default());
        match found {
            Some((_, _, collected)) => {
                for (c, v) in collected.iter_mut().zip(values) {
                    c.extend(v.iter().cloned());
                }
            }
            None => {
                let collected = values.map(|v| v.iter().cloned().collect()).collect();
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
