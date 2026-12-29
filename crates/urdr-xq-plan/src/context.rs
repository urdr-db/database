//! What a query needs of the document of its context item, so that a host
//! can give it only part of that document (decision `context-reads`).

use std::collections::BTreeSet;

use crate::visit::children;
use crate::{LookupKey, Op, OpKind};

/// How a query uses the context item the host gives it, as
/// [`context_use`] works it out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextUse {
    /// Whether the query looks at the context item itself: with `.`, with
    /// a step (`entry/lemma`), a path from the root no index answers, or
    /// by declaring its type. Index scans (`//entry[@id = "e5"]`) do not
    /// count: their nodes are the host's to find.
    pub read: bool,
    /// Whether an index scan of the context node's document runs where
    /// the query has set another context item, as in
    /// `doc("a.xml")//x/(//y)`: it then asks for `y` elements of `a.xml`.
    pub inner_scans: bool,
}

/// Works out how a query uses the context item the host gives it.
///
/// Every operator evaluates its operands with the context item it has
/// itself, but for steps, predicates and the right side of `!`, which
/// get one from the left, `transform with`, whose changes get the copy,
/// and the bodies of functions, which have none. A global variable is
/// evaluated with the host's, wherever it is asked for.
#[must_use]
pub fn context_use(op: &Op) -> ContextUse {
    let mut found = ContextUse::default();
    walk(op, true, &mut found);
    found
}

/// `given` says whether `op` is evaluated with the host's context item.
fn walk(op: &Op, given: bool, found: &mut ContextUse) {
    match &op.kind {
        OpKind::ContextItem | OpKind::Root => found.read |= given,
        OpKind::AxisStep { predicates, .. } => {
            found.read |= given;
            for p in predicates {
                walk(p, false, found);
            }
        }
        OpKind::Lookup { base: None, key } => {
            found.read |= given;
            if let LookupKey::Expr(e) = key {
                walk(e, given, found);
            }
        }
        OpKind::IndexScan { source, value, .. } => {
            match source {
                Some(source) => walk(source, given, found),
                None => found.inner_scans |= !given,
            }
            if let Some(v) = value {
                walk(&v.value, given, found);
            }
        }
        OpKind::RangeScan { lower, upper, .. } => {
            found.inner_scans |= !given;
            for value in lower.values().iter().chain(upper.values()) {
                walk(value, given, found);
            }
        }
        OpKind::Path {
            input: from,
            step: to,
        }
        | OpKind::Filter {
            input: from,
            predicate: to,
        }
        | OpKind::SimpleMap {
            input: from,
            mapping: to,
        }
        | OpKind::TransformWith {
            base: from,
            modify: to,
            ..
        } => {
            walk(from, given, found);
            walk(to, false, found);
        }
        OpKind::InlineFunction(f) => walk(&f.body, false, found),
        // What it refers to may read the focus where it is made.
        OpKind::FunctionRef(_) => found.read |= given,
        OpKind::Program {
            functions,
            context_item,
            body,
            ..
        } => {
            // Its type is checked, which may look into the document, and
            // its value replaces the host's.
            found.read |= context_item.is_some();
            for f in functions.iter().filter_map(|f| f.body.as_deref()) {
                walk(f, false, found);
            }
            walk(body, true, found);
        }
        OpKind::Variable { .. } => {
            for c in children(op) {
                walk(c, true, found);
            }
        }
        OpKind::FullTextScan { source, .. } => {
            walk(source, given, found);
            for c in children(op) {
                walk(c, given, found);
            }
        }
        _ => {
            for c in children(op) {
                walk(c, given, found);
            }
        }
    }
}

/// The scans of the context node's document that the evaluator asks the
/// host for, when `answered` says which the host has a result for: the
/// path scan inside an answered range scan is not among them. `None` when
/// one has no result, since its path is then walked in the document.
#[must_use]
pub fn context_scans(op: &Op, answered: &impl Fn(usize) -> bool) -> Option<BTreeSet<usize>> {
    let mut out = BTreeSet::new();
    collect(op, answered, &mut out).then_some(out)
}

fn collect(op: &Op, answered: &impl Fn(usize) -> bool, out: &mut BTreeSet<usize>) -> bool {
    match &op.kind {
        OpKind::RangeScan { id, .. } if answered(*id) => {
            out.insert(*id);
            true
        }
        OpKind::IndexScan {
            id, source: None, ..
        } => {
            out.insert(*id);
            answered(*id)
        }
        _ => children(op).into_iter().all(|c| collect(c, answered, out)),
    }
}
