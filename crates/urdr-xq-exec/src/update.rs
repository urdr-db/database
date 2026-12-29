//! Updating expressions (XQuery Update Facility 3.0, chapter 5).
//!
//! An updating expression changes nothing while the query runs: it checks
//! its operands, copies the nodes it inserts, and adds update primitives
//! to the run's pending update list ([`Query::pending`]), then returns the
//! empty sequence. The host applies the list when the query has finished
//! ([`crate::evaluate_updating`]).
//!
//! `copy … modify … return` and `transform with` are the exception: they
//! collect the primitives of their `modify` clause in a list of their own
//! and apply it at once to the copies they made, so the `return` clause
//! sees the changed copies.
//!
//! [`Query::pending`]: crate::eval::Query

use urdr_xdm::{Item, NodeHandle, NodeKind, Sequence};
use urdr_xq_plan::{CopyNamespaces, InsertPosition, LocalVar, Namespaces, Op, Span};
use urdr_xq_update::{InsertPlace, PendingUpdates, Primitive, UpdateError};

use crate::DynamicError;
use crate::construct::{deep_copy, new_name, untyped_copy, update_content, update_text};
use crate::eval::{Cx, Env, Focus, R, values};

/// Adds `primitive` to the pending updates, with the revalidation mode of
/// the module that makes it.
fn push(cx: &Cx<'_>, primitive: Primitive) {
    let mut pending = cx.q.pending.borrow_mut();
    if pending.revalidation().is_none()
        && let Some(mode) = &cx.scope().revalidation
    {
        pending.set_revalidation(crate::validate::revalidation(mode, cx));
    }
    pending.push(primitive);
}

/// Records that the pending updates follow `copy-namespaces …,
/// no-inherit` when `mode` says so.
fn follow(cx: &Cx<'_>, mode: CopyNamespaces) {
    if !mode.inherit {
        cx.q.pending.borrow_mut().set_no_inherit();
    }
}

fn update_error(e: UpdateError, span: Span) -> DynamicError {
    DynamicError::w3c(e.code, e.message, span)
}

/// The single node a target expression gives: `XUDY0027` for none, the
/// `wrong` error for anything else that is not one node of the `allowed`
/// kinds.
fn single_target(
    target: &Op,
    allowed: &[NodeKind],
    wrong: &'static str,
    what: &str,
    cx: &Cx<'_>,
) -> R<NodeHandle> {
    let mut items = values(target, cx)?;
    if items.is_empty() {
        return Err(DynamicError::w3c(
            "XUDY0027",
            format!("the target of {what} is empty"),
            target.span,
        ));
    }
    if items.len() == 1
        && let Item::Node(n) = items.remove(0)
        && allowed.contains(&n.kind())
    {
        return Ok(n);
    }
    Err(DynamicError::w3c(
        wrong,
        format!("the target of {what} must be a single node of a kind it can change"),
        target.span,
    ))
}

