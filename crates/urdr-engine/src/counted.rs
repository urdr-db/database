//! Index scans a query never needs every node of: scans it only counts,
//! and scans it uses only the first few nodes of
//! (`docs/query/evaluation.md`, "Counts and first nodes from the index").
//!
//! The engine reads every document a query needs before the query runs.
//! For `count(collection("db/c")//lemma)` that used to be every document
//! with a `lemma`, decoded only to be counted, although the path index
//! lists each `lemma` already. When the plan shows that the query needs
//! no node of a scan, or only its first `n`, the read answers from the
//! index and leaves the documents alone ([`crate::available::read`]).
//! The same goes for a scan under a value condition
//! (`count(collection("db/c")//entry[@type = "x"])`), when the value
//! index decides every hit.
//!
//! Only exact shapes are recognised, and every place a scan occurs must
//! have one: anything else reads every hit as before, with the same
//! answer.

use std::cell::RefCell;
use std::collections::HashMap;

use urdr_xq_plan::{Op, OpKind, any_operator, counts_its_argument, exact_scan, position_limit};

/// How a query uses the nodes of a scan it never needs all of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    /// It only asks whether there is any: the scan, alone or under the
    /// predicate its value key came from ([`exact_scan`]), is the whole
    /// argument of `fn:exists` or `fn:empty`.
    Any,
    /// It only counts them: the scan is the whole argument of `fn:count`
    /// (and perhaps, elsewhere, of `fn:exists` or `fn:empty`).
    Count,
    /// It uses only the first so many, in document order: the scan is
    /// the whole input of `[k]` or `[position() le n]`, the whole
    /// argument of `fn:head`, or the first argument of
    /// `fn:subsequence($scan, s, l)` with integer literals, which looks
    /// no further than position `s + l - 1`.
    First(usize),
}

/// The scans from a document function (`collection("db/c")//lemma`,
/// `doc("db/c/a.xml")/dict/entry`) that the query never needs every node
/// of, by scan number, with how it uses them.
///
/// Every place the scan occurs must be one of the shapes of [`Use`], with
/// the scan itself as the argument or input, or the scan under the one
/// predicate its value key came from
/// (`collection("db/c")//entry[@type = "x"]`,
/// [`urdr_xq_plan::exact_scan`]): no other step, filter or variable in
/// between. For a scan without a value key the path index's answer is
/// exactly the scan's nodes. For one with a key the value index's answer
/// is exactly the predicate's nodes when it decides every hit; the read
/// checks that, and reads the hits as before when it does not
/// ([`crate::available::read`]). The evaluator decides which calls only
/// count with the same tests ([`counts_its_argument`], `exact_scan`) and
/// asks the host for the number before it would ask for the nodes
/// (`IndexResults::scan_count`), so a scan counted here as [`Use::Any`]
/// or [`Use::Count`] is never asked for its nodes.
pub(crate) fn scan_uses(plan: &Op) -> HashMap<usize, Use> {
    // Per scan: how many times it occurs, and its use at each place that
    // has one of the shapes.
    let seen = RefCell::new(HashMap::<usize, (usize, Vec<Use>)>::new());
    let used = |op: &Op, u: Use| {
        if let Some(id) = exact_scan(op) {
            seen.borrow_mut().entry(id).or_default().1.push(u);
        }
    };
    any_operator(plan, &|op| {
        if let OpKind::IndexScan {
            id,
            source: Some(_),
            ..
        } = &op.kind
        {
            seen.borrow_mut().entry(*id).or_default().0 += 1;
        }
        match &op.kind {
            OpKind::Call { function, args } if counts_its_argument(function, args.len()) => {
                let u = if function.local == "count" {
                    Use::Count
                } else {
                    Use::Any
                };
                used(&args[0], u);
            }
            OpKind::Call { function, args }
                if function.namespace == urdr_xq_functions::Namespace::Fn
                    && function.local == "head"
                    && args.len() == 1 =>
            {
                used(&args[0], Use::First(1));
            }
            OpKind::Call { function, args }
                if function.namespace == urdr_xq_functions::Namespace::Fn
                    && function.local == "subsequence"
                    && args.len() == 3 =>
            {
                // Positions `s` to `s + l - 1`: nothing after the last.
                if let (Some(start), Some(length)) = (integer(&args[1]), integer(&args[2])) {
                    let last = start.saturating_add(length).saturating_sub(1);
                    if let Ok(n) = usize::try_from(last.max(0)) {
                        used(&args[0], Use::First(n));
                    }
                }
            }
            OpKind::Filter { input, predicate } => {
                if let Some(n) = first_positions(predicate) {
                    used(input, Use::First(n));
                }
            }
            _ => {}
        }
        false
    });
    seen.into_inner()
        .into_iter()
        .filter(|(_, (places, uses))| *places == uses.len())
        .filter_map(|(id, (_, uses))| Some((id, combined(&uses)?)))
        .collect()
}

