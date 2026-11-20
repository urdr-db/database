//! Top-N lookups: `(for $x in SCAN order by string($x) return $x)
//! [position() le N]` keeps only the first N hits of an index scan in the
//! order asked for (`docs/query/evaluation.md`, "Top-N lookups").
//!
//! Such a query sorts every hit and keeps N. When the value index holds
//! each hit's whole string value, the engine can sort the hits by those
//! values itself, before reading any document, and hand the evaluator
//! only the first N. The evaluator then sorts and cuts those N as it
//! would have sorted and cut all of them: its sort is stable and the hits
//! come in document order, so ties end up the same way. Only this exact
//! shape is recognised; anything else reads every hit as before.

use std::cmp::Ordering;
use std::collections::HashMap;

use urdr_collation::Collation;
use urdr_xdm::Payload;
use urdr_xq_plan::{Clause, Comparison, Op, OpKind, any_operator};

/// How many hits of a scan a query can use, and in what order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TopN {
    /// The query keeps at most this many.
    pub(crate) n: usize,
    /// The `order by` collation; `None` for the codepoint collation.
    pub(crate) collation: Option<String>,
    pub(crate) descending: bool,
}

impl TopN {
    /// The collation to sort with, or `None` if it is not one Urdr knows
    /// (the query then fails as it would have, and nothing is cut).
    pub(crate) fn collation(&self) -> Option<Collation> {
        match &self.collation {
            None => Some(Collation::codepoint()),
            Some(uri) => Collation::from_uri(uri).ok(),
        }
    }

    /// Orders two hit values as the query's `order by` does.
    pub(crate) fn compare(&self, collation: &Collation, a: &str, b: &str) -> Ordering {
        let o = collation.compare(a, b);
        if self.descending { o.reverse() } else { o }
    }
}

/// The scans whose hits a query uses only through a top-N `order by`,
/// by scan number.
pub(crate) fn top_scans(plan: &Op) -> HashMap<usize, TopN> {
    let found = std::cell::RefCell::new(HashMap::new());
    any_operator(plan, &|op| {
        if let Some((id, top)) = top_of(op) {
            found.borrow_mut().insert(id, top);
        }
        false
    });
    found.into_inner()
}

/// `n` for `position() le n` or `position() lt n + 1`, with `n` an
/// integer literal.
fn position_limit(op: &Op) -> Option<usize> {
    let (cmp, lhs, rhs) = match &op.kind {
        OpKind::GeneralComparison { op, lhs, rhs } | OpKind::ValueComparison { op, lhs, rhs } => {
            (*op, lhs, rhs)
        }
        _ => return None,
    };
    if lhs.kind != OpKind::Position {
        return None;
    }
    let OpKind::Literal(v) = &rhs.kind else {
        return None;
    };
    let Payload::Integer(i) = v.payload() else {
        return None;
    };
    let k = i.to_i64()?;
    let n = match cmp {
        Comparison::Le => k,
        Comparison::Lt => k.saturating_sub(1),
        _ => return None,
    };
    Some(usize::try_from(n.max(0)).unwrap_or(usize::MAX))
}

/// The scan and its top-N if `op` is `(for $x in SCAN[P] order by K
/// return $x)[position() le N]`: one `for` without a position variable,
/// type or `allowing empty`, one `order by` spec whose key is
/// `string($x)` or `$x`, and a scan with a value key on the scanned node
/// itself, filtered by exactly the one predicate that key came from.
fn top_of(op: &Op) -> Option<(usize, TopN)> {
    let OpKind::Filter { input, predicate } = &op.kind else {
        return None;
    };
    let n = position_limit(predicate)?;
    let OpKind::Flwor { clauses, ret } = &input.kind else {
        return None;
    };
    let [
        Clause::For {
            var,
            position: None,
            allowing_empty: false,
            ty: None,
            input: source,
        },
        Clause::OrderBy { specs, .. },
    ] = clauses.as_slice()
    else {
        return None;
    };
    let [spec] = specs.as_slice() else {
        return None;
    };
    let is_var = |o: &Op| matches!(&o.kind, OpKind::LocalVariable(v) if v.id == var.id);
    let key_ok = is_var(&spec.key)
        || matches!(&spec.key.kind, OpKind::Call { function, args }
            if function.local == "string"
                && function.namespace.uri() == "http://www.w3.org/2005/xpath-functions"
                && args.len() == 1
                && is_var(&args[0]));
    if !key_ok || !is_var(ret) {
        return None;
    }
    // SCAN[P]: one filter, whose predicate is the value comparison the
    // scan's key was taken from.
    let OpKind::Filter {
        input: scan,
        predicate: p,
    } = &source.kind
    else {
        return None;
    };
    let OpKind::IndexScan {
        id,
        value: Some(key),
        ..
    } = &scan.kind
    else {
        return None;
    };
    let single = matches!(
        &p.kind,
        OpKind::Call { function, .. } if function.local == "starts-with"
    ) || matches!(
        &p.kind,
        OpKind::GeneralComparison {
            op: Comparison::Eq,
            ..
        } | OpKind::ValueComparison {
            op: Comparison::Eq,
            ..
        }
    );
    if key.step.is_some() || !single {
        return None;
    }
    // The predicate must not hide another scan whose hits it needs.
    if any_operator(p, &|o| matches!(o.kind, OpKind::IndexScan { .. })) {
        return None;
    }
    Some((
        *id,
        TopN {
            n,
            collation: spec.collation.as_deref().map(str::to_owned),
            descending: spec.descending,
        },
    ))
}
