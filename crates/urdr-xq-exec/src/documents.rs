//! `fn:doc`, `fn:doc-available`, `fn:collection` and `fn:uri-collection`:
//! the functions that return stored documents, answered from the
//! [`AvailableDocuments`](crate::AvailableDocuments) the host supplies.

use std::sync::Arc;

use urdr_xdm::{AtomicType, AtomicValue, Item};
use urdr_xq_plan::Span;

use crate::eval::{Cx, R, atomize_all};
use crate::{DynamicError, LateItems};

/// The functions of the `fn` namespace that [`call`] answers.
pub(crate) const FUNCTIONS: &[&str] = &["doc", "doc-available", "collection", "uri-collection"];

/// Runs one of the document functions, or `None` if `local` is not one.
pub(crate) fn call(
    local: &str,
    args: &[Vec<Item>],
    cx: &Cx<'_>,
    span: Span,
) -> Option<R<Vec<Item>>> {
    if !FUNCTIONS.contains(&local) {
        return None;
    }
    Some(run(local, args, cx, span))
}

/// What a turn of a divided loop that is behind does with a call of one
/// of the document functions ([`behind`]).
pub(crate) enum Behind {
    /// The call's result: the host has the document at hand.
    Found(Vec<Item>),
    /// The call is made now, beside the turns before this one.
    Ask,
    /// The turn waits for the turns before it and then makes the call.
    Wait,
}

