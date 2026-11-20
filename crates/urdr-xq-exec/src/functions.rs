//! Calling functions: declared functions, inline functions (closures),
//! function items, and the built-in functions that take functions as
//! arguments (`fn:for-each`, `fn:fold-left`, `fn:sort` and friends).
//!
//! A call evaluates its arguments, converts each to its parameter's type
//! (function conversion rules: atomization, untyped values cast, numeric
//! and URI promotion), then evaluates the body with only the parameters
//! (and, for an inline function, the variables it closes over) in scope
//! and no focus. Calls nest at most `DynamicContext::max_call_depth`
//! deep; deeper recursion stops the query with `urdr:LIMT0002` instead of
//! overflowing the stack.

use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;

use urdr_xdm::{AtomicType, AtomicValue, FunctionItem, Item, Payload, QName, Sequence};
use urdr_xq_functions::{BuiltinFunction, Namespace};
use urdr_xq_plan::{FunctionRef, InlineFunction, ItemTest, Op, Param, SeqType, Span};
use urdr_xsd_types::NoPrefixes;

use crate::DynamicError;
use crate::eval::{Cx, Env, FunctionContext, R, atomize_all, matches_type, values, xdm_error};

/// What a function item runs. Stored as the body of a [`FunctionItem`].
pub(crate) enum Callable {
    /// A built-in function.
    Builtin(&'static BuiltinFunction),
    /// A declared function, by index into the query's functions.
    User(usize),
    /// An inline function and the local variables it closes over.
    Closure(Arc<InlineFunction>, Env),
}

fn type_error(message: impl Into<String>, span: Span) -> DynamicError {
    DynamicError::w3c("XPTY0004", message, span)
}

fn namespace_uri(ns: Namespace) -> &'static str {
    ns.uri()
}

/// The function item a named function reference gives.
pub(crate) fn reference(r: FunctionRef, cx: &Cx<'_>) -> Item {
    let (callable, name, arity) = match r {
        FunctionRef::Builtin(f, arity) => (
            Callable::Builtin(f),
            QName::new(Some(namespace_uri(f.namespace)), None, f.local),
            arity,
        ),
        FunctionRef::User(i) => {
            let f = &cx.q.functions[i];
            let ns = (!f.name.namespace.is_empty()).then_some(&*f.name.namespace);
            (
                Callable::User(i),
                QName::new(ns, None, &f.name.local),
                f.params.len(),
            )
        }
    };
    Item::Function(FunctionItem::new(Some(name), arity, Arc::new(callable)))
}

/// The function item an inline function expression gives.
pub(crate) fn closure(f: &Arc<InlineFunction>, cx: &Cx<'_>) -> Item {
    Item::Function(FunctionItem::new(
        None,
        f.params.len(),
        Arc::new(Callable::Closure(Arc::clone(f), cx.env.clone())),
    ))
}

/// Applies the function conversion rules for `ty` to `value`.
fn convert(value: Vec<Item>, ty: Option<&SeqType>, what: &str, span: Span) -> R<Vec<Item>> {
    let Some(ty) = ty else {
        return Ok(value);
    };
    let value = match &ty.item {
        Some(ItemTest::Atomic(t)) => atomize_all(Box::new(value.into_iter().map(Ok)), span)?
            .into_iter()
            .map(|a| promote(a, *t, span).map(Item::Atomic))
            .collect::<R<Vec<_>>>()?,
        _ => value,
    };
    if matches_type(&value, ty) {
        Ok(value)
    } else {
        Err(type_error(
            format!("{what} does not match its declared type"),
            span,
        ))
    }
}

