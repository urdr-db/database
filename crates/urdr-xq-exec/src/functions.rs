//! Calling functions: declared functions, inline functions (closures),
//! function items, and the built-in functions that take functions as
//! arguments (`fn:for-each`, `fn:fold-left`, `fn:sort` and friends).
//!
//! A call evaluates its arguments, converts each to its parameter's type
//! (function conversion rules: atomization, untyped values cast, numeric
//! and URI promotion), then evaluates the body with only the parameters
//! (and, for an inline function, the variables it closes over) in scope
//! and no focus. Calls nest as deeply as the stack of a thread that has
//! said how much it has allows (`set_thread_stack`), or else at most
//! `DynamicContext::max_call_depth` deep; deeper recursion stops the
//! query with `urdr:LIMT0002` instead of overflowing the stack.

use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;

use urdr_xdm::{
    AtomicType, AtomicValue, FunctionItem, Item, Payload, QName, SentItem, Sequence, XdmArray,
    XdmMap,
};
use urdr_xq_functions::{BuiltinFunction, Namespace};
use urdr_xq_plan::{FunctionRef, InlineFunction, ItemTest, LookupKey, Op, Param, SeqType, Span};
use urdr_xsd_types::NoPrefixes;

use crate::DynamicError;
use crate::eval::Focus;
use crate::eval::Home;

const XS: &str = "http://www.w3.org/2001/XMLSchema";
use crate::eval::{
    Cx, Env, FunctionContext, R, atomize_all, eval, matches_type, may_be_single, single, values,
    xdm_error,
};

/// The parameter types and result type of a function item.
pub(crate) type Signature = (Vec<SeqType>, SeqType);

/// The signature of a declared or inline function: undeclared types are
/// `item()*`.
pub(crate) fn declared_signature(params: &[Param], ret: Option<&SeqType>) -> Signature {
    (
        params
            .iter()
            .map(|p| p.ty.clone().unwrap_or_else(urdr_xq_plan::any_sequence))
            .collect(),
        ret.cloned().unwrap_or_else(urdr_xq_plan::any_sequence),
    )
}

/// The signature of a function item (XPath 3.1, section 2.8.1): what its
/// parameters accept and what it returns. A built-in function has the
/// types *Functions and Operators* gives it, a partial application those
/// of the parameters left open.
pub(crate) fn signature(f: &FunctionItem) -> Signature {
    let any = || {
        (
            vec![urdr_xq_plan::any_sequence(); f.arity()],
            urdr_xq_plan::any_sequence(),
        )
    };
    let builtin = |b: &BuiltinFunction| {
        let Some((params, ret)) = urdr_xq_functions::types::types(b, f.arity()) else {
            return any();
        };
        let parsed = params
            .iter()
            .map(|p| urdr_xq_plan::parse_seq_type(p))
            .collect::<Option<Vec<_>>>()
            .zip(urdr_xq_plan::parse_seq_type(ret));
        parsed.unwrap_or_else(any)
    };
    let optional = |t: AtomicType, occurrence| SeqType {
        item: Some(ItemTest::Atomic(t)),
        occurrence,
    };
    match f.body().downcast_ref::<Callable>() {
        Some(Callable::Builtin(b) | Callable::Focused(b, ..)) => builtin(b),
        Some(Callable::User(_, _, sig) | Callable::Coerced(_, sig)) => (**sig).clone(),
        Some(Callable::Closure(inline, ..)) => {
            declared_signature(&inline.params, inline.ret.as_ref())
        }
        Some(Callable::Partial(base, fixed)) => {
            let Item::Function(base) = base else {
                return any();
            };
            let (params, ret) = signature(base);
            let open = params
                .into_iter()
                .zip(fixed)
                .filter(|(_, a)| a.is_none())
                .map(|(p, _)| p)
                .collect();
            (open, ret)
        }
        Some(Callable::ListConstructor(t)) => (
            vec![optional(
                AtomicType::AnyAtomicType,
                urdr_xq_plan::Occurrence::Optional,
            )],
            optional(*t, urdr_xq_plan::Occurrence::ZeroOrMore),
        ),
        Some(Callable::ErrorConstructor) => (
            vec![optional(
                AtomicType::AnyAtomicType,
                urdr_xq_plan::Occurrence::Optional,
            )],
            SeqType {
                item: Some(ItemTest::Error),
                occurrence: urdr_xq_plan::Occurrence::Optional,
            },
        ),
        Some(Callable::Constructor(t)) => (
            vec![optional(
                AtomicType::AnyAtomicType,
                urdr_xq_plan::Occurrence::Optional,
            )],
            optional(*t, urdr_xq_plan::Occurrence::Optional),
        ),
        Some(Callable::SchemaConstructor(t)) => t.constructor_signature(),
        // The record fn:random-number-generator returns (Functions and
        // Operators 3.1, section 17.3).
        Some(Callable::RandomNext(_)) => (
            Vec::new(),
            urdr_xq_plan::parse_seq_type("map(xs:string, item())").unwrap_or_else(|| any().1),
        ),
        _ => any(),
    }
}

/// What a function item runs. Stored as the body of a [`FunctionItem`].
pub(crate) enum Callable {
    /// A built-in function.
    Builtin(&'static BuiltinFunction),
    /// A declared function: the program it belongs to and its index into
    /// that program's functions, and its signature. It can be called in
    /// its own run, and from another one while its run is kept
    /// ([`crate::evaluate_kept`]).
    User(Home, usize, Arc<Signature>),
    /// An inline function, the local variables it closes over, and the
    /// program it was made in. In another run it can be called while its
    /// own is kept ([`crate::evaluate_kept`]), and otherwise if it needs
    /// nothing of its program ([`needs_program`], found out on the first
    /// such call and kept here).
    Closure(Arc<InlineFunction>, Env, Home, std::sync::OnceLock<bool>),
    /// A partial application: the function and its fixed arguments,
    /// `None` where a placeholder takes the next call argument.
    Partial(Item, Vec<Option<Vec<Item>>>),
    /// A built-in function that reads the focus or the static context
    /// (`urdr_xq_functions::builtins::keeps_context`), with the focus
    /// (`None`: absent) and the module scope where the function item was
    /// made.
    Focused(
        &'static BuiltinFunction,
        Option<Focus>,
        Option<Arc<urdr_xq_plan::StaticScope>>,
    ),
    /// The constructor function of an atomic type.
    Constructor(AtomicType),
    /// `xs:error#1`, which accepts only the empty sequence.
    ErrorConstructor,
    /// A function item coerced to a function type: calls convert the
    /// arguments and the result to the signature's types.
    Coerced(Item, Arc<Signature>),
    /// The constructor function of a built-in list type, by its item type.
    ListConstructor(AtomicType),
    /// The constructor function of a simple type of the in-scope schema
    /// definitions.
    SchemaConstructor(urdr_xq_plan::SchemaTypeRef),
    /// The `next` function of a random number generator, with its state.
    RandomNext(u64),
    /// The `permute` function of a random number generator, with its
    /// state.
    RandomPermute(u64),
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
        // Where the host has more than one set of documents
        // (`DynamicContext::document_sets`), a function that reads one
        // by URI reads the set of the code that made the function item,
        // wherever it is called: the item keeps that static context.
        FunctionRef::Builtin(f, arity)
            if !cx.q.ctx.document_sets.is_empty()
                && cx.scope.is_some()
                && f.namespace == Namespace::Fn
                && matches!(
                    f.local,
                    "doc" | "doc-available" | "collection" | "uri-collection"
                ) =>
        {
            (
                Callable::Focused(f, cx.focus.clone(), cx.scope.clone()),
                QName::new(Some(namespace_uri(f.namespace)), None, f.local),
                arity,
            )
        }
        FunctionRef::Builtin(f, arity) => (
            Callable::Builtin(f),
            QName::new(Some(namespace_uri(f.namespace)), None, f.local),
            arity,
        ),
        FunctionRef::Focused(f, arity) => (
            Callable::Focused(f, cx.focus.clone(), cx.scope.clone()),
            QName::new(Some(namespace_uri(f.namespace)), None, f.local),
            arity,
        ),
        FunctionRef::Constructor(t) => (
            Callable::Constructor(t),
            QName::new(Some(XS), Some("xs"), t.local_name()),
            1,
        ),
        FunctionRef::ErrorConstructor => (
            Callable::ErrorConstructor,
            QName::new(Some(XS), Some("xs"), "error"),
            1,
        ),
        FunctionRef::ListConstructor(t) => (
            Callable::ListConstructor(t),
            QName::new(
                Some(XS),
                Some("xs"),
                urdr_xq_plan::list_type_name(t).unwrap_or_default(),
            ),
            1,
        ),
        FunctionRef::SchemaConstructor(t, name) => (Callable::SchemaConstructor(t), name, 1),
        FunctionRef::User(i) => {
            let f = &cx.q.functions[i];
            let ns = (!f.name.namespace.is_empty()).then_some(&*f.name.namespace);
            (
                Callable::User(
                    Home::of(cx),
                    i,
                    Arc::new(declared_signature(&f.params, f.ret.as_ref())),
                ),
                QName::new(ns, None, &f.name.local),
                f.params.len(),
            )
        }
    };
    Item::Function(FunctionItem::new(Some(name), arity, Rc::new(callable)))
}

