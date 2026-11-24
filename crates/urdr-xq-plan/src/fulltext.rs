//! The full-text hook (FT-03): `ft:search` answered by a full-text index.
//!
//! A call `ft:search($nodes, $query, $options?)` can be answered by a
//! host's full-text index when `$nodes` is a path that the path index hook
//! turned into an [`OpKind::IndexScan`] from a call of `fn:doc` or
//! `fn:collection` with no value key, or a union of such scans from the
//! same call, and `$query` is a literal or an external variable, which the
//! host can evaluate before the query runs. [`fulltext_candidates`] lists
//! such calls; [`use_fulltext_indexes`] asks the host which of its indexes
//! answers each, and replaces those calls by [`OpKind::FullTextScan`]s
//! naming the index. Calls no index answers stay as they are, and search
//! the nodes directly.

use std::sync::Arc;

use urdr_xdm::Payload;
use urdr_xq_functions::Namespace;

use crate::index::IndexPath;
use crate::visit::{children, map_children};
use crate::{Op, OpKind, SetOp, VarSource};

/// A call of `ft:search` that a full-text index could answer, as listed by
/// [`fulltext_candidates`] and passed to the chooser of
/// [`use_fulltext_indexes`].
#[derive(Debug, Clone)]
pub struct FullTextCandidate<'a> {
    /// The `fn:doc` or `fn:collection` call the searched paths start from.
    pub source: &'a Op,
    /// The searched paths: the units, if an index answers. Each is the
    /// path of one [`OpKind::IndexScan`], so without duplicates the union
    /// of their nodes is the searched nodes.
    pub paths: Vec<IndexPath>,
    /// The query: a literal or an external variable.
    pub query: &'a Op,
    /// The `limit` option, when the options are a map constructor whose
    /// `limit` entry is a non-negative integer literal.
    pub limit: Option<usize>,
}

/// An [`OpKind::FullTextScan`] of a plan, as listed by [`fulltext_scans`].
#[derive(Debug, Clone, Copy)]
pub struct FullTextScanRef<'a> {
    /// The scan's number.
    pub id: usize,
    /// The name of the index the host chose.
    pub index: &'a str,
    /// The `fn:doc` or `fn:collection` call the paths start from.
    pub source: &'a Op,
    /// The searched paths.
    pub paths: &'a [IndexPath],
    /// The query: a literal or an external variable.
    pub query: &'a Op,
    /// The `limit` option, if the plan shows it.
    pub limit: Option<usize>,
}

/// The source and paths of `op` if it is an index scan from a document
/// function call without a value key, or a union of such scans from the
/// same call.
fn scans<'a>(op: &'a Op, paths: &mut Vec<IndexPath>) -> Option<&'a Op> {
    match &op.kind {
        OpKind::IndexScan {
            path,
            source: Some(source),
            value: None,
            ..
        } => {
            if !paths.contains(path) {
                paths.push(path.clone());
            }
            Some(source)
        }
        OpKind::SetOperation {
            op: SetOp::Union,
            lhs,
            rhs,
        } => {
            let a = scans(lhs, paths)?;
            let b = scans(rhs, paths)?;
            crate::range::same_expression(a, b).then_some(a)
        }
        _ => None,
    }
}

/// The `limit` entry of an options map constructor, if it is a
/// non-negative integer literal.
fn literal_limit(options: &Op) -> Option<usize> {
    let OpKind::MapConstructor(entries) = &options.kind else {
        return None;
    };
    entries.iter().find_map(|(k, v)| {
        let (OpKind::Literal(k), OpKind::Literal(v)) = (&k.kind, &v.kind) else {
            return None;
        };
        if k.as_str() != Some("limit") {
            return None;
        }
        match v.payload() {
            Payload::Integer(i) => i.to_i64().and_then(|n| usize::try_from(n).ok()),
            _ => None,
        }
    })
}

