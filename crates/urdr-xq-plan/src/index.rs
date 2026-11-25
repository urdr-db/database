//! The index hook: replacing path steps with path index scans.

use std::sync::Arc;

use urdr_xdm::NodeKind;
use urdr_xq_functions::signatures::Namespace;
use urdr_xsd_types::Comparison;

use crate::range::{KeyKind, operand_fits};
use crate::visit::{children, map_children};
use crate::{Axis, NodeTest, Op, OpKind, VarSource};

/// One step of an [`IndexPath`], from the document node down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexStep {
    /// `true` for a step reached through `//` (any depth below the
    /// previous step), `false` for a direct child or attribute.
    pub descendant: bool,
    /// [`NodeKind::Element`] or [`NodeKind::Attribute`].
    pub kind: NodeKind,
    /// Namespace URI to match; `None` matches any, `Some("")` no namespace.
    pub namespace: Option<Arc<str>>,
    /// Local name to match; `None` matches any.
    pub local: Option<Arc<str>>,
}

/// A path from the document node made only of child, attribute and `//`
/// steps with name tests: the shape a structural path index answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexPath {
    /// The steps, from the document node down.
    pub steps: Vec<IndexStep>,
}

impl IndexPath {
    /// Whether `node` is one of the nodes this path finds from its
    /// document node: its chain of ancestors, from the document's element
    /// down, matches the steps.
    #[must_use]
    pub fn matches(&self, node: &urdr_xdm::NodeHandle) -> bool {
        let mut chain = Vec::new();
        let mut at = node.clone();
        loop {
            match at.kind() {
                NodeKind::Document => break,
                NodeKind::Element | NodeKind::Attribute => chain.push(at.clone()),
                _ => return false,
            }
            // A path found from a document node starts at one.
            match at.parent() {
                Some(p) => at = p,
                None => return false,
            }
        }
        chain.reverse();
        steps_match(&self.steps, &chain)
    }

    /// The path as XPath text, such as `//lemma/@num`.
    #[must_use]
    pub fn text(&self) -> String {
        let mut s = String::new();
        for step in &self.steps {
            s.push_str(if step.descendant { "//" } else { "/" });
            if step.kind == NodeKind::Attribute {
                s.push('@');
            }
            let local = step.local.as_deref().unwrap_or("*");
            match step.namespace.as_deref() {
                None if local == "*" => s.push('*'),
                None => s.push_str(&format!("*:{local}")),
                Some("") => s.push_str(local),
                Some(ns) => s.push_str(&format!("Q{{{ns}}}{local}")),
            }
        }
        s
    }
}

fn step_matches(step: &IndexStep, node: &urdr_xdm::NodeHandle) -> bool {
    if node.kind() != step.kind {
        return false;
    }
    let Some(name) = node.name() else {
        return false;
    };
    step.local.as_deref().is_none_or(|l| l == name.local_name())
        && step
            .namespace
            .as_deref()
            .is_none_or(|ns| ns == name.namespace().unwrap_or(""))
}

fn steps_match(steps: &[IndexStep], chain: &[urdr_xdm::NodeHandle]) -> bool {
    let Some((step, rest)) = steps.split_first() else {
        return chain.is_empty();
    };
    if step.descendant {
        (0..chain.len())
            .any(|k| step_matches(step, &chain[k]) && steps_match(rest, &chain[k + 1..]))
    } else {
        chain
            .split_first()
            .is_some_and(|(n, more)| step_matches(step, n) && steps_match(rest, more))
    }
}

/// How a [`ValueKey`] compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueTest {
    /// `node = value`, `node eq value`.
    Equal,
    /// `starts-with(node, value)`.
    StartsWith,
}

/// A value the nodes of an [`OpKind::IndexScan`] must have, taken from
/// one of the predicates on its last step: `[@search = 'x']`,
/// `[. = $w]`, `[starts-with(lemma, 'vše')]`. Values compare as strings,
/// exactly under the codepoint collation or folded under Urdr's fold
/// collation; comparisons under any other collation get no key.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueKey {
    /// The node whose string value is compared, from a scanned node:
    /// `None` for the scanned node itself, or one child element or
    /// attribute step (never `descendant`).
    pub step: Option<IndexStep>,
    /// The comparison.
    pub test: ValueTest,
    /// Whether values compare folded (accents and case ignored), under
    /// Urdr's fold collation (decision `fold-collation`), rather than
    /// exactly, under the codepoint collation.
    pub folded: bool,
    /// The value: a literal or an external variable, which the host
    /// evaluates before the query. A host uses the key only for a single
    /// value that compares as a string ([`operand_fits`] with
    /// [`KeyKind::String`]), and for [`ValueTest::StartsWith`] only for a
    /// non-empty one, since every string starts with `""`.
    pub value: Box<Op>,
}