/// The function item an inline function expression gives.
pub(crate) fn closure(f: &Arc<InlineFunction>, cx: &Cx<'_>) -> Item {
    Item::Function(FunctionItem::new(
        None,
        f.params.len(),
        Rc::new(Callable::Closure(
            Arc::clone(f),
            cx.env.clone(),
            Home::of(cx),
            std::sync::OnceLock::new(),
        )),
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
        // An untyped value is cast to a schema-defined type, except to a
        // namespace-sensitive one (XPTY0117).
        Some(ItemTest::Schema(t)) => atomize_all(Box::new(value.into_iter().map(Ok)), span)?
            .into_iter()
            .map(|a| {
                if a.type_annotation() != AtomicType::UntypedAtomic {
                    return Ok(vec![a]);
                }
                if t.is_namespace_sensitive() {
                    return Err(DynamicError::w3c(
                        "XPTY0117",
                        format!("an untyped value cannot become a value of {t}"),
                        span,
                    ));
                }
                t.cast(&a, &urdr_xsd_types::NoPrefixes)
                    .map_err(|(code, message)| DynamicError::w3c(code, message, span))
            })
            .collect::<R<Vec<_>>>()?
            .into_iter()
            .flatten()
            .map(Item::Atomic)
            .collect(),
        // An untyped value becomes the first member type, xs:double.
        Some(ItemTest::Numeric) => atomize_all(Box::new(value.into_iter().map(Ok)), span)?
            .into_iter()
            .map(|a| {
                if a.type_annotation() == AtomicType::UntypedAtomic {
                    promote(a, AtomicType::Double, span)
                } else {
                    Ok(a)
                }
            })
            .map(|r| r.map(Item::Atomic))
            .collect::<R<Vec<_>>>()?,
        // Function coercion (XPath 3.1, section 3.1.5.3): a function item
        // passed where a typed function is expected needs the right arity;
        // its arguments and result are converted to the expected types
        // when it is called. Maps and arrays are passed as they are.
        Some(ItemTest::Function { params, ret })
            if ty.occurrence.allows(value.len())
                && value.iter().all(|i| match i {
                    Item::Function(f) => f.arity() == params.len(),
                    Item::Map(_) | Item::Array(_) => params.len() == 1,
                    _ => false,
                }) =>
        {
            return Ok(value
                .into_iter()
                .map(|i| match i {
                    Item::Function(f) => Item::Function(coerce(f, params, ret)),
                    other => other,
                })
                .collect());
        }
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

/// `f` coerced to `function(params) as ret`, unless its own signature
/// already fits.
fn coerce(f: FunctionItem, params: &[SeqType], ret: &SeqType) -> FunctionItem {
    let (own_params, own_ret) = signature(&f);
    let fits = params
        .iter()
        .zip(&own_params)
        .all(|(t, p)| urdr_xq_plan::is_subtype(t, p))
        && urdr_xq_plan::is_subtype(&own_ret, ret);
    if fits {
        return f;
    }
    let name = f.name().cloned();
    let arity = f.arity();
    FunctionItem::new(
        name,
        arity,
        Rc::new(Callable::Coerced(
            Item::Function(f),
            Arc::new((params.to_vec(), ret.clone())),
        )),
    )
}

/// Casts an untyped value to `target`, and promotes numbers and URIs.
fn promote(a: AtomicValue, target: AtomicType, span: Span) -> R<AtomicValue> {
    let from = a.type_annotation();
    if from.is_subtype_of(target) {
        return Ok(a);
    }
    let cast = |t| urdr_xsd_types::cast(&a, t, &NoPrefixes).map_err(|e| xdm_error(&e, span));
    // A namespace-sensitive type needs prefixes that an untyped value
    // cannot supply (XPath 3.1, section 3.1.5.2).
    if from == AtomicType::UntypedAtomic
        && (target.is_subtype_of(AtomicType::QName) || target.is_subtype_of(AtomicType::Notation))
    {
        return Err(DynamicError::w3c(
            "XPTY0117",
            "an untyped value cannot be converted to a namespace-sensitive type",
            span,
        ));
    }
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

/// XQuery 1.0 has no `XPTY0117`: an untyped value that cannot become a
/// namespace-sensitive argument is an ordinary type error (`XPTY0004`).
fn older_conversion_error(mut e: DynamicError, cx: &Cx<'_>) -> DynamicError {
    if cx.q.ctx.version < urdr_xq_syntax::Version::V3_0
        && e.raised.is_none()
        && e.namespace == crate::ERR_NAMESPACE
        && e.code == "XPTY0117"
    {
        e.code = "XPTY0004";
    }
    e
}

/// What a call gives: at most one item, computed without a list, or a
/// list of items.
pub(crate) enum Returned {
    /// The one item, or the empty sequence.
    Single(Option<Item>),
    /// Any number of items.
    List(Vec<Item>),
}

impl Returned {
    /// The items as a list.
    pub(crate) fn into_vec(self) -> Vec<Item> {
        match self {
            Returned::Single(None) => Vec::new(),
            Returned::Single(Some(item)) => vec![item],
            Returned::List(items) => items,
        }
    }
}

/// Whether the function conversion rules for `ty` give back this one item
/// as it is: [`convert`] would atomize, promote and check to no effect.
/// `false` says only that `convert` must be asked.
fn fits_as_it_is(item: &Item, ty: &SeqType) -> bool {
    match (&ty.item, item) {
        (Some(ItemTest::Atomic(t)), Item::Atomic(a)) => {
            ty.occurrence.allows(1) && a.type_annotation().is_subtype_of(*t)
        }
        (Some(ItemTest::Numeric), Item::Atomic(a)) => ty.occurrence.allows(1) && a.is_numeric(),
        _ => keeps_items(Some(ty)) && matches_type(std::slice::from_ref(item), ty),
    }
}

/// The variables of a function body: `env` and each parameter bound to
/// its argument, converted to the declared type (XQuery 3.1, section
/// 3.1.5.2).
#[inline(always)]
fn bind_parameters(
    params: &[Param],
    mut env: Env,
    args: Vec<Sequence>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Env> {
    for (p, value) in params.iter().zip(args) {
        env = env.bind(p.var.id, parameter(p, value, cx, span)?);
    }
    Ok(env)
}

/// The argument `value` as the value of parameter `p`: converted to the
/// declared type by the function conversion rules.
///
/// What most calls pass, a value for a parameter without a type or one
/// value of the declared type already, is decided in the caller's own
/// code; the rest is [`parameter_converted`].
#[inline(always)]
pub(crate) fn parameter(p: &Param, value: Sequence, cx: &Cx<'_>, span: Span) -> R<Sequence> {
    match (&p.ty, value.as_slice()) {
        // Nothing to check and nothing to convert.
        (None, _) => Ok(value),
        (Some(ty), [item]) if fits_as_it_is(item, ty) => Ok(value),
        _ => parameter_converted(p, value, cx, span),
    }
}

/// [`parameter`] for a value that is not seen at once to be of the
/// declared type.
fn parameter_converted(p: &Param, value: Sequence, cx: &Cx<'_>, span: Span) -> R<Sequence> {
    let what = || format!("the argument for ${}", p.var.name);
    if keeps_items(p.ty.as_ref()) {
        // The value is passed as it is: the parameter gets the caller's
        // sequence itself, not a copy, so a filter over it in the body
        // sees the same sequence on every call (and can use a lookup
        // table, `crate::keyed`).
        if let Some(ty) = &p.ty
            && !matches_type(value.as_slice(), ty)
        {
            return Err(older_conversion_error(
                type_error(format!("{} does not match its declared type", what()), span),
                cx,
            ));
        }
        return Ok(value);
    }
    Ok(Sequence::from(
        convert(
            value.iter().cloned().collect(),
            p.ty.as_ref(),
            &what(),
            span,
        )
        .map_err(|e| older_conversion_error(e, cx))?,
    ))
}

/// Runs the body of the declared function `f` for a call with `args`.
/// The body runs from its prepared form ([`crate::prepared`]) unless the
/// evaluator has no step for its outermost operator, or the run is one
/// the steps are not made for ([`crate::prepared::runs`]).
#[inline(always)]
fn invoke(
    f: &urdr_xq_plan::UserFunction,
    body: &Op,
    args: Vec<Sequence>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Returned> {
    if crate::prepared::runs(cx.q.ctx)
        && args.len() == f.params.len()
        && let Some(prepared) = crate::prepared::body(f, &cx.q.functions)
        && prepared.runs()
    {
        return invoke_prepared(f, prepared, args, cx, span);
    }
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

/// [`invoke_body`] for a prepared body: the same steps in the same
/// order, with the arguments as the first places of the call's frame
/// instead of one binding each.
fn invoke_prepared(
    f: &urdr_xq_plan::UserFunction,
    body: &crate::steps::Body,
    mut args: Vec<Sequence>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Returned> {
    let _depth = cx.q.enter(span)?;
    // Every call is a chance to stop a long-running query.
    cx.q.ctx.interrupt.check(span)?;
    for (p, value) in f.params.iter().zip(args.iter_mut()) {
        *value = parameter(p, std::mem::take(value), cx, span)?;
    }
    let frames = cx.q.spare.frames(args, body.places);
    let mut run = crate::prepared::Run::new(body_context(cx, Env::default()), frames);
    let out = run.body(body);
    cx.q.spare.keep(run.frame);
    returned(out?, f.ret.as_ref(), span)
}

/// The context the body of a function runs in: no focus, the module's
/// own static context, and `env` for its variables.
#[inline(always)]
pub(crate) fn body_context<'q>(cx: &Cx<'q>, env: Env) -> Cx<'q> {
    Cx {
        q: Rc::clone(&cx.q),
        focus: None,
        env,
        scope: None,
        xpath1: None,
        collation: None,
    }
}

/// Enters a call of declared function `f` for a caller that evaluates
/// the body itself ([`crate::construct`] builds it into an open node):
/// what [`call_declared`] does before the body runs. The call counts
/// against the nesting limit for as long as the first value returned is
/// held; the second is the context of the body.
///
/// The caller sees to it that the function has a body, no declared
/// result type and no memo.
pub(crate) fn enter_declared<'a, 'q>(
    f: &urdr_xq_plan::UserFunction,
    args: Vec<Sequence>,
    cx: &'a Cx<'q>,
    span: Span,
) -> R<(crate::eval::Depth<'a>, Cx<'q>)> {
    let depth = cx.q.enter(span)?;
    // Every call is a chance to stop a long-running query.
    cx.q.ctx.interrupt.check(span)?;
    let env = bind_parameters(&f.params, Env::default(), args, cx, span)?;
    Ok((depth, body_context(cx, env)))
}

/// Evaluates a function body with its parameters bound.
fn invoke_body(
    params: &[Param],
    ret: Option<&SeqType>,
    body: &Op,
    env: Env,
    args: Vec<Sequence>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Returned> {
    let _depth = cx.q.enter(span)?;
    // Every call is a chance to stop a long-running query.
    cx.q.ctx.interrupt.check(span)?;
    let inner = body_context(cx, bind_parameters(params, env, args, cx, span)?);
    // A body of at most one item, such as `$x + 1`, gives it without a
    // stream and a list. It counts against the memory limit as an item
    // collected from a stream does.
    if may_be_single(body) {
        if let Some(value) = single(body, &inner) {
            let value = value?;
            let Some(item) = value else {
                return match ret {
                    None => Ok(Returned::Single(None)),
                    Some(_) => {
                        convert(Vec::new(), ret, "the function result", span).map(Returned::List)
                    }
                };
            };
            let _held =
                cx.q.ctx
                    .interrupt
                    .reserve(crate::item_size(&item), body.span)?;
            return match ret {
                Some(ty) if !fits_as_it_is(&item, ty) => {
                    convert(vec![item], ret, "the function result", span).map(Returned::List)
                }
                _ => Ok(Returned::Single(Some(item))),
            };
        }
        return returned(crate::eval::few_asked(body, &inner)?, ret, span);
    }
    let out = crate::eval::few(body, &inner)?;
    returned(out, ret, span)
}

/// The value `out` of a function body as what the call returns: checked
/// against the declared result type and converted to it. No item and one
/// item that the type leaves as it is are returned without a list.
#[inline(never)]
pub(crate) fn returned(out: crate::eval::Few, ret: Option<&SeqType>, span: Span) -> R<Returned> {
    use crate::eval::Few;
    match (out, ret) {
        (Few::None, None) => Ok(Returned::Single(None)),
        (Few::One(item), None) => Ok(Returned::Single(Some(item))),
        (Few::One(item), Some(ty)) if fits_as_it_is(&item, ty) => Ok(Returned::Single(Some(item))),
        (out, _) => convert(out.into_vec(), ret, "the function result", span).map(Returned::List),
    }
}

/// Whether the function conversion rules pass every value of type `ty`
/// through unchanged, only checking that it matches: they atomize,
/// promote or cast values only for atomic, union and numeric types, and
/// wrap function items only for function types.
fn keeps_items(ty: Option<&SeqType>) -> bool {
    !matches!(
        ty.and_then(|t| t.item.as_ref()),
        Some(
            ItemTest::Atomic(_)
                | ItemTest::Schema(_)
                | ItemTest::Numeric
                | ItemTest::Function { .. }
        )
    )
}

/// Calls the declared function number `i`.
pub(crate) fn call_user(i: usize, args: Vec<Vec<Item>>, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    call_user_with(i, args.into_iter().map(Sequence::from).collect(), cx, span)
}

/// Calls the declared function number `i` with arguments that may share
/// their items with the caller's variables.
pub(crate) fn call_user_with(
    i: usize,
    args: Vec<Sequence>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    call_declared(i, args, cx, span).map(Returned::into_vec)
}

/// [`call_user_with`], with a result of one item held without a list.
pub(crate) fn call_declared(i: usize, args: Vec<Sequence>, cx: &Cx<'_>, span: Span) -> R<Returned> {
    let f = &cx.q.functions[i];
    let Some(body) = &f.body else {
        return Err(DynamicError {
            namespace: crate::URDR_NAMESPACE,
            code: "NIMP0001",
            message: format!("the external function {} is not implemented", f.name),
            span,
            raised: None,
            global: false,
            module: None,
        });
    };
    if f.memo == urdr_xq_plan::Memo::Never {
        return invoke(f, body, args, cx, span);
    }
    // A memo function called with nodes and atomic values only: the same
    // arguments give the same result for the rest of the run. The key
    // is one list: the items of each argument, and a mark after each.
    let mut items = Vec::with_capacity(args.iter().map(|a| a.len() + 1).sum());
    let mut keyed = true;
    'arguments: for a in &args {
        for item in a.iter() {
            items.push(match item {
                Item::Node(n) => crate::eval::MemoItem::Node(n.clone()),
                Item::Atomic(v) => crate::eval::MemoItem::Atomic(
                    v.type_annotation(),
                    v.schema_type(),
                    urdr_xdm::MapKey::from(v.clone()),
                ),
                _ => {
                    keyed = false;
                    break 'arguments;
                }
            });
        }
        items.push(crate::eval::MemoItem::End);
    }
    let key = keyed.then(|| (cx.q.program, i, items));
    let returned = |kept: &Sequence| match kept.as_slice() {
        [] => Returned::Single(None),
        [item] => Returned::Single(Some(item.clone())),
        items => Returned::List(items.to_vec()),
    };
    if let Some(key) = &key
        && let Some(found) = cx.q.memo(key)
    {
        return Ok(returned(&found));
    }
    let Some(key) = key else {
        return invoke(f, body, args, cx, span);
    };
    // Another thread of the run may be computing this very call: its
    // result is waited for, not computed again
    // ([`crate::eval::Claims`]).
    let _claim = match cx.q.claim_memo(&key, &cx.q.ctx.interrupt, span)? {
        crate::eval::Claimed::Found(found) => return Ok(returned(&found)),
        crate::eval::Claimed::Mine(claim) => Some(claim),
        crate::eval::Claimed::Free => None,
    };
    let always = f.memo == urdr_xq_plan::Memo::Always;
    let kept = |out: &Returned| match out {
        Returned::Single(None) => Sequence::empty(),
        Returned::Single(Some(item)) => Sequence::one(item.clone()),
        Returned::List(items) => Sequence::from(items.clone()),
    };
    let mark = Mark::here(cx);
    // A result that is kept with its new nodes is computed by the turn
    // of a divided loop one thread would compute it in. A turn that is
    // behind does not wait for that before it knows it must: it
    // computes ahead of its turn, and when that made no node and wrote
    // nothing (the table of a key, say), the result is the same
    // whichever turn computed it, even two at once.
    let ahead = always && cx.q.apart().is_behind();
    let before = cx.q.ctx.interrupt.checks();
    let out = if ahead {
        let out = {
            let _ahead = cx.q.apart().ahead();
            invoke(f, body, args.clone(), cx, span)
        };
        match out {
            Ok(out) if mark.unseen(cx) => out,
            Ok(out) => {
                // It made nodes or wrote something: it is the call's
                // result only if no earlier turn has one. What it wrote
                // is held back until that is known. The thread at the
                // front may be waiting for a call this one has claimed.
                cx.q.release_claims();
                let held =
                    cx.q.apart()
                        .come_to_front_holding(mark.given, cx.q.ctx, span)?;
                if let Some(found) = cx.q.memo(&key) {
                    mark.back(cx);
                    return Ok(returned(&found));
                }
                cx.q.apart().give_back(held);
                out
            }
            Err(_) => {
                // It came to a step that needs the front, which gives it
                // up ([`crate::division::Apart::ahead`]), or it failed.
                // Either way it is as if it had not begun: the turn
                // comes to the front and looks again. One thread may
                // have found the result of an earlier turn here, where
                // this computation failed for a reason of its own (it
                // was nested too deeply, say); if not, the computation
                // fails again, now in its turn.
                mark.back(cx);
                cx.q.come_to_front(span)?;
                if let Some(found) = cx.q.memo(&key) {
                    return Ok(returned(&found));
                }
                invoke(f, body, args, cx, span)?
            }
        }
    } else {
        invoke(f, body, args, cx, span)?
    };
    // What a call can be observed to do besides returning: new nodes
    // and `fn:trace` output. Both are counted for this thread, with what
    // the turns of its loops made and wrote on other threads, so the
    // work of another turn beside this call does not stop its result
    // from being kept.
    let unseen = mark.unseen(cx);
    if unseen {
        // Whether such a call finds its result kept or computes it
        // depends on what other threads have done: it leaves no count
        // taken, so the places of the trees made after it do not.
        urdr_xdm::Place::count_back(mark.count);
    }
    if always || unseen {
        // A result that cannot be told from another computation of it
        // and took little work is kept by this thread for itself: the
        // run's table would cost every thread more than computing it
        // again costs one.
        let work = cx.q.ctx.interrupt.checks().wrapping_sub(before);
        let own = unseen && work < OWN_BELOW;
        // Another thread may have kept a result for this call first:
        // that one is the call's result for the whole run.
        if let Some(first) = cx.q.keep_memo(key, kept(&out), own) {
            return Ok(returned(&first));
        }
    }
    Ok(out)
}

/// The work of a call of a `memo` function, in checks of the stop signal
/// ([`crate::Interrupt::checks`]), below which a thread keeps the result
/// to itself when it cannot be told from another computation of it
/// ([`crate::eval::Shared::keep_memo`]). Putting a result in the run's
/// table and reading it from there costs about as much as a few hundred
/// checks on each thread that does so.
const OWN_BELOW: u32 = 1024;

/// Where a thread was before a call of a `memo` function: what tells
/// afterwards whether the call can be observed to have done anything
/// but return, and what puts the thread back there.
struct Mark {
    /// The trees the thread had made ([`urdr_xdm::TreeId::made_here`]).
    made: u64,
    /// What `fn:trace` had written.
    traces: u64,
    /// The next count of the place scope the thread is in.
    count: Option<u64>,
    /// How much its turn of a divided loop had given and not handed on.
    given: usize,
}

impl Mark {
    fn here(cx: &Cx<'_>) -> Mark {
        Mark {
            made: urdr_xdm::TreeId::made_here(),
            traces: cx.q.traces.get(),
            count: urdr_xdm::Place::counted(),
            given: cx.q.apart().given(),
        }
    }

    /// Whether the thread has made no tree and written nothing since.
    fn unseen(&self, cx: &Cx<'_>) -> bool {
        self.made == urdr_xdm::TreeId::made_here() && self.traces == cx.q.traces.get()
    }

    /// Puts the thread back: what it made since is dropped by now, what
    /// it wrote is forgotten, and its counts are as they were.
    fn back(&self, cx: &Cx<'_>) {
        cx.q.apart().forget(self.given);
        cx.q.traces.set(self.traces);
        urdr_xdm::TreeId::made_here_back(self.made);
        urdr_xdm::Place::count_back(self.count);
    }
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
                Some(Callable::Coerced(inner, sig)) => {
                    let args = args
                        .into_iter()
                        .zip(&sig.0)
                        .map(|(a, t)| convert(a, Some(t), "an argument", span))
                        .collect::<R<Vec<_>>>()?;
                    let result = apply(inner, args, cx, span)?;
                    convert(result, Some(&sig.1), "the result", span)
                }
                Some(Callable::User(p, i, _)) => crate::eval::out_of_program(
                    *p,
                    cx,
                    span,
                    call_user(*i, args, &crate::eval::in_program(*p, cx, span)?.cx(), span),
                ),
                Some(Callable::Focused(f, focus, scope)) => {
                    let made = Cx {
                        focus: focus.clone(),
                        scope: scope.clone(),
                        ..cx.clone()
                    };
                    focused(f, args, &made, span)
                }
                Some(Callable::Constructor(t)) => construct_atomic(*t, args, cx, span),
                Some(Callable::ErrorConstructor) => {
                    let arg = args.into_iter().next().unwrap_or_default();
                    match atomize_all(Box::new(arg.into_iter().map(Ok)), span)?.len() {
                        0 => Ok(Vec::new()),
                        1 => Err(DynamicError::w3c(
                            "FORG0001",
                            "no value can be cast to xs:error",
                            span,
                        )),
                        _ => Err(type_error("xs:error takes at most one value", span)),
                    }
                }
                Some(Callable::ListConstructor(t)) => construct_list(*t, args, span),
                Some(Callable::SchemaConstructor(t)) => construct_schema(t, args, cx, span),
                Some(Callable::RandomNext(state)) => Ok(crate::random::next_generator(*state)),
                Some(Callable::RandomPermute(state)) => Ok(crate::random::permute(
                    *state,
                    args.into_iter().next().unwrap_or_default(),
                )),
                Some(Callable::Partial(base, fixed)) => {
                    let mut args = args.into_iter();
                    let full = fixed
                        .iter()
                        .map(|a| match a {
                            Some(v) => v.clone(),
                            None => args.next().unwrap_or_default(),
                        })
                        .collect();
                    apply(base, full, cx, span)
                }
                Some(Callable::Closure(inline, env, p, needs)) => {
                    // An inline function of a run that is gone runs in
                    // the caller's program, if it needs nothing of its
                    // own.
                    let inner = match crate::eval::in_program(*p, cx, span) {
                        Err(_)
                            if !p.is_of_run(cx)
                                && !*needs.get_or_init(|| needs_program(inline)) =>
                        {
                            crate::eval::Within::Run(cx.apart())
                        }
                        inner => inner?,
                    };
                    crate::eval::out_of_program(
                        *p,
                        cx,
                        span,
                        invoke_body(
                            &inline.params,
                            inline.ret.as_ref(),
                            &inline.body,
                            env.clone(),
                            args.into_iter().map(Sequence::from).collect(),
                            &inner.cx(),
                            span,
                        )
                        .map(Returned::into_vec),
                    )
                }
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
            // The function conversion rules for the `xs:integer` parameter
            // cast an untyped key.
            let key = if key.type_annotation() == AtomicType::UntypedAtomic {
                urdr_xsd_types::cast(&key, AtomicType::Integer, &NoPrefixes)
                    .map_err(|e| xdm_error(&e, span))?
            } else {
                key
            };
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

/// Calls a focus function with the focus its function item keeps.
fn focused(
    f: &'static BuiltinFunction,
    mut args: Vec<Vec<Item>>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    let reads_focus = urdr_xq_functions::builtins::takes_context_item(f, args.len())
        || matches!((f.local, args.len()), ("position" | "last", 0));
    if !reads_focus {
        return builtin(f, args, cx, span);
    }
    let absent = || {
        DynamicError::w3c(
            "XPDY0002",
            format!("fn:{} needs a context item, and there is none", f.local),
            span,
        )
    };
    let focus = cx.focus.as_ref().ok_or_else(absent)?;
    match (f.local, args.len()) {
        ("position", 0) => Ok(vec![Item::Atomic(AtomicValue::integer(
            i64::try_from(focus.position).unwrap_or(i64::MAX),
        ))]),
        ("last", 0) => match focus.size {
            Some(n) => Ok(vec![Item::Atomic(AtomicValue::integer(
                i64::try_from(n).unwrap_or(i64::MAX),
            ))]),
            None => Err(DynamicError::w3c(
                "XPDY0002",
                "the context size is not known here",
                span,
            )),
        },
        // As in a static call, `string-length#0` and `normalize-space#0`
        // take `fn:string(.)`, the string value, not the item itself.
        ("string-length" | "normalize-space", 0) => {
            let value = match &focus.item {
                Item::Node(n) => n.string_value(),
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                Item::Map(_) | Item::Array(_) | Item::Function(_) => {
                    return Err(DynamicError::w3c(
                        "FOTY0014",
                        "a function item has no string value",
                        span,
                    ));
                }
            };
            args.push(vec![Item::Atomic(AtomicValue::string(value))]);
            builtin(f, args, cx, span)
        }
        _ => {
            args.push(vec![focus.item.clone()]);
            builtin(f, args, cx, span)
        }
    }
}

/// `s:T($v)`, for a simple type `T` of the in-scope schema definitions,
/// called through a function item: `$v cast as s:T?`. A prefix resolves
/// with the namespaces of the module that calls the function item, as for
/// `xs:QName#1`.
fn construct_schema(
    target: &urdr_xq_plan::SchemaTypeRef,
    args: Vec<Vec<Item>>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    let arg = args.into_iter().next().unwrap_or_default();
    let atoms = atomize_all(Box::new(arg.into_iter().map(Ok)), span)?;
    match atoms.as_slice() {
        [] => Ok(Vec::new()),
        [v] => target
            .cast(v, &cx.prefixes())
            .map(|values| values.into_iter().map(Item::Atomic).collect())
            .map_err(|(code, message)| DynamicError::w3c(code, message, span)),
        _ => Err(type_error(
            format!("the constructor function of {target} takes at most one value"),
            span,
        )),
    }
}

/// `xs:T($v)` called through a function item: `$v cast as T?`. A prefix,
/// for `xs:QName#1`, resolves with the namespaces of the module that calls
/// the function item.
fn construct_atomic(
    target: AtomicType,
    args: Vec<Vec<Item>>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    let arg = args.into_iter().next().unwrap_or_default();
    let atoms = atomize_all(Box::new(arg.into_iter().map(Ok)), span)?;
    match atoms.as_slice() {
        [] => Ok(Vec::new()),
        [v] => urdr_xsd_types::cast(v, target, &cx.prefixes())
            .map(|v| vec![Item::Atomic(v)])
            .map_err(|e| DynamicError::from_xdm(&e, span)),
        _ => Err(type_error(
            format!("xs:{} takes at most one value", target.local_name()),
            span,
        )),
    }
}

/// `xs:NMTOKENS($v)` and the other list constructors: `$v cast as
/// xs:NMTOKENS?`.
fn construct_list(item: AtomicType, args: Vec<Vec<Item>>, span: Span) -> R<Vec<Item>> {
    let arg = args.into_iter().next().unwrap_or_default();
    let atoms = atomize_all(Box::new(arg.into_iter().map(Ok)), span)?;
    match atoms.as_slice() {
        [] => Ok(Vec::new()),
        [v] => crate::eval::split_list(v, item, span),
        _ => Err(type_error(
            "a list constructor takes at most one value",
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
/// A partial function application: a function item taking the
/// placeholders' arguments.
pub(crate) fn partial(function: &Op, args: &[Option<Op>], cx: &Cx<'_>, span: Span) -> R<Item> {
    let mut f = values(function, cx)?;
    if f.len() != 1 {
        return Err(type_error(
            "a partial application needs exactly one function",
            span,
        ));
    }
    let f = f.remove(0);
    let arity = match &f {
        Item::Function(func) => func.arity(),
        Item::Map(_) | Item::Array(_) => 1,
        Item::Atomic(_) | Item::Node(_) => {
            return Err(type_error("only functions can be partially applied", span));
        }
    };
    if arity != args.len() {
        return Err(type_error(
            format!("the function takes {arity} argument(s), not {}", args.len()),
            span,
        ));
    }
    let fixed = args
        .iter()
        .map(|a| a.as_ref().map(|a| values(a, cx)).transpose())
        .collect::<R<Vec<_>>>()?;
    let placeholders = fixed.iter().filter(|a| a.is_none()).count();
    Ok(Item::Function(FunctionItem::new(
        None,
        placeholders,
        Rc::new(Callable::Partial(f, fixed)),
    )))
}

pub(crate) fn dynamic_call(function: &Op, args: &[Op], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let f = called(function, cx, span)?;
    let args = args.iter().map(|a| values(a, cx)).collect::<R<Vec<_>>>()?;
    apply(&f, args, cx, span)
}

/// What a dynamic function call calls: the one item `function` gives,
/// which must not be an updating function.
pub(crate) fn called(function: &Op, cx: &Cx<'_>, span: Span) -> R<Item> {
    let mut f = values(function, cx)?;
    if f.len() != 1 {
        return Err(type_error(
            "a dynamic function call needs exactly one function",
            span,
        ));
    }
    let f = f.remove(0);
    if is_updating(&f, cx, span)? {
        return Err(DynamicError::w3c(
            "XUDY0038",
            "an updating function item must be called with `invoke updating`",
            span,
        ));
    }
    Ok(f)
}

/// Whether an inline function needs the program it was made in: it calls
/// or refers to a declared function, which the plan names by its index
/// into the program's functions, or it reads a global variable that the
/// program gives a value. A variable the host supplies is the host's,
/// and is read by its name in whichever run the function is called.
fn needs_program(f: &InlineFunction) -> bool {
    use urdr_xq_plan::OpKind;
    urdr_xq_plan::any_operator(&f.body, &|o| match &o.kind {
        OpKind::UserCall { .. } | OpKind::FunctionRef(FunctionRef::User(_)) => true,
        OpKind::Variable { source, .. } => !matches!(
            source,
            urdr_xq_plan::VarSource::External { default: None, .. }
        ),
        _ => false,
    })
}

/// The number of the declared function whose body a call of `f` with
/// `arity` arguments runs with nothing before or after it, as a call by
/// name does: `f` is a named reference (`local:f#1`) to a function of
/// the running program, and not a partial application or a coerced
/// item, and takes that many arguments.
pub(crate) fn declared(f: &Item, arity: usize, cx: &Cx<'_>) -> Option<usize> {
    let Item::Function(func) = f else {
        return None;
    };
    match func.body().downcast_ref::<Callable>() {
        Some(Callable::User(p, i, _)) if p.is(cx) && func.arity() == arity => Some(*i),
        _ => None,
    }
}

/// Whether `f` is an updating function item (XQuery Update 3.0): a
/// `%updating` declared or inline function, or a partial application or
/// coercion of one.
pub(crate) fn is_updating(f: &Item, cx: &Cx<'_>, span: Span) -> R<bool> {
    let Item::Function(func) = f else {
        return Ok(false);
    };
    Ok(match func.body().downcast_ref::<Callable>() {
        Some(Callable::Closure(inline, ..)) => inline.updating,
        Some(Callable::User(p, i, _)) => crate::eval::in_program(*p, cx, span)?
            .cx()
            .q
            .functions
            .get(*i)
            .is_some_and(|u| u.updating),
        Some(Callable::Partial(inner, _) | Callable::Coerced(inner, _)) => {
            is_updating(inner, cx, span)?
        }
        _ => false,
    })
}

/// The arguments of a call of `f` as the function receives them: checked
/// against an older language version's signature, converted in XPath 1.0
/// compatibility mode, and cast from `xs:untypedAtomic`.
fn converted(
    f: &BuiltinFunction,
    args: Vec<Vec<Item>>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Vec<Item>>> {
    cx.q.ctx.interrupt.check(span)?;
    if cx.q.ctx.version < urdr_xq_syntax::Version::V3_1 {
        older_signature(f, &args, cx.q.ctx.version, span)?;
    }
    let args = if cx.xpath1() {
        crate::compat::arguments(f, args, span)?
    } else {
        args
    };
    untyped_arguments(f, args, span)
}

/// How many items the call `collection(args)` of `fn:collection` gives,
/// without the items when the host can count them
/// ([`crate::documents::collection_size`]). The arguments are converted
/// as [`builtin`] converts them, so the call fails as it would there.
pub(crate) fn collection_size(
    collection: &BuiltinFunction,
    args: Vec<Vec<Item>>,
    cx: &Cx<'_>,
    span: Span,
) -> R<usize> {
    let args = converted(collection, args, cx, span)?;
    crate::documents::collection_size(&args, cx, span)
}

/// Whether [`builtin`] answers calls of `f` itself or through another
/// part of the evaluator, instead of handing them to the function
/// library as they are: the functions that need the query's state (its
/// documents, its modules, its declared decimal formats), those that
/// call a function they are given, and those whose result the evaluator
/// works on. Every function that [`builtin`] treats in a way of its own
/// is listed here, and [`builtin`] skips all of that for the others; one
/// left out would go to the library, which does not have it.
fn answered_here(f: &BuiltinFunction) -> bool {
    match f.namespace {
        Namespace::Fn => {
            matches!(
                f.local,
                "resolve-uri"
                    | "error"
                    | "load-xquery-module"
                    | "transform"
                    | "random-number-generator"
                    | "format-number"
                    | "parse-json"
                    | "json-to-xml"
                    | "analyze-string"
            ) || crate::documents::FUNCTIONS.contains(&f.local)
                || crate::resources::FUNCTIONS.contains(&f.local)
                || HIGHER_ORDER.contains(&f.local)
        }
        Namespace::Map => f.local == "for-each",
        Namespace::Array => COLLECTION_HIGHER_ORDER.contains(&f.local),
        Namespace::Urdr => matches!(
            f.local,
            "validate"
                | "use-accumulators"
                | "accumulator-applicable"
                | "copy-accumulators"
                | "accumulator-original"
                | "guard"
                | "result-document"
                | "result-documents"
        ),
        Namespace::Math => false,
        Namespace::Ft | Namespace::Validate | Namespace::Xpath | Namespace::File => true,
    }
}

/// Whether a call of `f` reads or writes what every thread of a run
/// shares beyond the values kept once (the documents the host hands
/// out, the result documents, the scores of a full-text search, the
/// programs of the run), or reads or writes outside the run (a file,
/// another transformation). A turn of a divided loop that runs apart
/// from the turns before it makes such a call only once they have ended
/// ([`crate::eval::Query::come_to_front`]), so the call finds what one
/// thread would have found and leaves what one thread would have left.
/// A function of [`answered_here`] that is not listed computes its
/// result from its arguments and from what the thread has to itself.
fn takes_its_turn(f: &BuiltinFunction) -> bool {
    match f.namespace {
        Namespace::Fn => {
            matches!(
                f.local,
                "load-xquery-module" | "transform" | "random-number-generator"
            ) || crate::documents::FUNCTIONS.contains(&f.local)
                || crate::resources::FUNCTIONS.contains(&f.local)
        }
        Namespace::Urdr => matches!(
            f.local,
            "use-accumulators" | "result-document" | "result-documents"
        ),
        Namespace::Ft | Namespace::Xpath | Namespace::File => true,
        Namespace::Map | Namespace::Array | Namespace::Math | Namespace::Validate => false,
    }
}

/// The functions of the `fn` namespace that [`higher_order`] evaluates.
const HIGHER_ORDER: &[&str] = &[
    "for-each",
    "filter",
    "fold-left",
    "fold-right",
    "for-each-pair",
    "sort",
    "apply",
    "function-lookup",
    "function-name",
    "function-arity",
];

/// The functions of the `array` namespace that
/// [`collection_higher_order`] evaluates.
const COLLECTION_HIGHER_ORDER: &[&str] = &[
    "for-each",
    "filter",
    "fold-left",
    "fold-right",
    "for-each-pair",
    "sort",
];

/// What is worked out once for every built-in function, the first time
/// one is called, and kept by the function's position
/// ([`BuiltinFunction::index`]).
struct Known {
    /// Whether a call goes to the function library as it is (the
    /// function is not [`answered_here`]).
    plain: bool,
    /// The rules for the arguments of a call ([`argument_rules`]), by the
    /// number of arguments; `None` for a number the 3.1 catalog does not
    /// list for the function.
    rules: [Option<Box<[ArgumentRule]>>; Known::KEPT],
    /// Whether a call with this many arguments is one that
    /// [`library_single`] answers.
    single: [bool; Known::KEPT],
}

impl Known {
    /// Calls with more arguments than this (`fn:concat` takes any number)
    /// work their rules out as they come.
    const KEPT: usize = 8;

    /// What is known about `f`; `None` for a function that is not in the
    /// table of built-in functions.
    fn of(f: &BuiltinFunction) -> Option<&'static Known> {
        static KNOWN: std::sync::OnceLock<Box<[Known]>> = std::sync::OnceLock::new();
        let i = f.index()?;
        KNOWN
            .get_or_init(|| {
                urdr_xq_functions::signatures::FUNCTIONS
                    .iter()
                    .map(|f| Known {
                        plain: !answered_here(f),
                        rules: std::array::from_fn(|arity| read_rules(f, arity)),
                        single: std::array::from_fn(|arity| {
                            !answered_here(f)
                                && !crate::eval::may_stream(f)
                                && gives_at_most_one(f, arity)
                        }),
                    })
                    .collect()
            })
            .get(i)
    }
}

/// The rules for the arguments ([`library_given`]) of a call of `f` with
/// `arity` arguments that [`library_call`] answers under `cx`; `None`
/// for a call it does not answer.
pub(crate) fn library_rules(
    f: &BuiltinFunction,
    arity: usize,
    cx: &Cx<'_>,
) -> Option<Option<&'static [ArgumentRule]>> {
    let known = Known::of(f)?;
    if arity >= Known::KEPT
        || !known.plain
        || cx.xpath1()
        || cx.q.ctx.version < urdr_xq_syntax::Version::V3_1
    {
        return None;
    }
    Some(known.rules[arity].as_deref())
}

/// A call of a built-in function that the function library answers,
/// from its argument expressions: what [`builtin`] gives for the
/// arguments evaluated, without a list for each argument, for all of
/// them and for the result. `None`, with nothing evaluated, for a
/// function the evaluator answers itself, in XPath 1.0 compatibility mode
/// and for an older language version, which convert the arguments in
/// their own ways, and for a call with more arguments than the rules
/// are kept for ([`Known::KEPT`]).
pub(crate) fn library_call(
    f: &BuiltinFunction,
    args: &[Op],
    cx: &Cx<'_>,
    span: Span,
) -> Option<R<crate::eval::Few>> {
    use crate::eval::argument;
    let rules = library_rules(f, args.len(), cx)?;
    // The arguments are held here, in a place of the size the call
    // needs (a list for more than four), and evaluated from left to
    // right.
    let out = (|| match args {
        [] => library_given(f, rules, &mut [], cx, span),
        [a] => library_given(f, rules, &mut [argument(a, cx)?], cx, span),
        [a, b] => {
            let mut given = [argument(a, cx)?, argument(b, cx)?];
            library_given(f, rules, &mut given, cx, span)
        }
        [a, b, c] => {
            let mut given = [argument(a, cx)?, argument(b, cx)?, argument(c, cx)?];
            library_given(f, rules, &mut given, cx, span)
        }
        [a, b, c, d] => {
            let mut given = [
                argument(a, cx)?,
                argument(b, cx)?,
                argument(c, cx)?,
                argument(d, cx)?,
            ];
            library_given(f, rules, &mut given, cx, span)
        }
        _ => {
            let mut given = args
                .iter()
                .map(|a| argument(a, cx))
                .collect::<R<Vec<_>>>()?;
            library_given(f, rules, &mut given, cx, span)
        }
    })();
    Some(out.map(crate::eval::Few::from))
}

/// Whether the 3.1 catalog gives the call of `f` with `arity` arguments
/// a result type of one item at most (`xs:string`, `node()?`).
fn gives_at_most_one(f: &BuiltinFunction, arity: usize) -> bool {
    urdr_xq_functions::types::types(f, arity)
        .is_some_and(|(_, result)| !result.ends_with(['*', '+']))
}

/// The one item or none of a call of a built-in function whose result
/// type allows no more, without a stream or a list for it: such a call
/// is one of the values [`single`] computes. A function the evaluator
/// reads its argument for as a stream ([`crate::eval::may_stream`]) is
/// answered where its one item is at hand
/// ([`crate::eval::call_at_hand`]). `None`, with nothing evaluated, for
/// every other function, and where [`library_call`] gives `None`.
pub(crate) fn library_single(
    f: &BuiltinFunction,
    args: &[Op],
    cx: &Cx<'_>,
    span: Span,
) -> Option<R<Option<Item>>> {
    use crate::eval::Few;
    if !Known::of(f)?
        .single
        .get(args.len())
        .is_some_and(|single| *single)
    {
        return crate::eval::call_at_hand(f, args, cx, span);
    }
    Some(match library_call(f, args, cx, span)? {
        Ok(Few::None) => Ok(None),
        Ok(Few::One(item)) => Ok(Some(item)),
        Ok(Few::Many(_)) => Err(more_than_its_type(f, span)),
        Err(e) => Err(e),
    })
}

/// Whether a call of `f` with `arity` arguments is one [`library_call`]
/// answers in the 3.1 language without compatibility mode, and that
/// [`crate::eval::streamed_call`] never does: the function library is
/// given the arguments whole. Then the rules for the arguments
/// ([`library_given`]), and whether the function's type allows one item
/// at most ([`library_single`]).
pub(crate) fn library_shape(
    f: &BuiltinFunction,
    arity: usize,
) -> Option<(Option<&'static [ArgumentRule]>, bool)> {
    let known = Known::of(f)?;
    if arity >= Known::KEPT || !known.plain || crate::eval::may_stream(f) {
        return None;
    }
    Some((known.rules[arity].as_deref(), known.single[arity]))
}

/// `XPTY0004` for a built-in function that gave more than the one item
/// of its type.
pub(crate) fn more_than_its_type(f: &BuiltinFunction, span: Span) -> DynamicError {
    type_error(
        format!("{} gave more than the one item of its type", f.local),
        span,
    )
}

/// [`library_call`] once the arguments are evaluated: they are converted
/// as [`converted`] converts them in the 3.1 language without
/// compatibility mode, and handed to the library.
pub(crate) fn library_given(
    f: &BuiltinFunction,
    rules: Option<&[ArgumentRule]>,
    given: &mut [Sequence],
    cx: &Cx<'_>,
    span: Span,
) -> R<Sequence> {
    cx.q.ctx.interrupt.check(span)?;
    for (arg, rule) in given.iter_mut().zip(rules.unwrap_or_default()) {
        match rule {
            ArgumentRule::Keep => {}
            ArgumentRule::Strings => check_strings(arg.as_slice(), span)?,
            ArgumentRule::Cast(target) => {
                if has_untyped(arg.as_slice()) {
                    let items = arg.iter().cloned().collect();
                    *arg = cast_untyped(items, *target, span)?.into();
                }
            }
        }
    }
    library(f, given, cx, span)
}

/// Hands a call to the function library.
fn library(f: &BuiltinFunction, args: &[Sequence], cx: &Cx<'_>, span: Span) -> R<Sequence> {
    if f.namespace == Namespace::Fn
        && matches!(f.local, "parse-xml" | "parse-xml-fragment" | "json-to-xml")
    {
        return library_parsing(f, args, cx, span);
    }
    library_as_is(f, args, cx, span)
}

/// [`library`] for a function that parses its first argument into a new
/// tree. The query counts the memory it takes: before the call, an
/// estimate from the text's length ([`crate::parse_estimate`]), so that
/// text too large for the query fails before it is parsed; after it,
/// the tree's own size, kept with the tree for as long as it lives.
fn library_parsing(f: &BuiltinFunction, args: &[Sequence], cx: &Cx<'_>, span: Span) -> R<Sequence> {
    let interrupt = &cx.q.ctx.interrupt;
    let len = match args.first().map(Sequence::as_slice) {
        Some([Item::Atomic(text)]) => text.as_str().map_or(0, str::len),
        _ => 0,
    };
    let mut held = interrupt.reserve(crate::parse_estimate(len), span)?;
    let out = library_as_is(f, args, cx, span)?;
    let Some(Item::Node(node)) = out.iter().next() else {
        return Ok(out);
    };
    let tree = node.tree();
    held.resize(tree.heap_bytes(), span)?;
    // A tree that keeps nothing is counted no longer than the call.
    let _ = tree.keep_until_dropped(Box::new(held));
    Ok(out)
}

/// Hands a call to the function library as it is.
fn library_as_is(f: &BuiltinFunction, args: &[Sequence], cx: &Cx<'_>, span: Span) -> R<Sequence> {
    urdr_xq_functions::builtins::call(
        f,
        args,
        &FunctionContext(&cx.q, cx.base_uri().cloned(), cx.default_collation()),
    )
    .map_err(|e| xdm_error(&e, span))
}

/// Calls a built-in function with evaluated arguments.
pub(crate) fn builtin(
    f: &BuiltinFunction,
    args: Vec<Vec<Item>>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    let mut args = converted(f, args, cx, span)?;
    if Known::of(f).is_some_and(|known| known.plain) {
        let args: Vec<Sequence> = args.into_iter().map(Sequence::from).collect();
        return library(f, &args, cx, span).map(|out| out.iter().cloned().collect());
    }
    // In a turn of a divided loop, a function that reads or writes what
    // the whole run shares, or something outside the run, is called
    // where one thread would call it.
    if takes_its_turn(f) {
        // A document the host has at hand is the same node whichever
        // thread asks, and asking changes nothing; and a host may read
        // a document the same whenever it is asked: no need to wait.
        let waits = if f.namespace == Namespace::Fn && cx.q.is_behind() {
            match crate::documents::behind(f.local, &args, cx, span) {
                crate::documents::Behind::Found(found) => return Ok(found),
                crate::documents::Behind::Ask => false,
                crate::documents::Behind::Wait => true,
            }
        } else {
            true
        };
        if waits {
            cx.q.come_to_front(span)?;
        }
    }
    // Every function treated in a way of its own below is listed in
    // `answered_here`.
    // A static call of `resolve-uri#1` gets the base URI while lowering;
    // one through a function item gets it here.
    if f.namespace == Namespace::Fn && f.local == "resolve-uri" && args.len() == 1 {
        let base = cx
            .base_uri()
            .map(|b| Item::Atomic(AtomicValue::any_uri(Arc::clone(b))));
        args.push(base.into_iter().collect());
    }
    if f.namespace == Namespace::Fn && f.local == "error" {
        return Err(raise(args, span));
    }
    if f.namespace == Namespace::Fn && f.local == "load-xquery-module" {
        return crate::load::load_xquery_module(&args, cx, span);
    }
    if f.namespace == Namespace::Fn && f.local == "transform" {
        return transform(&args, cx, span);
    }
    if f.namespace == Namespace::Fn && f.local == "random-number-generator" {
        return crate::random::generator(&args, cx, span);
    }
    if f.namespace == Namespace::Fn && f.local == "format-number" {
        return format_number(&args, cx, span);
    }
    if f.namespace == Namespace::Fn
        && matches!(f.local, "parse-json" | "json-to-xml")
        && let Some(r) = json_with_fallback(f.local, &args, cx, span)
    {
        return r;
    }
    if f.namespace == Namespace::Fn
        && let Some(r) = crate::documents::call(f.local, &args, cx, span)
    {
        return r;
    }
    if f.namespace == Namespace::Fn
        && let Some(r) = crate::resources::call(f.local, &args, cx, span)
    {
        return r;
    }
    if f.namespace == Namespace::Urdr && f.local == "validate" {
        return crate::validate::constructed(&args, cx, span);
    }
    if f.namespace == Namespace::Urdr && f.local == "use-accumulators" {
        return Ok(use_accumulators(args, cx));
    }
    if f.namespace == Namespace::Urdr && f.local == "accumulator-applicable" {
        return Ok(accumulator_applicable(&args, cx));
    }
    if f.namespace == Namespace::Urdr && f.local == "copy-accumulators" {
        return Ok(copy_accumulators(args, cx));
    }
    if f.namespace == Namespace::Urdr && f.local == "accumulator-original" {
        return Ok(accumulator_original(&args, cx));
    }
    if f.namespace == Namespace::Urdr && f.local == "guard" {
        return guard(&args, cx, span);
    }
    if f.namespace == Namespace::Urdr && f.local == "result-document" {
        return result_document(args, cx, span);
    }
    if f.namespace == Namespace::Urdr && f.local == "result-documents" {
        let known = cx.q.result_documents.lock();
        return Ok(known.finished.iter().map(SentItem::to_local).collect());
    }
    let hof = match f.namespace {
        Namespace::Fn => higher_order(f.local, &args, cx, span),
        Namespace::Map | Namespace::Array => collection_higher_order(f, &args, cx, span),
        Namespace::Math | Namespace::Urdr => None,
        Namespace::Ft => return crate::fulltext::call(f.local, &args, cx, span),
        Namespace::Validate => return crate::validation::call(f.local, &args, cx, span),
        Namespace::Xpath => return crate::evaluate::evaluate(&args, cx, span),
        Namespace::File => return crate::file::call(f.local, &args, cx, span),
    };
    if let Some(r) = hof {
        return r;
    }
    let args: Vec<Sequence> = args.into_iter().map(Sequence::from).collect();
    let out: Vec<Item> = library(f, &args, cx, span)?.iter().cloned().collect();
    if f.namespace == Namespace::Fn && f.local == "analyze-string" {
        return typed_analyze_string(out, cx, span);
    }
    Ok(out)
}

/// The result of `fn:analyze-string`, validated against the schema for
/// it (Functions and Operators 3.1, section C.1), so that its elements
/// have the types `fn:analyze-string-result-type` and so on and `@nr` is
/// an `xs:positiveInteger`.
fn typed_analyze_string(items: Vec<Item>, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let Some(schema) = fn_schema(cx, "analyze-string-result", FnSchema::AnalyzeString) else {
        return Ok(items);
    };
    items
        .into_iter()
        .map(|item| validate_result(item, &schema, "analyze-string", span))
        .collect()
}

/// Validates a node that a function made against `schema`.
fn validate_result(
    item: Item,
    schema: &urdr_xml_validate::xsd::Schema,
    function: &str,
    span: Span,
) -> R<Item> {
    match item {
        Item::Node(n) => urdr_xml_validate::xsd::validate(schema, &n)
            .map(Item::Node)
            .map_err(|errors| {
                let first = errors.first().map(ToString::to_string);
                DynamicError::w3c(
                    "XQDY0027",
                    format!(
                        "the result of {function} is not valid: {}",
                        first.unwrap_or_default()
                    ),
                    span,
                )
            }),
        other => Ok(other),
    }
}

/// The function conversion rules for untyped values (XPath 3.1, section
/// 3.1.5.2): where a built-in function expects a number, a boolean, a date
/// or another atomic type that is not a string, an untyped argument value
/// (and the untyped typed value of a node) is cast to that type. Where it
/// expects a string or any atomic value, the function itself treats an
/// untyped value as a string.
fn untyped_arguments(
    f: &BuiltinFunction,
    mut args: Vec<Vec<Item>>,
    span: Span,
) -> R<Vec<Vec<Item>>> {
    let Some(rules) = argument_rules(f, args.len()) else {
        return Ok(args);
    };
    for (arg, rule) in args.iter_mut().zip(rules.iter()) {
        let target = match rule {
            ArgumentRule::Keep => continue,
            ArgumentRule::Strings => {
                check_strings(arg, span)?;
                continue;
            }
            ArgumentRule::Cast(target) => *target,
        };
        if has_untyped(arg) {
            *arg = cast_untyped(std::mem::take(arg), target, span)?;
        }
    }
    Ok(args)
}

/// Whether an argument holds a value [`cast_untyped`] would change: an
/// untyped atomic value, or a node, whose typed value may be one.
fn has_untyped(arg: &[Item]) -> bool {
    arg.iter().any(|i| match i {
        Item::Atomic(a) => a.type_annotation() == AtomicType::UntypedAtomic,
        Item::Node(_) => true,
        _ => false,
    })
}

/// An argument atomized, with its untyped values cast to `target`.
fn cast_untyped(arg: Vec<Item>, target: AtomicType, span: Span) -> R<Vec<Item>> {
    atomize_all(Box::new(arg.into_iter().map(Ok)), span)?
        .into_iter()
        .map(|a| {
            if a.type_annotation() == AtomicType::UntypedAtomic {
                urdr_xsd_types::cast(&a, target, &NoPrefixes).map_err(|e| xdm_error(&e, span))
            } else {
                Ok(a)
            }
        })
        .map(|r| r.map(Item::Atomic))
        .collect()
}

/// What [`untyped_arguments`] does with one argument of a built-in
/// function, read from the parameter's type as the specification writes
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArgumentRule {
    /// Passed as it is: the function treats an untyped value as a string
    /// or takes any item.
    Keep,
    /// An `xs:string` parameter: [`check_strings`].
    Strings,
    /// An untyped value is cast to this type.
    Cast(AtomicType),
}

impl ArgumentRule {
    fn of(ty: &str) -> ArgumentRule {
        if ty.trim_end_matches(['?', '*', '+']) == "xs:string" {
            ArgumentRule::Strings
        } else {
            untyped_target(ty).map_or(ArgumentRule::Keep, ArgumentRule::Cast)
        }
    }
}

/// The rules for the arguments of a call of `f` with `arity` arguments,
/// or `None` for a function the 3.1 catalog does not list, whose
/// arguments are all kept.
///
/// The catalog is a table of names and type texts, searched by name. A
/// call would search it and read the texts every time, which was a sixth
/// of the cost of calling a small function such as `fn:abs`. The rules of
/// every function are worked out once instead, the first time a built-in
/// is called, and kept by the function's position
/// ([`BuiltinFunction::index`]) and the number of arguments.
fn argument_rules(
    f: &BuiltinFunction,
    arity: usize,
) -> Option<std::borrow::Cow<'static, [ArgumentRule]>> {
    if arity < Known::KEPT
        && let Some(known) = Known::of(f)
    {
        return known.rules[arity]
            .as_deref()
            .map(std::borrow::Cow::Borrowed);
    }
    read_rules(f, arity).map(|rules| std::borrow::Cow::Owned(rules.into_vec()))
}

/// The rules for the arguments of a call of `f` with `arity` arguments,
/// read from the catalog.
fn read_rules(f: &BuiltinFunction, arity: usize) -> Option<Box<[ArgumentRule]>> {
    let (params, _) = urdr_xq_functions::types::types(f, arity)?;
    Some(params.iter().map(|ty| ArgumentRule::of(ty)).collect())
}

/// An argument for an `xs:string` parameter: its atomic values must be
/// strings, untyped values or URIs (which are promoted to strings), not
/// numbers, dates or other types (`XPTY0004`).
fn check_strings(arg: &[Item], span: Span) -> R<()> {
    for item in arg {
        if let Item::Atomic(a) = item
            && !matches!(
                a.type_annotation().primitive(),
                AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyUri
            )
        {
            return Err(type_error(
                format!("expected a string, got {}", a.type_annotation()),
                span,
            ));
        }
    }
    Ok(())
}

/// The type an untyped value is cast to for a parameter of type `ty`
/// (`xs:integer*`, `xs:numeric?`), or `None` where it stays untyped.
fn untyped_target(ty: &str) -> Option<AtomicType> {
    let base = ty.trim_end_matches(['?', '*', '+']);
    let local = base.strip_prefix("xs:")?;
    if local == "numeric" {
        return Some(AtomicType::Double);
    }
    let t = AtomicType::from_local_name(local)?;
    let stays = matches!(
        t.primitive(),
        AtomicType::String
            | AtomicType::AnyUri
            | AtomicType::AnyAtomicType
            | AtomicType::UntypedAtomic
            | AtomicType::QName
            | AtomicType::Notation
    );
    (!stays).then_some(t)
}

/// `fn:format-number`, with the query's declared decimal formats. A
/// format name is `Q{uri}local` (lowering resolves literal prefixes) or
/// an unprefixed local name.
/// The argument types functions had before version 3.1, where they were
/// narrower: `fn:error#1` took an `xs:QName` (not the empty sequence),
/// `fn:string-join` strings, and in 1.0 the function conversion rules could
/// not turn an untyped value into an `xs:QName` (`XPTY0004`, where 3.0 has
/// `XPTY0117`).
fn older_signature(
    f: &BuiltinFunction,
    args: &[Vec<Item>],
    version: urdr_xq_syntax::Version,
    span: Span,
) -> R<()> {
    if f.namespace != Namespace::Fn {
        return Ok(());
    }
    match (f.local, args) {
        ("error", [code]) if code.is_empty() => Err(type_error(
            "before version 3.1, fn:error#1 takes an xs:QName, not the empty sequence",
            span,
        )),
        ("string-join", [parts, ..]) => {
            let atoms = atomize_all(Box::new(parts.iter().cloned().map(Ok)), span)?;
            let string_like = |a: &AtomicValue| {
                matches!(
                    a.type_annotation().primitive(),
                    AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyUri
                )
            };
            match atoms.iter().find(|a| !string_like(a)) {
                Some(a) => Err(type_error(
                    format!(
                        "before version 3.1, fn:string-join joins strings, not {}",
                        a.type_annotation()
                    ),
                    span,
                )),
                None => Ok(()),
            }
        }
        ("local-name-from-QName" | "namespace-uri-from-QName" | "prefix-from-QName", [arg])
            if version < urdr_xq_syntax::Version::V3_0 =>
        {
            let atoms = atomize_all(Box::new(arg.iter().cloned().map(Ok)), span)?;
            if atoms
                .iter()
                .any(|a| a.type_annotation() == AtomicType::UntypedAtomic)
            {
                return Err(type_error(
                    "in version 1.0, an untyped value cannot be converted to an xs:QName",
                    span,
                ));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn format_number(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    use urdr_xq_functions::builtins::{DecimalFormat, format_number};
    let atoms = |v: &[Item]| atomize_all(Box::new(v.iter().cloned().map(Ok)), span);
    let value = atoms(&args[0])?;
    if value.len() > 1 {
        return Err(type_error("format-number takes at most one number", span));
    }
    let picture = atoms(&args[1])?;
    let picture = match picture.as_slice() {
        [p] if matches!(
            p.type_annotation().primitive(),
            AtomicType::String | AtomicType::UntypedAtomic
        ) =>
        {
            p.as_str().unwrap_or_default().to_owned()
        }
        _ => return Err(type_error("the picture must be one string", span)),
    };
    let name = match args.get(2).map(|a| atoms(a)).transpose()?.as_deref() {
        None | Some([]) => None,
        Some([n]) => {
            let n = n.as_str().unwrap_or_default().trim().to_owned();
            // A prefix only known now resolves with the module's
            // namespaces; a name without one is in no namespace.
            let prefixed = n.split_once(':').and_then(|(p, local)| {
                use urdr_xsd_types::PrefixResolver as _;
                let uri = (!p.is_empty())
                    .then(|| cx.prefixes().resolve(p))
                    .flatten()?;
                Some((uri, local.to_owned()))
            });
            let (ns, local) = match n.strip_prefix("Q{").and_then(|r| r.split_once('}')) {
                Some((ns, local)) => (ns.to_owned(), local.to_owned()),
                None if !n.contains(':') => (String::new(), n.clone()),
                None if prefixed.is_some() => prefixed.unwrap_or_default(),
                None => {
                    return Err(DynamicError::w3c(
                        "FODF1280",
                        format!("there is no decimal format named '{n}'"),
                        span,
                    ));
                }
            };
            Some((ns, local, n))
        }
        Some(_) => return Err(type_error("the format name must be one string", span)),
    };
    let decl = cx
        .scope()
        .decimal_formats
        .iter()
        .chain(&cx.q.ctx.decimal_formats)
        .find(|d| match (&d.name, &name) {
            (None, None) => true,
            (Some(v), Some((ns, local, _))) => *v.namespace == **ns && *v.local == **local,
            _ => false,
        });
    let format = match (decl, &name) {
        (Some(d), _) => DecimalFormat::with_properties(
            d.properties.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        )
        .map_err(|e| xdm_error(&e, span))?,
        (None, None) => DecimalFormat::default(),
        (None, Some((_, _, n))) => {
            return Err(DynamicError::w3c(
                "FODF1280",
                format!("there is no decimal format named '{n}'"),
                span,
            ));
        }
    };
    let format = DecimalFormat {
        exponents: cx.q.ctx.version >= urdr_xq_syntax::Version::V3_1,
        ..format
    };
    let s = format_number(value.first(), &picture, &format).map_err(|e| xdm_error(&e, span))?;
    Ok(vec![Item::Atomic(AtomicValue::string(s))])
}

/// `fn:parse-json` or `fn:json-to-xml` with a `fallback` function in its
/// options, which is called for each escape that XML cannot hold, or
/// `fn:json-to-xml` with `validate: true()`, which validates the result
/// against the in-scope schema for the `fn` namespace. `None` when there
/// is neither, so the library handles the call.
fn json_with_fallback(
    local: &str,
    args: &[Vec<Item>],
    cx: &Cx<'_>,
    span: Span,
) -> Option<R<Vec<Item>>> {
    let [Item::Map(options)] = args.get(1)?.as_slice() else {
        return None;
    };
    let f = options
        .get(&AtomicValue::string("fallback"))
        .and_then(|fallback| match (fallback.get(0), fallback.len()) {
            (Some(f @ Item::Function(_)), 1) => Some(f.clone()),
            _ => None,
        });
    let validating = local == "json-to-xml"
        && options
            .get(&AtomicValue::string("validate"))
            .is_some_and(|v| match (v.get(0), v.len()) {
                (Some(Item::Atomic(a)), 1) => *a == AtomicValue::boolean(true),
                _ => false,
            });
    let schema = if validating {
        fn_schema(cx, "map", FnSchema::Json)
    } else {
        None
    };
    if f.is_none() && schema.is_none() {
        return None;
    }
    let text = match atomize_all(Box::new(args[0].iter().cloned().map(Ok)), span) {
        Ok(t) => t,
        Err(e) => return Some(Err(e)),
    };
    let text = match text.as_slice() {
        [] => return Some(Ok(Vec::new())),
        [t] => t.as_str().unwrap_or_default().to_owned(),
        _ => return Some(Err(type_error("parse-json takes one string", span))),
    };
    let mut failure: Option<DynamicError> = None;
    let mut call = |escape: &str| -> urdr_xdm::XdmResult<String> {
        let Some(f) = &f else {
            return Ok(escape.to_owned());
        };
        let arg = vec![Item::Atomic(AtomicValue::string(escape))];
        let out = apply(f, vec![arg], cx, span)
            .and_then(|v| atomize_all(Box::new(v.into_iter().map(Ok)), span));
        let out = out.and_then(|v| match v.as_slice() {
            [a] if a.as_str().is_some() => Ok(a.as_str().unwrap_or_default().to_owned()),
            _ => Err(type_error(
                "the fallback function must return one string",
                span,
            )),
        });
        match out {
            Ok(s) => Ok(s),
            Err(e) => {
                failure = Some(e);
                Err(urdr_xdm::XdmError::new(
                    "FOER0000",
                    "the fallback function failed",
                ))
            }
        }
    };
    let fallback: Option<&mut urdr_xq_functions::builtins::Fallback<'_>> =
        if f.is_some() { Some(&mut call) } else { None };
    let r = if local == "parse-json" {
        urdr_xq_functions::builtins::parse_json(&text, Some(options), fallback)
    } else {
        urdr_xq_functions::builtins::json_to_xml(
            &text,
            Some(options),
            fallback,
            cx.base_uri().map(|b| &**b),
            schema.is_some(),
        )
    };
    Some(match (r, failure) {
        (_, Some(e)) => Err(e),
        (Ok(v), None) => match &schema {
            Some(schema) => v
                .iter()
                .map(|item| validate_result(item.clone(), schema, "json-to-xml", span))
                .collect(),
            None => Ok(v.iter().cloned().collect()),
        },
        (Err(e), None) => Err(xdm_error(&e, span)),
    })
}

/// The schemas for the results of functions that Urdr builds in (see
/// `fn-schemas.NOTICE`).
#[derive(Clone, Copy)]
enum FnSchema {
    /// The XML representation of JSON (Functions and Operators 3.1,
    /// section C.2).
    Json,
    /// The result of `fn:analyze-string` (section C.1).
    AnalyzeString,
}

/// The schema a function's result in the `fn` namespace is validated
/// against: the in-scope schema that declares the element `fn:{element}`,
/// so that its types are the ones the query names, or else the copy
/// built into Urdr.
fn fn_schema(
    cx: &Cx<'_>,
    element: &str,
    builtin: FnSchema,
) -> Option<Arc<urdr_xml_validate::xsd::Schema>> {
    let fn_ns = urdr_xq_functions::builtins::FN_NAMESPACE;
    cx.scope()
        .schemas
        .0
        .iter()
        .find(|s| s.element(fn_ns, element).is_some())
        .cloned()
        .or_else(|| {
            cx.scope()
                .builtin_schemas
                .then(|| builtin_fn_schema(builtin))
                .flatten()
        })
}

/// A built-in schema. `None` only if it failed to load, in which case
/// `json-to-xml` with `validate: true()` raises `FOJS0004` and
/// `analyze-string` gives untyped results.
/// The texts of the schema documents Urdr builds in for target
/// namespace `namespace`: for the `fn` namespace, the schemas for the XML
/// representation of JSON and for the result of `fn:analyze-string`
/// (Functions and Operators 3.1, appendix C). A host can import them
/// without a location, as `xsl:import-schema` does.
#[must_use]
pub fn builtin_schema_documents(namespace: &str) -> Vec<&'static str> {
    if namespace == urdr_xq_functions::builtins::FN_NAMESPACE {
        vec![
            include_str!("schema-for-json.xsd"),
            include_str!("analyze-string.xsd"),
        ]
    } else {
        Vec::new()
    }
}

fn builtin_fn_schema(which: FnSchema) -> Option<Arc<urdr_xml_validate::xsd::Schema>> {
    type Cell = std::sync::OnceLock<Option<Arc<urdr_xml_validate::xsd::Schema>>>;
    static JSON: Cell = Cell::new();
    static ANALYZE_STRING: Cell = Cell::new();
    let (cell, text) = match which {
        FnSchema::Json => (&JSON, include_str!("schema-for-json.xsd")),
        FnSchema::AnalyzeString => (&ANALYZE_STRING, include_str!("analyze-string.xsd")),
    };
    cell.get_or_init(|| {
        let doc =
            urdr_xml_parse::parse_tree(text.as_bytes(), urdr_xml_parse::ParseOptions::default())
                .ok()?;
        urdr_xml_validate::xsd::load(&[doc.root_handle()])
            .ok()
            .map(Arc::new)
    })
    .clone()
}

/// `fn:error`: an error with any QName as its code (`err:FOER0000` by
/// default), a description and an error object.
fn raise(mut args: Vec<Vec<Item>>, span: Span) -> DynamicError {
    // The code is an xs:QName? (an untyped value cannot become one), and
    // the description an xs:string.
    match args.first().map(Vec::as_slice) {
        None | Some([]) => {}
        Some([Item::Atomic(a)]) if matches!(a.payload(), urdr_xdm::Payload::QName(_)) => {}
        Some([Item::Atomic(a)]) if a.type_annotation() == AtomicType::UntypedAtomic => {
            return DynamicError::w3c(
                "XPTY0117",
                "an untyped value cannot be converted to an xs:QName",
                span,
            );
        }
        Some(_) => return type_error("the error code must be an xs:QName", span),
    }
    let value = if args.len() > 2 {
        Sequence::from(args.remove(2))
    } else {
        Sequence::empty()
    };
    let description = match args.get(1).map(Vec::as_slice) {
        Some([Item::Atomic(a)]) => a.as_str().map(str::to_owned),
        _ => None,
    };
    let code = match args.first().map(Vec::as_slice) {
        Some([Item::Atomic(a)]) => match a.payload() {
            urdr_xdm::Payload::QName(q) => Some(q.clone()),
            _ => None,
        },
        _ => None,
    };
    let code = code.unwrap_or_else(|| {
        urdr_xdm::QName::new(Some(crate::ERR_NAMESPACE), Some("err"), "FOER0000")
    });
    DynamicError {
        namespace: crate::ERR_NAMESPACE,
        code: "FOER0000",
        message: description.unwrap_or_else(|| format!("error raised by fn:error: {code}")),
        span,
        raised: Some(Box::new(crate::RaisedError {
            code,
            value: value.to_sent(),
        })),
        global: false,
        module: None,
    }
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
    // The predicate's result is converted to xs:boolean, so an untyped
    // value is cast.
    let boolean = SeqType {
        item: Some(ItemTest::Atomic(AtomicType::Boolean)),
        occurrence: urdr_xq_plan::Occurrence::One,
    };
    let v = convert(v.to_vec(), Some(&boolean), "the predicate's result", span)
        .map_err(|_| type_error("the predicate must return one boolean", span))?;
    match v.as_slice() {
        [Item::Atomic(a)] => match a.payload() {
            Payload::Boolean(b) => Ok(*b),
            _ => Err(type_error("the predicate must return a boolean", span)),
        },
        _ => Err(type_error("the predicate must return one boolean", span)),
    }
}

/// The built-ins that call function items.
fn higher_order(local: &str, args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> Option<R<Vec<Item>>> {
    // Each name below is in `HIGHER_ORDER`.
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

/// The collation argument of `fn:sort` and `array:sort`, or the default
/// collation when it is absent or empty.
fn sort_collation(
    arg: Option<&Vec<Item>>,
    cx: &Cx<'_>,
    span: Span,
) -> R<urdr_collation::Collation> {
    let uri = match arg {
        Some(c) => atomize_all(Box::new(c.iter().cloned().map(Ok)), span)?,
        None => Vec::new(),
    };
    match uri.first().and_then(AtomicValue::as_str) {
        Some(u) => {
            cx.q.find_collation(u)
                .map_err(|e| DynamicError::w3c("FOCH0002", e.to_string(), span))
        }
        None => Ok(cx.default_collation().clone()),
    }
}

fn sort(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let collation = sort_collation(args.get(1), cx, span)?;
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
            match crate::flwor::compare_keys(
                &Some(x.clone()),
                &Some(y.clone()),
                tz,
                false,
                &collation,
            )? {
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
    if ns == XS && name.local_name() == "error" && arity == 1 {
        return Ok(vec![reference(FunctionRef::ErrorConstructor, cx)]);
    }
    if ns == XS {
        return Ok(match AtomicType::from_local_name(name.local_name()) {
            Some(t)
                if arity == 1 && !matches!(t, AtomicType::AnyAtomicType | AtomicType::Notation) =>
            {
                vec![reference(FunctionRef::Constructor(t), cx)]
            }
            None if arity == 1
                && let Some(t) = urdr_xq_plan::list_item_type(name.local_name()) =>
            {
                vec![reference(FunctionRef::ListConstructor(t), cx)]
            }
            _ => Vec::new(),
        });
    }
    // The constructor function of a simple type of the in-scope schema
    // definitions of the module that calls fn:function-lookup.
    if arity == 1
        && ns != "http://www.w3.org/2005/xpath-functions"
        && let Some(t) = urdr_xq_plan::type_named(&cx.scope().schemas.0, ns, name.local_name())
    {
        let name = QName::new((!ns.is_empty()).then_some(ns), None, name.local_name());
        return Ok(vec![reference(FunctionRef::SchemaConstructor(t, name), cx)]);
    }
    let found = urdr_xq_functions::lookup(ns, name.local_name(), urdr_xq_syntax::Version::V4_0)
        .filter(|f| f.accepts(arity));
    // An expression `xpath:evaluate` compiled asks its caller for the
    // functions the engine does not have (the `function-lookup` option).
    let more = if found.is_none() {
        cx.q.lookup.borrow().clone()
    } else {
        None
    };
    if let Some(more) = more {
        let asked = apply(&more, vec![args[0].clone(), args[1].clone()], cx, span)?;
        return match asked.as_slice() {
            [] | [Item::Function(_)] => Ok(asked),
            _ => Err(type_error(
                "the function-lookup option of xpath:evaluate must give one function or nothing",
                span,
            )),
        };
    }
    Ok(found
        .map(|f| {
            let r = if urdr_xq_functions::builtins::keeps_context(f, arity) {
                FunctionRef::Focused(f, arity)
            } else {
                FunctionRef::Builtin(f, arity)
            };
            vec![reference(r, cx)]
        })
        .unwrap_or_default())
}

// ---- maps and arrays ----

fn single_atomic(v: Vec<Item>, what: &str, span: Span) -> R<AtomicValue> {
    let mut atoms = atomize_all(Box::new(v.into_iter().map(Ok)), span)?;
    if atoms.len() == 1 {
        Ok(atoms.remove(0))
    } else {
        Err(type_error(
            format!("{what} must be a single atomic value"),
            span,
        ))
    }
}

/// `map { k: v, ... }`: duplicate keys are `XQDY0137`.
pub(crate) fn map_constructor(entries: &[(Op, Op)], cx: &Cx<'_>) -> R<Item> {
    let mut m = XdmMap::new();
    for (k, v) in entries {
        // A literal, the commonest key, is taken as it is.
        let key = match &k.kind {
            urdr_xq_plan::OpKind::Literal(key) => key.clone(),
            _ => map_key(values(k, cx)?, k.span)?,
        };
        map_key_is_new(&m, &key, k.span)?;
        // A variable gives the sequence it is bound to, not a copy.
        m.insert(key, crate::eval::argument(v, cx)?);
    }
    Ok(Item::Map(m))
}

/// The key of a map constructor's entry, written at `span`, from the
/// value of its expression.
pub(crate) fn map_key(value: Vec<Item>, span: Span) -> R<AtomicValue> {
    single_atomic(value, "a map key", span)
}

/// Checks that `key`, written at `span`, is not yet a key of the map `m`
/// a map constructor makes.
pub(crate) fn map_key_is_new(m: &XdmMap, key: &AtomicValue, span: Span) -> R<()> {
    if m.contains_key(key) {
        return Err(DynamicError::w3c(
            "XQDY0137",
            "the map constructor has the same key twice",
            span,
        ));
    }
    Ok(())
}

/// `[a, b]` or `array { e }`.
pub(crate) fn array_constructor(members: &[Op], curly: bool, cx: &Cx<'_>) -> R<Vec<Item>> {
    let mut out = Vec::new();
    for m in members {
        let v = values(m, cx)?;
        if curly {
            out.extend(v.into_iter().map(Sequence::one));
        } else {
            out.push(Sequence::from(v));
        }
    }
    Ok(vec![Item::Array(XdmArray::from(out))])
}

/// `base?key` for each map or array in `bases`.
pub(crate) fn lookup(bases: &[Item], key: &LookupKey, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let keys: Option<Vec<AtomicValue>> = match key {
        LookupKey::Wildcard => None,
        LookupKey::Name(n) => Some(vec![AtomicValue::string(&**n)]),
        LookupKey::Integer(i) => Some(vec![AtomicValue::integer(*i)]),
        LookupKey::Expr(e) => Some(atomize_all(eval(e, cx.clone()), e.span)?),
    };
    let mut out = Vec::new();
    for base in bases {
        match base {
            Item::Map(m) => match &keys {
                None => {
                    for (_, v) in m.iter() {
                        out.extend(v.iter().cloned());
                    }
                }
                Some(keys) => {
                    for k in keys {
                        if let Some(v) = m.get(k) {
                            out.extend(v.iter().cloned());
                        }
                    }
                }
            },
            Item::Array(a) => match &keys {
                None => {
                    for m in a.members() {
                        out.extend(m.iter().cloned());
                    }
                }
                Some(keys) => {
                    for k in keys {
                        out.extend(apply(base, vec![vec![Item::Atomic(k.clone())]], cx, span)?);
                    }
                }
            },
            _ => {
                return Err(type_error(
                    "a lookup needs maps or arrays on its left",
                    span,
                ));
            }
        }
    }
    Ok(out)
}

fn one_map(v: &[Item], span: Span) -> R<XdmMap> {
    match v {
        [Item::Map(m)] => Ok(m.clone()),
        _ => Err(type_error("expected a single map", span)),
    }
}

fn one_array(v: &[Item], span: Span) -> R<XdmArray> {
    match v {
        [Item::Array(a)] => Ok(a.clone()),
        _ => Err(type_error("expected a single array", span)),
    }
}

fn members(a: &XdmArray) -> Vec<Vec<Item>> {
    a.members()
        .iter()
        .map(|m| m.iter().cloned().collect())
        .collect()
}

fn array_item(members: Vec<Vec<Item>>) -> Vec<Item> {
    vec![Item::Array(XdmArray::from(
        members.into_iter().map(Sequence::from).collect::<Vec<_>>(),
    ))]
}

/// The `map:` and `array:` functions that call function items.
fn collection_higher_order(
    f: &BuiltinFunction,
    args: &[Vec<Item>],
    cx: &Cx<'_>,
    span: Span,
) -> Option<R<Vec<Item>>> {
    let r = match (f.namespace, f.local) {
        (Namespace::Map, "for-each") => (|| {
            let m = one_map(&args[0], span)?;
            let func = one_function(&args[1], span)?;
            expect_arity(func, 2, span)?;
            let mut out = Vec::new();
            for (k, v) in m.iter() {
                let v = v.iter().cloned().collect();
                out.extend(apply(
                    func,
                    vec![vec![Item::Atomic(k.clone())], v],
                    cx,
                    span,
                )?);
            }
            Ok(out)
        })(),
        (Namespace::Array, "for-each") => (|| {
            let a = one_array(&args[0], span)?;
            let func = one_function(&args[1], span)?;
            expect_arity(func, 1, span)?;
            let out = members(&a)
                .into_iter()
                .map(|m| apply(func, vec![m], cx, span))
                .collect::<R<Vec<_>>>()?;
            Ok(array_item(out))
        })(),
        (Namespace::Array, "filter") => (|| {
            let a = one_array(&args[0], span)?;
            let func = one_function(&args[1], span)?;
            expect_arity(func, 1, span)?;
            let mut out = Vec::new();
            for m in members(&a) {
                if boolean_result(&apply(func, vec![m.clone()], cx, span)?, span)? {
                    out.push(m);
                }
            }
            Ok(array_item(out))
        })(),
        (Namespace::Array, "fold-left" | "fold-right") => (|| {
            let a = one_array(&args[0], span)?;
            let func = one_function(&args[2], span)?;
            expect_arity(func, 2, span)?;
            let mut acc = args[1].clone();
            if f.local == "fold-right" {
                for m in members(&a).into_iter().rev() {
                    acc = apply(func, vec![m, acc], cx, span)?;
                }
            } else {
                for m in members(&a) {
                    acc = apply(func, vec![acc, m], cx, span)?;
                }
            }
            Ok(acc)
        })(),
        (Namespace::Array, "for-each-pair") => (|| {
            let a = one_array(&args[0], span)?;
            let b = one_array(&args[1], span)?;
            let func = one_function(&args[2], span)?;
            expect_arity(func, 2, span)?;
            let out = members(&a)
                .into_iter()
                .zip(members(&b))
                .map(|(x, y)| apply(func, vec![x, y], cx, span))
                .collect::<R<Vec<_>>>()?;
            Ok(array_item(out))
        })(),
        (Namespace::Array, "sort") => (|| {
            let a = one_array(&args[0], span)?;
            // Sort the members as one-item stand-ins: each member is
            // wrapped in an array so `sort` keeps it whole.
            let wrapped: Vec<Item> = a
                .members()
                .iter()
                .map(|m| Item::Array(XdmArray::from(vec![m.clone()])))
                .collect();
            let mut sort_args = vec![wrapped];
            sort_args.extend(args.iter().skip(1).cloned());
            let key = args
                .get(2)
                .map(|k| one_function(k, span))
                .transpose()?
                .cloned();
            let sorted = sort_members(sort_args, key.as_ref(), cx, span)?;
            Ok(array_item(sorted))
        })(),
        _ => return None,
    };
    Some(r)
}

/// `array:sort`: sorts members (each wrapped in a one-member array) by
/// the atomized member or by `key(member)`.
fn sort_members(
    args: Vec<Vec<Item>>,
    key: Option<&Item>,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Vec<Item>>> {
    let mut rows = Vec::new();
    for w in &args[0] {
        let Item::Array(a) = w else { continue };
        let member: Vec<Item> = a.members()[0].iter().cloned().collect();
        let k = match key {
            Some(f) => apply(f, vec![member.clone()], cx, span)?,
            None => member.clone(),
        };
        let k = atomize_all(Box::new(k.into_iter().map(Ok)), span)?;
        rows.push((k, member));
    }
    let tz = cx.q.ctx.implicit_timezone;
    let collation = sort_collation(args.get(1), cx, span)?;
    let rows = crate::flwor::try_sort(rows, |(a, _), (b, _)| {
        for (x, y) in a.iter().zip(b) {
            match crate::flwor::compare_keys(
                &Some(x.clone()),
                &Some(y.clone()),
                tz,
                false,
                &collation,
            )? {
                Ordering::Equal => {}
                o => return Ok(o),
            }
        }
        Ok(a.len().cmp(&b.len()))
    })
    .map_err(|m: String| type_error(format!("sort keys cannot be compared: {m}"), span))?;
    Ok(rows.into_iter().map(|(_, m)| m).collect())
}

/// `fn:transform($options)`, run by the host's [`crate::Transformer`].
fn transform(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let Some([Item::Map(options)]) = args.first().map(Vec::as_slice) else {
        return Err(DynamicError::w3c(
            "XPTY0004",
            "the options of fn:transform must be one map",
            span,
        ));
    };
    let Some(transformer) = cx.q.ctx.transformer.clone() else {
        // Without an XSLT processor the function is missing, not
        // disabled: like any feature not implemented, no `catch` sees it.
        return Err(DynamicError::urdr(
            "NIMP0001",
            "fn:transform needs an XSLT processor, which this host does not offer",
            span,
        ));
    };
    let base = cx.base_uri().map(|b| b.to_string());
    let (result, kept) = transformer
        .transform_kept(options, base.as_deref(), &cx.q.ctx.interrupt)
        .map_err(|mut e| {
            e.span = span;
            e
        })?;
    // What the result holds of those runs can be called for as long as
    // this run's state lives.
    cx.q.kept.lock().extend(kept);
    // `post-process` is applied here, where function items can be
    // called: each result goes through it with its key.
    let post = options.get(&urdr_xdm::AtomicValue::string("post-process"));
    let post = match post.map(Sequence::as_slice) {
        None | Some([]) => return Ok(vec![Item::Map(result)]),
        Some([f @ Item::Function(_)]) => f.clone(),
        Some(_) => {
            return Err(DynamicError::w3c(
                "XPTY0004",
                "the fn:transform option 'post-process' must be a function",
                span,
            ));
        }
    };
    let mut processed = urdr_xdm::XdmMap::new();
    for (key, value) in result.iter() {
        let args = vec![
            vec![Item::Atomic(key.clone())],
            value.iter().cloned().collect(),
        ];
        let out = apply(&post, args, cx, span)?;
        processed.insert(key.clone(), out.into_iter().collect());
    }
    Ok(vec![Item::Map(processed)])
}

/// `urdr:use-accumulators($items as item()*, $names as xs:string*) as
/// item()*`: `$items`, after making only the accumulators named in
/// `$names` (`Q{uri}local`) applicable to the trees of its nodes (XSLT 3.0,
/// section 18.2.2). A tree it never names keeps every accumulator.
fn use_accumulators(mut args: Vec<Vec<Item>>, cx: &Cx<'_>) -> Vec<Item> {
    let names: Arc<[String]> = args
        .get(1)
        .into_iter()
        .flatten()
        .filter_map(|n| match n {
            Item::Atomic(v) => v.as_str().map(str::to_owned),
            _ => None,
        })
        .collect();
    let items = if args.is_empty() {
        Vec::new()
    } else {
        args.swap_remove(0)
    };
    let mut trees = cx.q.accumulators.lock();
    for i in &items {
        if let Item::Node(n) = i {
            trees.insert(n.tree().tree_id(), Arc::clone(&names));
        }
    }
    items
}

/// `urdr:copy-accumulators($copies as item()*, $originals as item()*) as
/// item()*`: returns `$copies`, after recording that each node in it is a
/// copy of the node at the same position in `$originals`, so that it
/// keeps that node's accumulator values (XSLT 3.0 `fn:copy-of`,
/// `fn:snapshot` and `copy-accumulators="yes"`).
fn copy_accumulators(mut args: Vec<Vec<Item>>, cx: &Cx<'_>) -> Vec<Item> {
    let originals = if args.len() > 1 {
        args.swap_remove(1)
    } else {
        Vec::new()
    };
    let copies = if args.is_empty() {
        Vec::new()
    } else {
        args.swap_remove(0)
    };
    let mut map = cx.q.copies.lock();
    for (c, o) in copies.iter().zip(&originals) {
        if let (Item::Node(c), Item::Node(o)) = (c, o)
            && c != o
        {
            map.insert(c.to_sent(), o.to_sent());
        }
    }
    copies
}

/// `urdr:accumulator-original($node as node()) as node()`: the node whose
/// accumulator values `$node` has. For a node inside a copy that
/// `urdr:copy-accumulators` recorded, that is the node at the same place
/// in the original; otherwise it is `$node` itself.
fn accumulator_original(args: &[Vec<Item>], cx: &Cx<'_>) -> Vec<Item> {
    let Some([Item::Node(n)]) = args.first().map(Vec::as_slice) else {
        return args.first().cloned().unwrap_or_default();
    };
    let map = cx.q.copies.lock();
    let mut node = n.clone();
    // A copy of a copy leads back further; a bound keeps a cycle finite.
    for _ in 0..64 {
        match original_of(&node, &map) {
            Some(o) if o != node => node = o,
            _ => break,
        }
    }
    vec![Item::Node(node)]
}

/// The node at the place of `n` in the original of the nearest recorded
/// copy among `n` and its ancestors, if there is one.
fn original_of(
    n: &urdr_xdm::NodeHandle,
    map: &std::collections::HashMap<urdr_xdm::SentNode, urdr_xdm::SentNode>,
) -> Option<urdr_xdm::NodeHandle> {
    if map.is_empty() {
        return None;
    }
    // The way down from the copy to `n`: child positions, and an
    // attribute's position last.
    let mut path = Vec::new();
    let mut at = n.clone();
    loop {
        if let Some(o) = map.get(&at.to_sent()) {
            let mut node = o.to_local();
            for step in path.iter().rev() {
                node = match step {
                    Step::Child(i) => node.children().nth(*i)?,
                    Step::Attribute(i) => node.attributes().nth(*i)?,
                };
            }
            return Some(node);
        }
        let parent = at.parent()?;
        let step = if at.kind() == urdr_xdm::NodeKind::Attribute {
            Step::Attribute(parent.attributes().position(|a| a == at)?)
        } else {
            Step::Child(parent.children().position(|c| c == at)?)
        };
        path.push(step);
        at = parent;
    }
}

enum Step {
    Child(usize),
    Attribute(usize),
}

/// `urdr:guard($key as xs:string, $code as xs:string, $f as function()
/// as item()*) as item()*`: the result of `$f()`, unless a call with the
/// same `$key` is being evaluated already, which raises the error `$code`
/// (in the `err` namespace). XSLT uses it for circularities that must be
/// errors rather than endless recursion: `XTDE3400` for an accumulator
/// rule that reads its own accumulator and `XTDE0640` for a key that uses
/// itself.
fn guard(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let text = |i: usize| match args.get(i).map(Vec::as_slice) {
        Some([Item::Atomic(a)]) => a.as_str().map(str::to_owned),
        _ => None,
    };
    let (Some(key), Some(code)) = (text(0), text(1)) else {
        return Err(type_error(
            "urdr:guard takes a key and an error code, each one string",
            span,
        ));
    };
    let f = one_function(args.get(2).map_or(&[][..], Vec::as_slice), span)?;
    expect_arity(f, 0, span)?;
    if !cx.q.guards.borrow_mut().insert(key.clone()) {
        let code = urdr_xdm::QName::new(Some(crate::ERR_NAMESPACE), Some("err"), &code);
        let message = format!("a circularity: {key} is needed in the course of its own evaluation");
        return Err(raise(
            vec![
                vec![Item::Atomic(AtomicValue::qname(code))],
                vec![Item::Atomic(AtomicValue::string(message))],
            ],
            span,
        ));
    }
    let r = apply(f, Vec::new(), cx, span);
    cx.q.guards.borrow_mut().remove(&key);
    r
}

/// `urdr:result-document($uri as xs:string, $result as item()) as
/// item()`: `$result`, after noting that the result document `$uri` is
/// finished. A second call with the same `$uri` in one run raises
/// `err:XTDE1490` where it stands (XSLT 3.0, section 25.1), so a `catch`
/// around it sees the error. `urdr:result-documents()` gives every
/// `$result` noted so far, in the order of the calls.
///
/// The note belongs to the run, not to a value: an error that a `catch`
/// takes away drops what its `try` had evaluated, but not the notes.
/// XSLT uses the pair for `xsl:result-document` inside `xsl:try`: a
/// result document finished before the error stays (decision
/// `result-documents-in-try`).
fn result_document(mut args: Vec<Vec<Item>>, cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let uri = match args.first().map(Vec::as_slice) {
        Some([Item::Atomic(a)]) => a.as_str().map(str::to_owned),
        _ => None,
    };
    let (Some(uri), Some([_])) = (uri, args.get(1).map(Vec::as_slice)) else {
        return Err(type_error(
            "urdr:result-document takes a URI, one string, and one item",
            span,
        ));
    };
    let result = args.swap_remove(1);
    // Reusing a kept result of a function that made this call would
    // skip the note.
    cx.q.traces.set(cx.q.traces.get() + 1);
    let mut known = cx.q.result_documents.lock();
    if known.uris.contains(&uri) {
        return Err(DynamicError::w3c(
            "XTDE1490",
            format!("two result documents have the URI '{uri}'"),
            span,
        ));
    }
    known.uris.insert(uri);
    known.finished.extend(result.iter().map(Item::to_sent));
    Ok(result)
}

/// `urdr:accumulator-applicable($node as node(), $name as xs:string) as
/// xs:boolean`: whether the accumulator named `$name` (`Q{uri}local`)
/// applies to the tree of `$node`.
fn accumulator_applicable(args: &[Vec<Item>], cx: &Cx<'_>) -> Vec<Item> {
    let applicable = match (
        args.first().map(Vec::as_slice),
        args.get(1).map(Vec::as_slice),
    ) {
        (Some([Item::Node(n)]), Some([Item::Atomic(name)])) => {
            match cx.q.accumulators.lock().get(&n.tree().tree_id()) {
                Some(names) => name
                    .as_str()
                    .is_some_and(|name| names.iter().any(|a| a == name)),
                None => true,
            }
        }
        _ => true,
    };
    vec![Item::Atomic(AtomicValue::boolean(applicable))]
}