/// Whether options `options` of `ft:search` may hold `boost`, which ranks
/// hits again after the index ranked them: so the index must give every
/// hit, not only the best few. Only a map constructor whose keys are all
/// literals other than `boost` surely does not.
#[must_use]
pub fn options_may_boost(options: &Op) -> bool {
    let OpKind::MapConstructor(entries) = &options.kind else {
        return true;
    };
    entries.iter().any(|(k, _)| match &k.kind {
        OpKind::Literal(k) => k.as_str() == Some("boost"),
        _ => true,
    })
}

/// `op` as a candidate, if it is a call of `ft:search` an index could
/// answer.
fn candidate(op: &Op) -> Option<FullTextCandidate<'_>> {
    let OpKind::Call { function, args } = &op.kind else {
        return None;
    };
    if function.namespace != Namespace::Ft || function.local != "search" {
        return None;
    }
    let mut paths = Vec::new();
    let source = scans(&args[0], &mut paths)?;
    let query = &args[1];
    let host_value = matches!(
        &query.kind,
        OpKind::Literal(_)
            | OpKind::Variable {
                source: VarSource::External { .. },
                ..
            }
    );
    host_value.then(|| FullTextCandidate {
        source,
        paths,
        query,
        limit: args
            .get(2)
            .filter(|o| !options_may_boost(o))
            .and_then(literal_limit),
    })
}

/// The calls of `ft:search` in `op` that a full-text index could answer,
/// in the order [`use_fulltext_indexes`] passes them to its chooser. Run
/// it after [`use_path_index`](crate::use_path_index).
#[must_use]
pub fn fulltext_candidates(op: &Op) -> Vec<FullTextCandidate<'_>> {
    let mut out = Vec::new();
    collect_candidates(op, &mut out);
    out
}

fn collect_candidates<'a>(op: &'a Op, out: &mut Vec<FullTextCandidate<'a>>) {
    if let Some(c) = candidate(op) {
        out.push(c);
    }
    for c in children(op) {
        collect_candidates(c, out);
    }
}

/// Replaces each call of `ft:search` that [`fulltext_candidates`] lists by
/// an [`OpKind::FullTextScan`] of the index `choose` names for it; a call
/// for which it returns `None` stays. `choose` sees the candidates in the
/// order `fulltext_candidates` lists them. Scans are numbered from 0.
#[must_use]
pub fn use_fulltext_indexes(
    op: Op,
    choose: &mut dyn FnMut(&FullTextCandidate<'_>) -> Option<String>,
) -> Op {
    let mut next = 0;
    rewrite(op, choose, &mut next)
}

fn rewrite(
    op: Op,
    choose: &mut dyn FnMut(&FullTextCandidate<'_>) -> Option<String>,
    next: &mut usize,
) -> Op {
    let chosen = candidate(&op).map(|c| {
        let index = choose(&c);
        (index, c.source.clone(), c.paths, c.limit)
    });
    // Searches inside the arguments come after this one, as
    // `fulltext_candidates` lists them.
    let op = map_children(op, &mut |c| rewrite(c, choose, next));
    let Some((Some(index), source, paths, limit)) = chosen else {
        return op;
    };
    let OpKind::Call { args, .. } = &op.kind else {
        return op;
    };
    let span = op.span;
    let query = Box::new(args[1].clone());
    let options = args.get(2).cloned().map(Box::new);
    let id = *next;
    *next += 1;
    Op::new(
        OpKind::FullTextScan {
            id,
            index: Arc::from(index),
            source: Box::new(source),
            paths,
            query,
            options,
            limit,
            fallback: Box::new(op),
        },
        span,
    )
}

/// The full-text scans of a plan, for the host to look up before
/// evaluation.
#[must_use]
pub fn fulltext_scans(op: &Op) -> Vec<FullTextScanRef<'_>> {
    let mut out = Vec::new();
    collect_scans(op, &mut out);
    out
}

fn collect_scans<'a>(op: &'a Op, out: &mut Vec<FullTextScanRef<'a>>) {
    if let OpKind::FullTextScan {
        id,
        index,
        source,
        paths,
        query,
        limit,
        ..
    } = &op.kind
    {
        out.push(FullTextScanRef {
            id: *id,
            index,
            source,
            paths,
            query,
            limit: *limit,
        });
    }
    for c in children(op) {
        collect_scans(c, out);
    }
}
