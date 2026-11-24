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
use std::collections::{HashMap, HashSet};

use urdr_collation::Collation;
use urdr_xq_plan::{Clause, Comparison, Op, OpKind, any_operator, position_limit};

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
            score: None,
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

/// The full-text scans whose hits a query uses only through
/// `(SCAN[P1]…[Pk])[position() le N]`, by scan number: at most `N` of
/// them pass the filters, and the query looks no further once `N` have.
/// Each `Pi` must be a predicate that always gives one boolean (a
/// comparison, `and`, `some`, `fn:contains` and the like) or only nodes
/// (a path ending in an axis step), and use neither `position()` nor
/// `last()`, so whether a hit passes does not depend on the hits around
/// it. A query that calls `ft:score`, or might
/// through a function item, gets none: a score depends on every hit.
pub(crate) fn top_searches(plan: &Op) -> HashMap<usize, usize> {
    if any_operator(plan, &asks_for_scores) {
        return HashMap::new();
    }
    let found = std::cell::RefCell::new(HashMap::new());
    any_operator(plan, &|op| {
        if let Some((id, n)) = top_search(op) {
            found.borrow_mut().insert(id, n);
        }
        false
    });
    found.into_inner()
}

/// The full-text scans whose hits the query only counts or asks whether
/// there are any: every place the scan occurs is the argument of
/// `fn:count`, `fn:exists` or `fn:empty`, so it needs no node of them
/// (`IndexResults::fulltext_count`).
pub(crate) fn counted_searches(plan: &Op) -> HashSet<usize> {
    // Per scan: where it occurs, and where as such an argument.
    let seen = std::cell::RefCell::new(HashMap::<usize, (usize, usize)>::new());
    any_operator(plan, &|op| {
        match &op.kind {
            OpKind::FullTextScan { id, .. } => seen.borrow_mut().entry(*id).or_default().0 += 1,
            OpKind::Call { function, args }
                if function.namespace == urdr_xq_functions::Namespace::Fn
                    && matches!(function.local, "count" | "exists" | "empty") =>
            {
                if let [arg] = args.as_slice()
                    && let OpKind::FullTextScan { id, .. } = &arg.kind
                {
                    seen.borrow_mut().entry(*id).or_default().1 += 1;
                }
            }
            _ => {}
        }
        false
    });
    seen.into_inner()
        .into_iter()
        .filter(|(_, (all, counted))| all == counted)
        .map(|(id, _)| id)
        .collect()
}

/// The scan and `N` if `op` is `(SCAN[P1]…[Pk])[position() le N]`, as
/// [`top_searches`] describes.
fn top_search(op: &Op) -> Option<(usize, usize)> {
    let OpKind::Filter { input, predicate } = &op.kind else {
        return None;
    };
    let n = position_limit(predicate)?;
    let mut input: &Op = input;
    while let OpKind::Filter {
        input: inner,
        predicate: p,
    } = &input.kind
    {
        let positional = any_operator(p, &|o| matches!(o.kind, OpKind::Position | OpKind::Last));
        if !(p.kind.is_boolean() || gives_nodes(p)) || positional {
            return None;
        }
        input = inner;
    }
    match &input.kind {
        // Boosts rank the hits again, so every hit is needed.
        OpKind::FullTextScan { options, .. }
            if options
                .as_deref()
                .is_some_and(urdr_xq_plan::options_may_boost) =>
        {
            None
        }
        OpKind::FullTextScan { id, .. } => Some((*id, n)),
        _ => None,
    }
}

/// Whether `op` is a path whose last step is an axis step, which gives
/// only nodes: as a predicate it tests whether there are any, never a
/// position.
fn gives_nodes(op: &Op) -> bool {
    match &op.kind {
        OpKind::AxisStep { .. } => true,
        OpKind::Path { step, .. } => gives_nodes(step),
        OpKind::Filter { input, .. } => gives_nodes(input),
        _ => false,
    }
}