/// An index scan of a plan, as listed by [`index_scans`].
#[derive(Debug, Clone, Copy)]
pub struct ScanRef<'a> {
    /// The scan's number.
    pub id: usize,
    /// The path to look up.
    pub path: &'a IndexPath,
    /// The `fn:doc` or `fn:collection` call the path starts from; `None`
    /// for the context node's document.
    pub source: Option<&'a Op>,
    /// The value the nodes must have, if any.
    pub value: Option<&'a ValueKey>,
}

/// A call of `fn:doc`, `fn:doc-available`, `fn:collection` or
/// `fn:uri-collection` outside any index scan, as listed by
/// [`document_calls`].
#[derive(Debug, Clone, Copy)]
pub struct DocumentCall<'a> {
    /// The function's local name, such as `"collection"`.
    pub function: &'static str,
    /// Its argument, if it has one.
    pub uri: Option<&'a Op>,
    /// Whether this call of `fn:collection` is the whole argument of
    /// `fn:count`, `fn:exists` or `fn:empty` ([`counts_its_argument`]):
    /// the query then needs to know how many documents the collection
    /// holds, and none of them.
    pub counted: bool,
}

/// Whether a call of `function` with `arity` arguments is `fn:count`,
/// `fn:exists` or `fn:empty`, which need no item of their argument, only
/// how many there are. When the argument is something a host can count
/// without reading it (an index scan, a collection), the evaluator asks
/// the host for the number and never evaluates the argument, so a host
/// that sees this shape in a plan need not make the argument's nodes
/// available. The host and the evaluator both decide with this function,
/// so they cannot disagree about which calls those are.
#[must_use]
pub fn counts_its_argument(function: &urdr_xq_functions::BuiltinFunction, arity: usize) -> bool {
    function.namespace == Namespace::Fn
        && arity == 1
        && matches!(function.local, "count" | "exists" | "empty")
}