/// Casts an untyped value to `target`, and promotes numbers and URIs.
fn promote(a: AtomicValue, target: AtomicType, span: Span) -> R<AtomicValue> {
    let from = a.type_annotation();
    if from.is_subtype_of(target) {
        return Ok(a);
    }
    let cast = |t| urdr_xsd_types::cast(&a, t, &NoPrefixes).map_err(|e| xdm_error(&e, span));
    let numeric_promotion = matches!(target, AtomicType::Double | AtomicType::Float)
        && matches!(
            a.payload(),
            Payload::Integer(_) | Payload::Decimal(_) | Payload::Float(_)
        )
        && !(target == AtomicType::Float && matches!(a.payload(), Payload::Float(_)));
    if (from == AtomicType::UntypedAtomic && target != AtomicType::AnyAtomicType)
        || numeric_promotion
        || (from.is_subtype_of(AtomicType::AnyUri) && target == AtomicType::String)
    {
        cast(target)
    } else {
        Ok(a)
    }
}

/// Evaluates a function body with its parameters bound.
fn invoke_body(
    params: &[Param],
    ret: Option<&SeqType>,
    body: &Op,
    mut env: Env,
    args: Vec<Vec<Item>>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    let _depth = cx.q.enter(span)?;
    for (p, value) in params.iter().zip(args) {
        let value = convert(
            value,
            p.ty.as_ref(),
            &format!("the argument for ${}", p.var.name),
            span,
        )?;
        env = env.bind(p.var.id, Sequence::from(value));
    }
    let inner = Cx {
        q: Rc::clone(&cx.q),
        focus: None,
        env,
    };
    let out = values(body, &inner)?;
    convert(out, ret, "the function result", span)
}

/// Calls the declared function number `i`.
pub(crate) fn call_user(i: usize, args: Vec<Vec<Item>>, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let functions = Arc::clone(&cx.q.functions);
    let f = &functions[i];
    let Some(body) = &f.body else {
        return Err(DynamicError {
            namespace: crate::URDR_NAMESPACE,
            code: "NIMP0001",
            message: format!("the external function {} is not implemented", f.name),
            span,
        });
    };
    invoke_body(
        &f.params,
        f.ret.as_ref(),
        body,
        Env::default(),
        args,
        cx,
        span,
    )
}

/// Calls a function item, map or array with evaluated arguments.
pub(crate) fn apply(f: &Item, args: Vec<Vec<Item>>, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    match f {
        Item::Function(func) => {
            if func.arity() != args.len() {
                return Err(type_error(
                    format!(
                        "the function takes {} argument(s), not {}",
                        func.arity(),
                        args.len()
                    ),
                    span,
                ));
            }
            match func.body().downcast_ref::<Callable>() {
                Some(Callable::Builtin(b)) => builtin(b, args, cx, span),
                Some(Callable::User(i)) => call_user(*i, args, cx, span),
                Some(Callable::Closure(inline, env)) => invoke_body(
                    &inline.params,
                    inline.ret.as_ref(),
                    &inline.body,
                    env.clone(),
                    args,
                    cx,
                    span,
                ),
                None => Err(type_error("this function item cannot be called", span)),
            }
        }
        Item::Map(m) => {
            let key = single_key(args, span)?;
            Ok(m.get(&key)
                .map(|v| v.iter().cloned().collect())
                .unwrap_or_default())
        }
        Item::Array(a) => {
            let key = single_key(args, span)?;
            let index = match key.payload() {
                Payload::Integer(i) => i.to_i64(),
                _ => return Err(type_error("an array index must be an integer", span)),
            };
            index
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| a.get(i))
                .map(|v| v.iter().cloned().collect())
                .ok_or_else(|| {
                    DynamicError::w3c("FOAY0001", "the array index is out of bounds", span)
                })
        }
        _ => Err(type_error(
            "only functions, maps and arrays can be called",
            span,
        )),
    }
}

fn single_key(args: Vec<Vec<Item>>, span: Span) -> R<AtomicValue> {
    let [arg] = <[Vec<Item>; 1]>::try_from(args)
        .map_err(|_| type_error("a map or array takes one argument", span))?;
    let mut atoms = atomize_all(Box::new(arg.into_iter().map(Ok)), span)?;
    match atoms.len() {
        1 => Ok(atoms.remove(0)),
        _ => Err(type_error("the key must be a single atomic value", span)),
    }
}