/// What a turn that is behind does with the call `local(args)`.
///
/// `fn:doc` and `fn:doc-available` need not wait in two cases. Where the
/// host has the document at hand
/// ([`AvailableDocuments::doc_at_hand`](crate::AvailableDocuments::doc_at_hand)),
/// the call reads and writes nothing the threads of a run share, and
/// its result is given here. Where the host reads the document the same
/// whenever it is asked
/// ([`AvailableDocuments::doc_out_of_turn`](crate::AvailableDocuments::doc_out_of_turn)),
/// the call is made at once, so the turns of a loop that each open a
/// document of their own read them at the same time. A call that asks
/// the host for nothing (no URI, or one that is not valid) is made at
/// once too. Every other call waits.
pub(crate) fn behind(local: &str, args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> Behind {
    if !matches!(local, "doc" | "doc-available") {
        return Behind::Wait;
    }
    let Ok(Ok(Some(uri))) = resolved_uri(local, args, cx, span) else {
        return Behind::Ask;
    };
    let Some(documents) = available(cx) else {
        return Behind::Ask;
    };
    if let Some(node) = documents.doc_at_hand(&uri) {
        return Behind::Found(vec![if local == "doc" {
            Item::Node(node)
        } else {
            Item::Atomic(AtomicValue::boolean(true))
        }]);
    }
    if documents.doc_out_of_turn(&uri) {
        Behind::Ask
    } else {
        Behind::Wait
    }
}

/// How many items `fn:collection(args)` gives, for a call that is only
/// counted: asks the host for the number
/// ([`AvailableDocuments::collection_count`](crate::AvailableDocuments::collection_count)),
/// which may know it without the documents, and counts the items when it
/// has none. Fails as the call itself would.
pub(crate) fn collection_size(args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<usize> {
    let uri = match resolved_uri("collection", args, cx, span)? {
        Ok(uri) => uri,
        Err(items) => return Ok(items.len()),
    };
    let with_span = |mut e: DynamicError| {
        e.span = span;
        e
    };
    let d = available(cx).ok_or_else(|| unavailable(&what(uri.as_deref()), span))?;
    match d.collection_count(uri.as_deref()) {
        Some(n) => n.map_err(with_span),
        None => d
            .collection_items(uri.as_deref())
            .map(|items| items.len())
            .map_err(with_span),
    }
}

/// The items of `fn:collection(args)`, if the host reads them as the
/// query comes to them
/// ([`AvailableDocuments::collection_late`](crate::AvailableDocuments::collection_late)).
/// `None` also where the call fails, which the call itself then does.
pub(crate) fn collection_late(
    args: &[Vec<Item>],
    cx: &Cx<'_>,
    span: Span,
) -> Option<Arc<dyn LateItems>> {
    let uri = resolved_uri("collection", args, cx, span).ok()?.ok()?;
    available(cx)?.collection_late(uri.as_deref())
}

/// The URI function `local` is called with, resolved; `None` for no
/// argument or the empty sequence. `Err` holds the function's result
/// when the URI already decides it.
fn resolved_uri(
    local: &str,
    args: &[Vec<Item>],
    cx: &Cx<'_>,
    span: Span,
) -> R<Result<Option<String>, Vec<Item>>> {
    let uri = match args.first() {
        Some(arg) => uri_argument(arg, span)?,
        None => None,
    };
    // A relative URI resolves against the static base URI, if any, for
    // documents and collections alike (F&O 3.1, sections 14.6.1 and
    // 14.6.6).
    Ok(Ok(match uri {
        Some(u) => match crate::resources::resolve(&u, cx) {
            Ok(r) => Some(r),
            Err(_) if local == "doc-available" => {
                return Ok(Err(vec![Item::Atomic(AtomicValue::boolean(false))]));
            }
            Err(why) => {
                let (code, what) = if matches!(local, "doc" | "doc-available") {
                    ("FODC0005", "document")
                } else {
                    ("FODC0004", "collection")
                };
                return Err(DynamicError::w3c(
                    code,
                    format!("'{u}' is not a valid {what} URI: {why}"),
                    span,
                ));
            }
        },
        None => None,
    }))
}

fn run(local: &str, args: &[Vec<Item>], cx: &Cx<'_>, span: Span) -> R<Vec<Item>> {
    let uri = match resolved_uri(local, args, cx, span)? {
        Ok(uri) => uri,
        Err(result) => return Ok(result),
    };
    let with_span = |mut e: DynamicError| {
        e.span = span;
        e
    };
    let documents = available(cx);
    match local {
        "doc-available" => Ok(vec![Item::Atomic(AtomicValue::boolean(
            uri.is_some_and(|u| documents.is_some_and(|d| d.doc_available(&u))),
        ))]),
        // `fn:doc(())` is the empty sequence.
        "doc" => match uri {
            None => Ok(Vec::new()),
            // The host may read the document on threads of the run
            // (`lend_threads`).
            Some(u) => {
                let documents =
                    documents.ok_or_else(|| unavailable(&format!("document {u:?}"), span))?;
                cx.q.permits()
                    .calling(|| documents.doc(&u))
                    .map(|n| vec![Item::Node(n)])
                    .map_err(with_span)
            }
        },
        "collection" => {
            let d = documents.ok_or_else(|| unavailable(&what(uri.as_deref()), span))?;
            d.collection_items(uri.as_deref()).map_err(with_span)
        }
        _ => {
            let d = documents.ok_or_else(|| unavailable(&what(uri.as_deref()), span))?;
            let uris = d.uri_collection(uri.as_deref()).map_err(with_span)?;
            Ok(uris
                .into_iter()
                .map(|u| Item::Atomic(AtomicValue::any_uri(u)))
                .collect())
        }
    }
}

/// The available documents for the code `cx` runs: the host's set that
/// the static scope of the code names
/// ([`DynamicContext::document_sets`](crate::DynamicContext::document_sets)),
/// else the documents of the dynamic context.
fn available<'a>(cx: &Cx<'a>) -> Option<&'a dyn crate::AvailableDocuments> {
    let ctx = cx.q.ctx;
    usize::try_from(cx.scope().documents)
        .ok()
        .and_then(|n| n.checked_sub(1))
        .and_then(|n| ctx.document_sets.get(n))
        .or(ctx.documents.as_ref())
        .map(|d| &**d)
}

fn what(uri: Option<&str>) -> String {
    uri.map_or_else(
        || "the default collection".to_owned(),
        |u| format!("collection {u:?}"),
    )
}

fn unavailable(what: &str, span: Span) -> DynamicError {
    DynamicError::w3c(
        "FODC0002",
        format!("{what} is not available: this query has no stored documents"),
        span,
    )
}

/// The `xs:string?` argument: `None` for the empty sequence.
fn uri_argument(arg: &[Item], span: Span) -> R<Option<String>> {
    let atoms = atomize_all(Box::new(arg.iter().cloned().map(Ok)), span)?;
    match atoms.as_slice() {
        [] => Ok(None),
        [a] if [
            AtomicType::String,
            AtomicType::UntypedAtomic,
            AtomicType::AnyUri,
        ]
        .iter()
        .any(|t| a.type_annotation().is_subtype_of(*t)) =>
        {
            Ok(a.as_str().map(str::to_owned))
        }
        _ => Err(DynamicError::w3c(
            "XPTY0004",
            "a document or collection URI must be a single string",
            span,
        )),
    }
}