/// The scan whose nodes are the items of `op`, all of them and nothing
/// else, when a host's indexes alone can say which they are:
///
/// - a scan from a document function (`collection("db/c")//lemma`)
///   without a value key, which the path index lists; or
/// - such a scan with a value key under the one predicate the key came
///   from (`collection("db/c")//entry[@type = "x"]`,
///   `…//lemma[starts-with(., "pro")]`), when that predicate is the
///   comparison alone, not one side of an `and`. A host whose value
///   index decides every hit then has exactly the predicate's nodes.
///
/// A general comparison (`=`) is true when any compared node matches,
/// which is what an index finds. `eq` and `starts-with` fail for more
/// than one node, which an index cannot see, so they count only when the
/// compared node is the scanned node itself or one attribute named in
/// full: there is never more than one.
///
/// The scan's number, or `None` for any other expression. A host and the
/// evaluator both use this, as they use [`counts_its_argument`], so that
/// they agree on what a host's count of a scan stands for
/// (`IndexResults::scan_count` in `urdr-xq-exec`).
#[must_use]
pub fn exact_scan(op: &Op) -> Option<usize> {
    match &op.kind {
        OpKind::IndexScan {
            id,
            source: Some(_),
            value: None,
            ..
        } => Some(*id),
        OpKind::Filter { input, predicate } => match &input.kind {
            OpKind::IndexScan {
                id,
                source: Some(_),
                value: Some(key),
                ..
            } if is_the_key(key, predicate) => Some(*id),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `predicate` is the comparison `key` was taken from and
/// nothing more, in a shape an index hit decides ([`exact_scan`]).
fn is_the_key(key: &ValueKey, predicate: &Op) -> bool {
    // At most one node is compared: the scanned node, or an attribute
    // with its whole name.
    let one = key.step.as_ref().is_none_or(|s| {
        s.kind == NodeKind::Attribute && s.local.is_some() && s.namespace.is_some()
    });
    let value = |op: &Op| *op == *key.value;
    match &predicate.kind {
        OpKind::GeneralComparison {
            op: Comparison::Eq,
            lhs,
            rhs,
        } => key.test == ValueTest::Equal && (value(lhs) || value(rhs)),
        OpKind::ValueComparison {
            op: Comparison::Eq,
            lhs,
            rhs,
        } => one && key.test == ValueTest::Equal && (value(lhs) || value(rhs)),
        OpKind::Call { function, args }
            if function.namespace == Namespace::Fn
                && function.local == "starts-with"
                && (2..=3).contains(&args.len()) =>
        {
            one && key.test == ValueTest::StartsWith && value(&args[1])
        }
        _ => false,
    }
}

/// Replaces every path that starts at the document node (`/` or `//`), or
/// at a call of `fn:doc` or `fn:collection` whose argument is a literal or
/// an external variable, and continues with child, attribute or `//` name
/// steps by a [`OpKind::IndexScan`] of the longest such prefix. Steps
/// after the prefix, and boolean predicates on its last step, still run on
/// the scan's result; the first predicate that compares a value the value
/// index holds becomes the scan's [`ValueKey`]. Each scan gets a number,
/// unique in the plan, starting at 0.
///
/// The scan keeps the original operators as its fallback, so the rewritten
/// plan gives the same result whether or not the host supplies index
/// results.
///
/// Variables bound to such a call are first replaced by the call
/// ([`inline_document_sources`](crate::inline_document_sources)), so
/// `let $c := collection("x") return $c//entry` uses the index as
/// `collection("x")//entry` does.
#[must_use]
pub fn use_path_index(op: Op) -> Op {
    let op = crate::inline::inline_document_sources(op);
    let default = match &op.kind {
        OpKind::Program {
            default_collation, ..
        } => default_collation.as_deref().map(str::to_owned),
        _ => None,
    };
    let mut state = State {
        next: 0,
        default: form(default.as_deref()),
    };
    rewrite(op, &mut state)
}

/// Rewriting state: the next scan number, and how the default collation
/// compares strings.
struct State {
    next: usize,
    default: Option<bool>,
}

/// How the value index answers a comparison under collation `uri` (`None`
/// for the codepoint collation): `Some(false)` with exact values,
/// `Some(true)` with folded values (decision `fold-collation`), `None` not
/// at all.
fn form(uri: Option<&str>) -> Option<bool> {
    match uri {
        None | Some(urdr_collation::CODEPOINT_URI) => Some(false),
        Some(urdr_collation::FOLD_URI) => Some(true),
        Some(_) => None,
    }
}

/// The index scans of a plan, for the host to look up before evaluation.
#[must_use]
pub fn index_scans(op: &Op) -> Vec<ScanRef<'_>> {
    let mut out = Vec::new();
    collect(op, &mut out);
    out
}

fn collect<'a>(op: &'a Op, out: &mut Vec<ScanRef<'a>>) {
    if let OpKind::IndexScan {
        id,
        path,
        source,
        value,
        ..
    } = &op.kind
    {
        out.push(ScanRef {
            id: *id,
            path,
            source: source.as_deref(),
            value: value.as_ref(),
        });
    }
    for child in children(op) {
        collect(child, out);
    }
}

/// The calls of the functions that read stored documents, outside index
/// scans: the host must make their documents available before the query
/// runs, because the evaluator never waits for storage. A scan's own
/// source is not listed: the host answers it from the index and reads
/// only the documents with hits, unless the same call is also made
/// elsewhere.
#[must_use]
pub fn document_calls(op: &Op) -> Vec<DocumentCall<'_>> {
    let mut out = Vec::new();
    collect_calls(op, false, &mut out);
    out
}

/// `counted` says whether `op` is the whole argument of a call that
/// [`counts_its_argument`].
fn collect_calls<'a>(op: &'a Op, counted: bool, out: &mut Vec<DocumentCall<'a>>) {
    let mut counts = false;
    if let OpKind::Call { function, args } = &op.kind {
        if function.namespace == Namespace::Fn
            && matches!(
                function.local,
                "doc" | "doc-available" | "collection" | "uri-collection"
            )
        {
            out.push(DocumentCall {
                function: function.local,
                uri: args.first(),
                counted: counted && function.local == "collection",
            });
        }
        counts = counts_its_argument(function, args.len());
    }
    for child in children(op) {
        collect_calls(child, counts, out);
    }
}