/// `insert node(s) source position target` (section 5.1).
pub(crate) fn insert(
    source: &Op,
    position: InsertPosition,
    target: &Op,
    mode: CopyNamespaces,
    cx: &Cx<'_>,
    span: Span,
) -> R<()> {
    let content = update_content(values(source, cx)?, mode, cx, source.span)?;
    follow(cx, mode);
    if content.attribute_after_other {
        return Err(DynamicError::w3c(
            "XUTY0004",
            "an attribute node follows other nodes in the inserted content",
            source.span,
        ));
    }
    let (into, place) = match position {
        InsertPosition::Into => (true, InsertPlace::Into),
        InsertPosition::AsFirstInto => (true, InsertPlace::AsFirst),
        InsertPosition::AsLastInto => (true, InsertPlace::AsLast),
        InsertPosition::Before => (false, InsertPlace::Before),
        InsertPosition::After => (false, InsertPlace::After),
    };
    let target = if into {
        single_target(
            target,
            &[NodeKind::Element, NodeKind::Document],
            "XUTY0005",
            "insert … into",
            cx,
        )?
    } else {
        single_target(
            target,
            &[
                NodeKind::Element,
                NodeKind::Text,
                NodeKind::Comment,
                NodeKind::ProcessingInstruction,
            ],
            "XUTY0006",
            "insert … before or after",
            cx,
        )?
    };
    if !into {
        // Before or after needs a parent, even with nothing to insert.
        let parent = target.parent().ok_or_else(|| {
            DynamicError::w3c(
                "XUDY0029",
                "the target of insert … before or after has no parent",
                span,
            )
        })?;
        if !content.attributes.is_empty() && parent.kind() == NodeKind::Document {
            return Err(DynamicError::w3c(
                "XUDY0030",
                "attributes cannot be inserted next to a child of a document node",
                span,
            ));
        }
    } else if !content.attributes.is_empty() && target.kind() == NodeKind::Document {
        return Err(DynamicError::w3c(
            "XUTY0022",
            "attributes cannot be inserted into a document node",
            span,
        ));
    }
    let only_attributes = content.nodes.is_empty() && !content.attributes.is_empty();
    if !content.attributes.is_empty() {
        let owner = if into {
            target.clone()
        } else {
            target.parent().unwrap_or_else(|| target.clone())
        };
        push(
            cx,
            Primitive::InsertAttributes {
                target: owner,
                attributes: content.attributes,
            },
        );
    }
    // An insert of nothing still names its target, which `copy … modify`
    // checks (`XUDY0014`).
    if !only_attributes {
        push(
            cx,
            Primitive::Insert {
                target,
                place,
                content: content.nodes,
            },
        );
    }
    Ok(())
}

/// `delete node(s) target` (section 5.2).
pub(crate) fn delete(target: &Op, cx: &Cx<'_>) -> R<()> {
    for item in values(target, cx)? {
        let Item::Node(n) = item else {
            return Err(DynamicError::w3c(
                "XUTY0007",
                "only nodes can be deleted",
                target.span,
            ));
        };
        push(cx, Primitive::Delete { target: n });
    }
    Ok(())
}

const REPLACEABLE: &[NodeKind] = &[
    NodeKind::Element,
    NodeKind::Attribute,
    NodeKind::Text,
    NodeKind::Comment,
    NodeKind::ProcessingInstruction,
];

/// `replace node target with replacement` (section 5.3.1).
pub(crate) fn replace_node(
    target: &Op,
    replacement: &Op,
    mode: CopyNamespaces,
    cx: &Cx<'_>,
    span: Span,
) -> R<()> {
    let content = update_content(values(replacement, cx)?, mode, cx, replacement.span)?;
    follow(cx, mode);
    let target = single_target(target, REPLACEABLE, "XUTY0008", "replace node", cx)?;
    if target.parent().is_none() {
        return Err(DynamicError::w3c(
            "XUDY0009",
            "the node to replace has no parent",
            span,
        ));
    }
    let replacement = if target.kind() == NodeKind::Attribute {
        if !content.nodes.is_empty() {
            return Err(DynamicError::w3c(
                "XUTY0011",
                "an attribute can only be replaced by attributes",
                span,
            ));
        }
        content.attributes
    } else {
        if !content.attributes.is_empty() {
            return Err(DynamicError::w3c(
                "XUTY0010",
                "only an attribute can be replaced by attributes",
                span,
            ));
        }
        content.nodes
    };
    push(
        cx,
        Primitive::ReplaceNode {
            target,
            replacement,
        },
    );
    Ok(())
}

/// `replace value of node target with value` (section 5.3.2).
pub(crate) fn replace_value(target: &Op, value: &Op, cx: &Cx<'_>, span: Span) -> R<()> {
    let text = update_text(value, cx)?;
    let target = single_target(target, REPLACEABLE, "XUTY0008", "replace value of node", cx)?;
    match target.kind() {
        NodeKind::Element => {
            push(cx, Primitive::ReplaceElementContent { target, text });
            return Ok(());
        }
        NodeKind::Comment if text.contains("--") || text.ends_with('-') => {
            return Err(DynamicError::w3c(
                "XQDY0072",
                "a comment cannot contain '--' or end with '-'",
                span,
            ));
        }
        NodeKind::ProcessingInstruction if text.contains("?>") => {
            return Err(DynamicError::w3c(
                "XQDY0026",
                "a processing instruction cannot contain '?>'",
                span,
            ));
        }
        _ => {}
    }
    push(
        cx,
        Primitive::ReplaceValue {
            target,
            value: text,
        },
    );
    Ok(())
}