/// How many of the first items of its input a predicate can select, and
/// none after them: `k` for the integer literal `[k]`, `n` for
/// `[position() le n]` and the like ([`position_limit`]). `None` for
/// every other predicate.
fn first_positions(predicate: &Op) -> Option<usize> {
    if matches!(predicate.kind, OpKind::Literal(_)) {
        // `[0]` and `[-1]` select nothing.
        return usize::try_from(integer(predicate)?.max(0)).ok();
    }
    position_limit(predicate)
}

/// The value of an integer literal.
fn integer(op: &Op) -> Option<i64> {
    let OpKind::Literal(v) = &op.kind else {
        return None;
    };
    match v.payload() {
        urdr_xdm::Payload::Integer(k) => k.to_i64(),
        _ => None,
    }
}

/// One use that covers all of `uses`, a scan's use at each place it
/// occurs: counting covers asking whether there is any, and the first
/// `n` cover the first few of them. A scan both counted and used through
/// its first nodes has none: it is read as before.
fn combined(uses: &[Use]) -> Option<Use> {
    let mut out = *uses.first()?;
    for u in &uses[1..] {
        out = match (out, *u) {
            (Use::First(a), Use::First(b)) => Use::First(a.max(b)),
            (Use::First(_), _) | (_, Use::First(_)) => return None,
            (Use::Any, Use::Any) => Use::Any,
            _ => Use::Count,
        };
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;

    fn uses(query: &str) -> Vec<(usize, Use)> {
        let plan = urdr_xq_plan::use_path_index(crate::keys::compile(query).unwrap());
        let mut out: Vec<_> = scan_uses(&plan).into_iter().collect();
        out.sort_unstable_by_key(|(id, _)| *id);
        out
    }

    const SCAN: &str = "collection('d/c')//lemma";

    #[test]
    fn scans_only_counted_need_no_node() {
        for (q, want) in [
            (format!("count({SCAN})"), Use::Count),
            (format!("exists({SCAN})"), Use::Any),
            (format!("empty({SCAN})"), Use::Any),
            (format!("if (empty({SCAN})) then 0 else 1"), Use::Any),
            ("count(doc('d/c/a.xml')/dict/entry)".to_owned(), Use::Count),
            ("count(collection('d/c')//*)".to_owned(), Use::Count),
            ("count(collection('d/c')//@n)".to_owned(), Use::Count),
            // A variable bound to the collection is the collection.
            (
                "let $c := collection('d/c') return count($c//lemma)".to_owned(),
                Use::Count,
            ),
            // Inside a declared function.
            (
                format!("declare function local:n() {{ count({SCAN}) }}; local:n()"),
                Use::Count,
            ),
        ] {
            assert_eq!(uses(&q), [(0, want)], "{q}");
        }
        // A scan under the one predicate its value key came from.
        for (q, want) in [
            (format!("count({SCAN}[. = 'a'])"), Use::Count),
            (format!("count({SCAN}['a' = .])"), Use::Count),
            (format!("count({SCAN}[. eq 'a'])"), Use::Count),
            (format!("exists({SCAN}[starts-with(., 'a')])"), Use::Any),
            (
                format!("empty({SCAN}[starts-with(., 'a', 'urn:urdr:collation:fold')])"),
                Use::Any,
            ),
            (
                "count(collection('d/c')//entry[@type = 'x'])".to_owned(),
                Use::Count,
            ),
            (
                "count(collection('d/c')//entry[@type eq 'x'])".to_owned(),
                Use::Count,
            ),
            (
                "count(collection('d/c')//entry[starts-with(@type, 'x')])".to_owned(),
                Use::Count,
            ),
            // Any of several nodes may match a general comparison.
            (
                "count(collection('d/c')//entry[lemma = 'a'])".to_owned(),
                Use::Count,
            ),
            (
                "count(collection('d/c')//entry[@* = 'a'])".to_owned(),
                Use::Count,
            ),
            (
                "declare variable $w external; count(collection('d/c')//lemma[. = $w])".to_owned(),
                Use::Count,
            ),
            (format!("({SCAN}[. = 'a'])[1]"), Use::First(1)),
            (
                format!("({SCAN}[starts-with(., 'a')])[position() le 5]"),
                Use::First(5),
            ),
            (format!("head({SCAN}[. = 'a'])"), Use::First(1)),
        ] {
            assert_eq!(uses(&q), [(0, want)], "{q}");
        }
        // Two scans, each with its own use.
        assert_eq!(
            uses(&format!(
                "(count({SCAN}), exists(collection('d/c')//entry))"
            )),
            [(0, Use::Count), (1, Use::Any)]
        );
    }

    #[test]
    fn scans_used_through_their_first_nodes() {
        for (q, n) in [
            (format!("({SCAN})[1]"), 1),
            (format!("({SCAN})[3]"), 3),
            (format!("({SCAN})[position() le 20]"), 20),
            (format!("({SCAN})[position() < 4]"), 3),
            (format!("({SCAN})[position() <= 2] ! string()"), 2),
            (format!("head({SCAN})"), 1),
            (format!("({SCAN})[0]"), 0),
            (format!("({SCAN})[1]/.."), 1),
            (format!("subsequence({SCAN}, 1, 20)"), 20),
            (format!("subsequence({SCAN}, 41, 20)"), 60),
            (format!("subsequence({SCAN}, 0, 3)"), 2),
            (format!("subsequence({SCAN}, 5, 0)"), 4),
        ] {
            assert_eq!(uses(&q), [(0, Use::First(n))], "{q}");
        }
    }

    #[test]
    fn other_uses_read_every_hit() {
        for q in [
            SCAN.to_owned(),
            // Something between the call and the scan.
            format!("count({SCAN}[@n])"),
            format!("count({SCAN}/text())"),
            format!("count({SCAN} ! string())"),
            format!("count(({SCAN}, 1))"),
            // A predicate that is more than the value key's comparison,
            // or another filter after it.
            format!("count({SCAN}[. = 'a' and @n])"),
            format!("count({SCAN}[@n = '1' or . = 'a'])"),
            format!("count({SCAN}[. = 'a'][@n])"),
            format!("count({SCAN}[@n][. = 'a'])"),
            format!("count(({SCAN})[. = 'a'])"),
            format!("count({SCAN}[. = 'a']/..)"),
            format!("({SCAN}[. = 'a'][@n])[1]"),
            // `eq` and `starts-with` fail for more than one compared node,
            // which the index cannot see.
            "count(collection('d/c')//entry[lemma eq 'a'])".to_owned(),
            "count(collection('d/c')//entry[starts-with(lemma, 'a')])".to_owned(),
            "count(collection('d/c')//entry[@* eq 'a'])".to_owned(),
            "count(collection('d/c')//entry[@*:n eq 'a'])".to_owned(),
            // Comparisons the value index does not answer.
            format!("count({SCAN}[. != 'a'])"),
            format!("count({SCAN}[. = 1])"),
            format!("count({SCAN}[contains(., 'a')])"),
            format!("count({SCAN}[starts-with(., 'a', 'http://example.org/other')])"),
            // The nodes are used as well.
            format!("let $l := {SCAN} return (count($l), $l[last()])"),
            format!("for $l in {SCAN} return count($l)"),
            // A function item gets the nodes as its argument.
            format!("count#1({SCAN})"),
            format!("fold-left({SCAN}, 0, function($n, $l) {{ $n + 1 }})"),
            // Positions that are not the first few.
            format!("({SCAN})[last()]"),
            format!("({SCAN})[position() ge 3]"),
            format!("({SCAN})[position() = 3]"),
            format!("({SCAN})[1.5]"),
            format!("({SCAN})[$n]"),
            format!("({SCAN}[@n])[1]"),
            // A predicate of the step counts positions under each
            // parent.
            format!("{SCAN}[1]"),
            format!("{SCAN}[position() le 2]"),
            "collection('d/c')/dict/entry[1]".to_owned(),
            format!("tail({SCAN})"),
            // No end, or one the plan does not show.
            format!("subsequence({SCAN}, 2)"),
            format!("subsequence({SCAN}, 1, 2.5)"),
            // `-5` is not a literal.
            format!("subsequence({SCAN}, -5, 3)"),
            format!("subsequence({SCAN}, 1, $n)"),
            // The context document's own scans are read with it.
            "count(//lemma)".to_owned(),
        ] {
            let q = if q.contains("$n") {
                format!("declare variable $n external; {q}")
            } else {
                q
            };
            assert_eq!(uses(&q), [], "{q}");
        }
    }

    #[test]
    fn several_places_need_one_use_that_covers_them() {
        assert_eq!(combined(&[Use::Any, Use::Any]), Some(Use::Any));
        assert_eq!(combined(&[Use::Any, Use::Count]), Some(Use::Count));
        assert_eq!(combined(&[Use::Count, Use::Any]), Some(Use::Count));
        assert_eq!(
            combined(&[Use::First(2), Use::First(7), Use::First(1)]),
            Some(Use::First(7))
        );
        assert_eq!(combined(&[Use::Count, Use::First(1)]), None);
        assert_eq!(combined(&[Use::First(1), Use::Any]), None);
        assert_eq!(combined(&[]), None);
    }
}