/// A dynamic function call: `$f(args)`.
pub(crate) fn dynamic_call(function: &Op, args: &[Op], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let mut f = values(function, cx)?;
    if f.len() != 1 {
        return Err(type_error(
            "a dynamic function call needs exactly one function",
            span,
        ));
    }
    let f = f.remove(0);
    let args = args.iter().map(|a| values(a, cx)).collect::<R<Vec<_>>>()?;
    apply(&f, args, cx, span)
}

/// Calls a built-in function with evaluated arguments.
pub(crate) fn builtin(
    f: &BuiltinFunction,
    args: Vec<Vec<Item>>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    if f.namespace == Namespace::Fn
        && let Some(r) = higher_order(f.local, &args, cx, span)
    {
        return r;
    }
    let args: Vec<Sequence> = args.into_iter().map(Sequence::from).collect();
    let out = urdr_xq_functions::builtins::call(f, &args, &FunctionContext(cx.q.ctx))
        .map_err(|e| xdm_error(&e, span))?;
    Ok(out.iter().cloned().collect())
}

fn one_function(v: &[Item], span: Span) -> R<&Item> {
    match v {
        [f @ (Item::Function(_) | Item::Map(_) | Item::Array(_))] => Ok(f),
        _ => Err(type_error("expected a single function item", span)),
    }
}

fn arity_of(f: &Item) -> usize {
    match f {
        Item::Function(f) => f.arity(),
        _ => 1,
    }
}

fn expect_arity(f: &Item, n: usize, span: Span) -> R<()> {
    if arity_of(f) == n {
        Ok(())
    } else {
        Err(type_error(
            format!("the function argument must take {n} argument(s)"),
            span,
        ))
    }
}

fn boolean_result(v: &[Item], span: Span) -> R<bool> {
    match v {
        [Item::Atomic(a)] => match a.payload() {
            Payload::Boolean(b) => Ok(*b),
            _ => Err(type_error("the predicate must return a boolean", span)),
        },
        _ => Err(type_error("the predicate must return one boolean", span)),
    }
}