/// Whether `op` calls `ft:score`, names it, or looks a function up by
/// name, which could find it.
fn asks_for_scores(op: &Op) -> bool {
    let is_score = |f: &urdr_xq_functions::BuiltinFunction| {
        f.namespace == urdr_xq_functions::Namespace::Ft && f.local == "score"
    };
    match &op.kind {
        OpKind::Call { function, .. } => {
            is_score(function)
                || (function.namespace == urdr_xq_functions::Namespace::Fn
                    && function.local == "function-lookup")
        }
        OpKind::FunctionRef(
            urdr_xq_plan::FunctionRef::Builtin(f, _) | urdr_xq_plan::FunctionRef::Focused(f, _),
        ) => is_score(f),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;

    /// The top searches of `query`, with every `ft:search` an index could
    /// answer answered by one.
    fn tops(query: &str) -> Vec<(usize, usize)> {
        let plan = urdr_xq_plan::use_path_index(crate::keys::compile(query).unwrap());
        let plan = urdr_xq_plan::use_fulltext_indexes(plan, &mut |_| Some("text".into()));
        let mut out: Vec<_> = top_searches(&plan).into_iter().collect();
        out.sort_unstable();
        out
    }

    const SEARCH: &str = "ft:search(collection('d/c')//lemma | collection('d/c')//example, 'nebe')";

    #[test]
    fn searches_used_through_their_first_passing_hits() {
        for (filters, last, want) in [
            // The comparison's phrase lookup.
            (
                "[some $t in text() satisfies contains($t, 'nebe')]",
                "position() le 20",
                20,
            ),
            ("", "position() le 3", 3),
            ("[. = 'nebe'][contains(., 'e')]", "position() lt 4", 3),
            ("[self::example]", "position() <= 2", 2),
            ("[example[1]]", "position() le 5", 5),
            ("[not(@x) and string-length(.) gt 2]", "position() le 5", 5),
        ] {
            let q = format!("({SEARCH}{filters})[{last}] ! string()");
            assert_eq!(tops(&q), [(0, want)], "{q}");
        }
    }

    fn counted(query: &str) -> Vec<usize> {
        let plan = urdr_xq_plan::use_path_index(crate::keys::compile(query).unwrap());
        let plan = urdr_xq_plan::use_fulltext_indexes(plan, &mut |_| Some("text".into()));
        let mut out: Vec<_> = counted_searches(&plan).into_iter().collect();
        out.sort_unstable();
        out
    }

    #[test]
    fn searches_only_counted_need_no_hit() {
        for q in [
            format!("count({SEARCH})"),
            format!("exists({SEARCH})"),
            format!("empty({SEARCH})"),
            format!("if (empty({SEARCH})) then 0 else 1"),
        ] {
            assert_eq!(counted(&q), [0], "{q}");
        }
        for q in [
            SEARCH.to_owned(),
            format!("count({SEARCH}[1])"),
            format!("count({SEARCH} ! string())"),
            format!("let $h := {SEARCH} return (count($h), $h[1])"),
            format!("head({SEARCH})"),
        ] {
            assert!(counted(&q).is_empty(), "{q}");
        }
    }

    #[test]
    fn other_uses_read_every_hit() {
        for q in [
            SEARCH.to_owned(),
            format!("count({SEARCH})"),
            format!("({SEARCH})[position() ge 3]"),
            format!("({SEARCH})[3]"),
            // A filter that can select by position.
            format!("({SEARCH}[1])[position() le 3]"),
            format!("({SEARCH}[position() gt 2])[position() le 3]"),
            format!("({SEARCH}[. ne 'x' or position() = 1])[position() le 3]"),
            format!("({SEARCH}[last()])[position() le 3]"),
            format!("({SEARCH}[string(.)])[position() le 3]"),
            format!("({SEARCH}[count(.)])[position() le 3]"),
            // Scores depend on every hit.
            format!("({SEARCH})[position() le 3] ! ft:score(.)"),
            format!("({SEARCH})[position() le 3] ! ft:score#1(.)"),
            format!("({SEARCH})[position() le 3] ! function-lookup(xs:QName('ft:score'), 1)(.)"),
        ] {
            assert_eq!(tops(&q), [], "{q}");
        }
    }
}