/// `rename node target as name` (section 5.4).
pub(crate) fn rename(
    target: &Op,
    name: &Op,
    namespaces: &Namespaces,
    mode: CopyNamespaces,
    cx: &Cx<'_>,
    span: Span,
) -> R<()> {
    follow(cx, mode);
    let target = single_target(
        target,
        &[
            NodeKind::Element,
            NodeKind::Attribute,
            NodeKind::ProcessingInstruction,
        ],
        "XUTY0012",
        "rename node",
        cx,
    )?;
    let name = new_name(target.kind(), name, namespaces, cx, span)?;
    push(cx, Primitive::Rename { target, name });
    Ok(())
}

/// Runs `f` with an empty pending update list of its own, and returns
/// what it added to the list. The run's list is put back either way.
fn isolated<T>(cx: &Cx<'_>, f: impl FnOnce() -> R<T>) -> R<(T, PendingUpdates)> {
    let outer = std::mem::take(&mut *cx.q.pending.borrow_mut());
    let result = f();
    let inner = std::mem::replace(&mut *cx.q.pending.borrow_mut(), outer);
    result.map(|t| (t, inner))
}

/// Applies the updates of a `modify` clause to `copies` (the roots of the
/// copies it may change), and returns the changed roots in the same
/// order.
fn modify_copies(pul: &PendingUpdates, copies: &[NodeHandle], span: Span) -> R<Vec<NodeHandle>> {
    for p in pul.primitives() {
        let Some(target) = p.node_target() else {
            return Err(DynamicError::w3c(
                "XUDY0037",
                "the modify clause of a copy expression cannot call fn:put \
                 or change stored documents",
                span,
            ));
        };
        if !copies.contains(&target.root()) {
            return Err(DynamicError::w3c(
                "XUDY0014",
                "the modify clause can only change the copies its expression made",
                span,
            ));
        }
    }
    let applied = urdr_xq_update::apply(pul).map_err(|e| update_error(e, span))?;
    Ok(copies
        .iter()
        .map(|c| applied.new_root(c).unwrap_or(c).clone())
        .collect())
}

/// The single node a copy source gives, copied (`XUTY0013` otherwise).
/// The copy is untyped, whatever the construction mode: elements
/// `xs:untyped`, attributes `xs:untypedAtomic`, and only `xml:id` an ID
/// (XQUF 3.0, section 5.6). XSLT's deep copies follow the construction
/// mode instead ([`urdr_xq_plan::StaticScope::typed_copy_clauses`]).
fn copy_source(items: Vec<Item>, copy: CopyNamespaces, cx: &Cx<'_>, span: Span) -> R<NodeHandle> {
    match items.as_slice() {
        [Item::Node(n)] if cx.scope().typed_copy_clauses => deep_copy(n, copy, cx, span),
        [Item::Node(n)] => untyped_copy(n, copy, cx, span),
        _ => Err(DynamicError::w3c(
            "XUTY0013",
            "a copy source must be exactly one node",
            span,
        )),
    }
}

/// `copy $v := source, … modify m`: copies the sources, applies the
/// updates `m` makes to the copies, and returns the variables bound to the
/// changed copies, for the `return` clause (section 5.6).
pub(crate) fn copy_modify(
    copies: &[(LocalVar, Op)],
    modify: &Op,
    mode: CopyNamespaces,
    cx: &Cx<'_>,
    span: Span,
) -> R<Env> {
    let mut env = cx.env.clone();
    let mut roots = Vec::with_capacity(copies.len());
    for (var, source) in copies {
        let items = values(source, &cx.with_env(env.clone()))?;
        let copy = copy_source(items, mode, cx, source.span)?;
        env = env.bind(var.id, Sequence::one(Item::Node(copy.clone())));
        roots.push(copy);
    }
    let inner = cx.with_env(env.clone());
    let ((), pul) = isolated(cx, || values(modify, &inner).map(|_| ()))?;
    let changed = modify_copies(&pul, &roots, span)?;
    for ((var, _), (old, new)) in copies.iter().zip(roots.iter().zip(changed)) {
        if *old != new {
            env = env.bind(var.id, Sequence::one(Item::Node(new)));
        }
    }
    Ok(env)
}