/// The built-ins that call function items.
fn higher_order(local: &str, args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> Option<R<Vec<Item>>> {
    let r = match local {
        "for-each" => for_each(args, cx, span),
        "filter" => filter(args, cx, span),
        "fold-left" => fold(args, false, cx, span),
        "fold-right" => fold(args, true, cx, span),
        "for-each-pair" => for_each_pair(args, cx, span),
        "sort" => sort(args, cx, span),
        "apply" => apply_array(args, cx, span),
        "function-lookup" => function_lookup(args, cx, span),
        "function-name" => one_function(&args[0], span).map(|f| match f {
            Item::Function(f) => f
                .name()
                .map(|n| vec![Item::Atomic(AtomicValue::qname(n.clone()))])
                .unwrap_or_default(),
            _ => Vec::new(),
        }),
        "function-arity" => one_function(&args[0], span).map(|f| {
            vec![Item::Atomic(AtomicValue::integer(
                i64::try_from(arity_of(f)).unwrap_or(i64::MAX),
            ))]
        }),
        _ => return None,
    };
    Some(r)
}

fn for_each(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let f = one_function(&args[1], span)?;
    expect_arity(f, 1, span)?;
    let mut out = Vec::new();
    for item in &args[0] {
        out.extend(apply(f, vec![vec![item.clone()]], cx, span)?);
    }
    Ok(out)
}

fn filter(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let f = one_function(&args[1], span)?;
    expect_arity(f, 1, span)?;
    let mut out = Vec::new();
    for item in &args[0] {
        if boolean_result(&apply(f, vec![vec![item.clone()]], cx, span)?, span)? {
            out.push(item.clone());
        }
    }
    Ok(out)
}

fn fold(args: &[Vec<Item>], right: bool, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let f = one_function(&args[2], span)?;
    expect_arity(f, 2, span)?;
    let mut acc = args[1].clone();
    if right {
        for item in args[0].iter().rev() {
            acc = apply(f, vec![vec![item.clone()], acc], cx, span)?;
        }
    } else {
        for item in &args[0] {
            acc = apply(f, vec![acc, vec![item.clone()]], cx, span)?;
        }
    }
    Ok(acc)
}

fn for_each_pair(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let f = one_function(&args[2], span)?;
    expect_arity(f, 2, span)?;
    let mut out = Vec::new();
    for (a, b) in args[0].iter().zip(&args[1]) {
        out.extend(apply(f, vec![vec![a.clone()], vec![b.clone()]], cx, span)?);
    }
    Ok(out)
}

fn apply_array(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let f = one_function(&args[0], span)?;
    let [Item::Array(a)] = args[1].as_slice() else {
        return Err(type_error("fn:apply takes an array of arguments", span));
    };
    let call_args: Vec<Vec<Item>> = a
        .members()
        .iter()
        .map(|m| m.iter().cloned().collect())
        .collect();
    if arity_of(f) != call_args.len() {
        return Err(DynamicError::w3c(
            "FOAP0001",
            "the array does not hold one member per argument",
            span,
        ));
    }
    apply(f, call_args, cx, span)
}

fn sort(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    if let Some(c) = args.get(1) {
        let uri = atomize_all(Box::new(c.iter().cloned().map(Ok)), span)?;
        if let Some(u) = uri.first()
            && u.as_str() != Some(urdr_xq_functions::builtins::CODEPOINT_COLLATION)
        {
            return Err(DynamicError::w3c(
                "FOCH0002",
                "only the codepoint collation is supported",
                span,
            ));
        }
    }
    let key_fn = match args.get(2) {
        Some(k) => {
            let f = one_function(k, span)?;
            expect_arity(f, 1, span)?;
            Some(f)
        }
        None => None,
    };
    let mut rows = Vec::with_capacity(args[0].len());
    for item in &args[0] {
        let key = match key_fn {
            Some(f) => apply(f, vec![vec![item.clone()]], cx, span)?,
            None => vec![item.clone()],
        };
        let key = atomize_all(Box::new(key.into_iter().map(Ok)), span)?;
        rows.push((key, item.clone()));
    }
    let tz = cx.q.ctx.implicit_timezone;
    let rows = crate::flwor::try_sort(rows, |(a, _), (b, _)| {
        for (x, y) in a.iter().zip(b) {
            match crate::flwor::compare_keys(&Some(x.clone()), &Some(y.clone()), tz, false)? {
                Ordering::Equal => {}
                o => return Ok(o),
            }
        }
        Ok(a.len().cmp(&b.len()))
    })
    .map_err(|m: String| type_error(format!("sort keys cannot be compared: {m}"), span))?;
    Ok(rows.into_iter().map(|(_, item)| item).collect())
}

fn function_lookup(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let name = match args[0].as_slice() {
        [Item::Atomic(a)] => match a.payload() {
            Payload::QName(q) => q.clone(),
            _ => return Err(type_error("fn:function-lookup takes a QName", span)),
        },
        _ => return Err(type_error("fn:function-lookup takes a QName", span)),
    };
    let arity = match args[1].as_slice() {
        [Item::Atomic(a)] => match a.payload() {
            Payload::Integer(i) => i.to_i64().and_then(|i| usize::try_from(i).ok()),
            _ => None,
        },
        _ => None,
    }
    .ok_or_else(|| type_error("fn:function-lookup takes an arity", span))?;
    let ns = name.namespace().unwrap_or("");
    if let Some(i) = cx.q.functions.iter().position(|f| {
        &*f.name.namespace == ns && &*f.name.local == name.local_name() && f.params.len() == arity
    }) {
        return Ok(vec![reference(FunctionRef::User(i), cx)]);
    }
    let found = urdr_xq_functions::lookup(ns, name.local_name(), urdr_xq_syntax::Version::V4_0)
        .filter(|f| {
            f.accepts(arity)
                && !urdr_xq_functions::builtins::takes_context_item(f, arity)
                && !matches!(f.local, "position" | "last")
        });
    Ok(found
        .map(|f| vec![reference(FunctionRef::Builtin(f, arity), cx)])
        .unwrap_or_default())
}