fn rewrite(op: Op, state: &mut State) -> Op {
    if let Some(scan) = try_scan(&op, state) {
        return scan;
    }
    map_children(op, &mut |c| rewrite(c, state))
}

/// The largest scan number in a plan, path or range.
pub(crate) fn max_scan_id(op: &Op) -> Option<usize> {
    let own = match &op.kind {
        OpKind::IndexScan { id, .. } | OpKind::RangeScan { id, .. } => Some(*id),
        _ => None,
    };
    children(op)
        .into_iter()
        .filter_map(max_scan_id)
        .chain(own)
        .max()
}

/// Flattens a left-nested path into its first operand and its steps.
fn flatten(op: &Op) -> (&Op, Vec<&Op>) {
    let mut steps = Vec::new();
    let mut current = op;
    while let OpKind::Path { input, step } = &current.kind {
        steps.push(step.as_ref());
        current = input;
    }
    steps.reverse();
    (current, steps)
}

fn is_dos_node(op: &Op) -> bool {
    matches!(
        &op.kind,
        OpKind::AxisStep {
            axis: Axis::DescendantOrSelf,
            test: NodeTest::AnyKind,
            predicates,
        } if predicates.is_empty()
    )
}

/// The index step for an axis step, if it has the right shape. Boolean
/// predicates that do not depend on position are returned to be applied
/// after the scan.
fn index_step(op: &Op, descendant: bool) -> Option<(IndexStep, &[Op])> {
    let OpKind::AxisStep {
        axis,
        test,
        predicates,
    } = &op.kind
    else {
        return None;
    };
    let (descendant, kind) = match (axis, descendant) {
        (Axis::Child, d) => (d, NodeKind::Element),
        (Axis::Attribute, d) => (d, NodeKind::Attribute),
        (Axis::Descendant, false) => (true, NodeKind::Element),
        _ => return None,
    };
    let (namespace, local) = match test {
        NodeTest::Name {
            kind: k,
            namespace,
            local,
        } if *k == kind => (namespace.clone(), local.clone()),
        NodeTest::Kind(k) if *k == kind => (None, None),
        _ => return None,
    };
    // A predicate that asks for `position()` or `last()` counts among
    // the nodes its step selected from one parent: over the scan it would
    // count among all of them.
    if !predicates
        .iter()
        .all(|p| p.kind.is_boolean() && !crate::lower::mentions_focus_position(p))
    {
        return None;
    }
    Some((
        IndexStep {
            descendant,
            kind,
            namespace,
            local,
        },
        predicates,
    ))
}

fn try_scan(op: &Op, state: &mut State) -> Option<Op> {
    if !matches!(op.kind, OpKind::Path { .. }) {
        return None;
    }
    let (first, steps) = flatten(op);
    let source = match &first.kind {
        OpKind::Root => None,
        _ if is_source(first) => Some(Box::new(first.clone())),
        _ => return None,
    };
    // Take steps while they fit the index; stop after a step with
    // predicates (they apply to that step's nodes) or an attribute step.
    let mut path = Vec::new();
    let mut used = 0;
    let mut descendant = false;
    let mut predicates: &[Op] = &[];
    for (i, s) in steps.iter().enumerate() {
        if is_dos_node(s) && !descendant {
            descendant = true;
            continue;
        }
        let Some((step, preds)) = index_step(s, descendant) else {
            break;
        };
        let attribute = step.kind == NodeKind::Attribute;
        path.push(step);
        used = i + 1;
        descendant = false;
        predicates = preds;
        if !predicates.is_empty() || attribute {
            break;
        }
    }
    if path.is_empty() {
        return None;
    }
    // The fallback: the original operators for the steps taken, without
    // the last step's predicates, which apply to either result below.
    let mut fallback = first.clone();
    for (i, s) in steps[..used].iter().enumerate() {
        let mut s = (*s).clone();
        if i + 1 == used
            && let OpKind::AxisStep { predicates, .. } = &mut s.kind
        {
            predicates.clear();
        }
        let span = fallback.span.to(s.span);
        fallback = Op::new(
            OpKind::Path {
                input: Box::new(fallback),
                step: Box::new(s),
            },
            span,
        );
    }
    let span = fallback.span;
    let id = state.next;
    state.next += 1;
    // These predicates are boolean and ask for no position
    // ([`index_step`]), so filtering the scan's nodes gives what the
    // step's predicates gave.
    let default = state.default;
    let value = predicates.iter().find_map(|p| value_key(p, default));
    let mut result = Op::new(
        OpKind::IndexScan {
            id,
            path: IndexPath { steps: path },
            source,
            value,
            fallback: Box::new(fallback),
        },
        span,
    );
    for p in predicates {
        let p = rewrite(p.clone(), state);
        result = Op::new(
            OpKind::Filter {
                input: Box::new(result),
                predicate: Box::new(p),
            },
            span,
        );
    }
    for s in &steps[used..] {
        let s = rewrite((*s).clone(), state);
        let span = result.span.to(s.span);
        result = Op::new(
            OpKind::Path {
                input: Box::new(result),
                step: Box::new(s),
            },
            span,
        );
    }
    Some(result)
}