/// `base transform with { modify }`: each item of `base` copied, and the
/// copy changed by `modify` with it as the context item (section 5.7).
pub(crate) fn transform_with(
    base: &Op,
    modify: &Op,
    mode: CopyNamespaces,
    cx: &Cx<'_>,
    span: Span,
) -> R<Vec<Item>> {
    let items = values(base, cx)?;
    let size = items.len();
    let mut out = Vec::with_capacity(size);
    for (i, item) in items.into_iter().enumerate() {
        let copy = copy_source(vec![item], mode, cx, base.span)?;
        let inner = cx.with_focus(Focus::sized(Item::Node(copy.clone()), i + 1, size));
        let ((), pul) = isolated(cx, || values(modify, &inner).map(|_| ()))?;
        let changed = modify_copies(&pul, std::slice::from_ref(&copy), span)?;
        out.extend(changed.into_iter().map(Item::Node));
    }
    Ok(out)
}

/// `invoke updating f(args)`: a dynamic call of a function that may be
/// updating or not (section 5.5: it "can invoke either an updating function
/// or a simple function").
pub(crate) fn invoke_updating(function: &Op, args: &[Op], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let mut f = values(function, cx)?;
    if f.len() != 1 {
        return Err(DynamicError::w3c(
            "XPTY0004",
            "a dynamic function call needs exactly one function",
            span,
        ));
    }
    let f = f.remove(0);
    let args = args.iter().map(|a| values(a, cx)).collect::<R<Vec<_>>>()?;
    crate::functions::apply(&f, args, cx, span)
}

/// `fn:put(node, uri)` (XQuery Update 3.0, section 6.1): records that
/// `node` is to be stored under `uri`, resolved against the static base
/// URI. Urdr stores document and element nodes only (`FOUP0001`); an
/// invalid URI raises `FOUP0002`.
pub(crate) fn put(node: &Op, uri: &Op, cx: &Cx<'_>, span: Span) -> R<()> {
    let node = match values(node, cx)?.as_slice() {
        [Item::Node(n)] if matches!(n.kind(), NodeKind::Document | NodeKind::Element) => n.clone(),
        _ => {
            return Err(DynamicError::w3c(
                "FOUP0001",
                "fn:put stores a single document or element node",
                span,
            ));
        }
    };
    let uri = target_uri(uri, cx, span)?;
    push(cx, Primitive::Put { node, uri });
    Ok(())
}

/// `urdr:delete-document(uri)` (decision U-D4): records that the stored
/// document `uri`, resolved as for `fn:put`, is to be deleted.
pub(crate) fn delete_document(uri: &Op, cx: &Cx<'_>, span: Span) -> R<()> {
    let uri = target_uri(uri, cx, span)?;
    push(cx, Primitive::DeleteDocument { uri });
    Ok(())
}

/// `urdr:rename-document(uri, to)` (decision U-D4): records that the
/// stored document `uri` is to move to `to`, both resolved as for
/// `fn:put`.
pub(crate) fn rename_document(uri: &Op, to: &Op, cx: &Cx<'_>, span: Span) -> R<()> {
    let uri = target_uri(uri, cx, span)?;
    let to = target_uri(to, cx, span)?;
    push(cx, Primitive::RenameDocument { uri, to });
    Ok(())
}

/// The URI argument of `fn:put` and the document functions, resolved
/// against the static base URI. Without a base URI it stays as it is,
/// for the host to read (Urdr's engine names stored documents
/// `database/path`, decision `collection-uris`). `FOUP0002` if it is not
/// a valid URI.
fn target_uri(uri: &Op, cx: &Cx<'_>, span: Span) -> R<String> {
    let text = update_text(uri, cx)?;
    let invalid = |why: &str| {
        DynamicError::w3c(
            "FOUP0002",
            format!("'{text}' is not a valid URI: {why}"),
            span,
        )
    };
    match cx.base_uri() {
        Some(base) => {
            urdr_xq_functions::builtins::resolve_uri(&text, base).map_err(|e| invalid(e.message()))
        }
        None if urdr_xq_functions::builtins::valid_reference(&text) => Ok(text.clone()),
        None => Err(invalid("it has characters a URI cannot hold")),
    }
}