/// Whether `op` is a call of `fn:doc` or `fn:collection` that a host can
/// resolve before the query runs: no argument, a literal or an external
/// variable.
pub(crate) fn is_source(op: &Op) -> bool {
    let OpKind::Call { function, args } = &op.kind else {
        return false;
    };
    let fits = match function.local {
        "doc" => args.len() == 1,
        "collection" => args.len() <= 1,
        _ => false,
    };
    function.namespace == Namespace::Fn && fits && args.iter().all(is_host_value)
}

/// A literal or an external variable: an operand the host can evaluate.
pub(crate) fn is_host_value(op: &Op) -> bool {
    match &op.kind {
        OpKind::Literal(_) => true,
        OpKind::Variable { source, .. } => matches!(source, VarSource::External { .. }),
        _ => false,
    }
}

/// A value operand of a [`ValueKey`]: an external variable, or a literal
/// that compares as a string.
fn value_operand(op: &Op) -> bool {
    match &op.kind {
        OpKind::Literal(v) => operand_fits(KeyKind::String, v.type_annotation()),
        _ => is_host_value(op),
    }
}

/// The compared node of a value predicate, relative to the scanned node:
/// `Some(None)` for `.`, `Some(Some(step))` for one child or attribute
/// name step without predicates.
fn compared_node(op: &Op) -> Option<Option<IndexStep>> {
    if op.kind == OpKind::ContextItem {
        return Some(None);
    }
    match index_step(op, false) {
        Some((step, [])) if !step.descendant => Some(Some(step)),
        _ => None,
    }
}

/// The value key of a predicate. `default` says how the default
/// collation compares (see [`form`]).
fn value_key(predicate: &Op, default: Option<bool>) -> Option<ValueKey> {
    let key = |node: &Op, value: &Op, test, folded: Option<bool>| {
        let folded = folded?;
        let step = compared_node(node)?;
        value_operand(value).then(|| ValueKey {
            step,
            test,
            folded,
            value: Box::new(value.clone()),
        })
    };
    match &predicate.kind {
        OpKind::And(a, b) => value_key(a, default).or_else(|| value_key(b, default)),
        OpKind::GeneralComparison {
            op: Comparison::Eq,
            lhs,
            rhs,
        }
        | OpKind::ValueComparison {
            op: Comparison::Eq,
            lhs,
            rhs,
        } => key(lhs, rhs, ValueTest::Equal, default)
            .or_else(|| key(rhs, lhs, ValueTest::Equal, default)),
        OpKind::Call { function, args }
            if function.namespace == Namespace::Fn
                && function.local == "starts-with"
                && (2..=3).contains(&args.len()) =>
        {
            let folded = match args.get(2).map(|c| &c.kind) {
                None => default,
                Some(OpKind::Literal(uri)) => uri.as_str().and_then(|u| form(Some(u))),
                Some(_) => None,
            };
            let k = key(&args[0], &args[1], ValueTest::StartsWith, folded)?;
            // Every string starts with "": no index can narrow that.
            let empty = matches!(&k.value.kind, OpKind::Literal(v) if v.as_str() == Some(""));
            (!empty).then_some(k)
        }
        _ => None,
    }
}
