//! Filters answered from a hash index of their input.
//!
//! A filter such as `$tracks[artist = $a]`, evaluated once for each value
//! of an outer loop, compares every item of `$tracks` with `$a` each
//! time. When the predicate has the shape [`urdr_xq_plan::keyed_predicate`]
//! recognises (one side, the key, depends only on the item; the other,
//! the probe, not at all), and the filter runs a second time over the
//! same sequence, the evaluator computes the key of every item once, keeps
//! the positions of the items by key in a hash table, and from then on
//! answers the filter by looking up the probe's values. A query that
//! looked up `n` items `m` times then does about `n + m` units of work
//! instead of `n × m`.
//!
//! The index answers exactly what the comparison would: it is used only
//! where `=` on the values is equality of their strings, that is when every
//! key and probe value is an `xs:string`, `xs:untypedAtomic` or
//! `xs:anyURI` (or a type derived from them), the default collation is the
//! Unicode code point collation and XPath 1.0 compatibility mode is off.
//! Anything else (a number among the keys, an error while computing them,
//! a memory limit the index would pass) falls back to testing each item,
//! which gives the result and the errors the query would have had
//! without the index.

use std::collections::HashMap;
use std::rc::Rc;

use urdr_xdm::{AtomicType, AtomicValue, Item, Sequence, SequenceIdentity};
use urdr_xq_plan::{Op, OpKind, Span};

use crate::eval::{Cx, Focus, atomize, eval, global_sequence};
use crate::{Items, Reservation};

/// Inputs shorter than this are filtered item by item: an index would
/// save little.
const MIN_ITEMS: usize = 16;

/// The most indexes one program keeps at a time, so that a query with
/// many filters cannot hold memory without bound. Each is also counted
/// against the query's memory limit.
const MAX_INDEXES: usize = 32;

/// What one program of a run knows about its filters, by the address of
/// the filter operator in the plan.
#[derive(Default)]
pub(crate) struct KeyedCache {
    filters: HashMap<usize, Entry>,
    /// How many entries hold an index.
    built: usize,
}

enum Entry {
    /// The predicate does not have the shape, or the keys of the input
    /// could not be indexed: always filter item by item.
    Never,
    /// The filter ran once over `input`; `key_is_lhs` says which side of
    /// the comparison is the key.
    Seen {
        input: SequenceIdentity,
        key_is_lhs: bool,
    },
    /// The filter's input `input` indexed by key.
    Built {
        input: SequenceIdentity,
        key_is_lhs: bool,
        index: Rc<KeyIndex>,
    },
}

/// The positions (from 0) of an input's items by the string of each of
/// their key values, in ascending order.
struct KeyIndex {
    positions: HashMap<Box<str>, Vec<u32>>,
    /// Counts the index against the query's memory limit while it lives.
    _held: Reservation,
}

/// `input[predicate]`, answered from an index when the filter has run
/// over the same input before and its predicate allows it. `None` when
/// the filter must test each item; the caller then does that.
pub(crate) fn filter<'a>(
    op: &'a Op,
    input: &'a Op,
    predicate: &'a Op,
    cx: &Cx<'a>,
) -> Option<Items<'a>> {
    // Cheap tests first: most filters are not over a variable.
    let sequence = match &input.kind {
        OpKind::Variable { name, source } => match global_sequence(name, source, cx, input.span) {
            Ok(s) => s,
            // Evaluating the input is the filter's first step, so this
            // is the error it raises.
            Err(e) => return Some(Box::new(std::iter::once(Err(e)))),
        },
        OpKind::LocalVariable(v) => cx.env.get(v.id)?.clone(),
        _ => return None,
    };
    if sequence.len() < MIN_ITEMS || sequence.len() > u32::MAX as usize {
        return None;
    }
    if cx.xpath1() || !cx.default_collation().is_codepoint() {
        return None;
    }
    let OpKind::GeneralComparison { lhs, rhs, .. } = &predicate.kind else {
        return None;
    };
    let id = std::ptr::from_ref(op) as usize;
    let cache = &cx.q.keyed;

    // Decide what to do without holding the cache: computing keys may
    // evaluate other filters.
    let (key_is_lhs, index) = {
        let mut c = cache.borrow_mut();
        let entry = match c.filters.get(&id) {
            Some(e) => e,
            None => {
                let entry = match urdr_xq_plan::keyed_predicate(predicate, &cx.q.functions) {
                    Some(k) => Entry::Seen {
                        input: sequence.identity()?,
                        key_is_lhs: std::ptr::eq(k.key, lhs.as_ref()),
                    },
                    None => Entry::Never,
                };
                c.filters.insert(id, entry);
                return None;
            }
        };
        match entry {
            Entry::Never => return None,
            Entry::Built {
                input,
                key_is_lhs,
                index,
            } if input.is(&sequence) => (*key_is_lhs, Some(Rc::clone(index))),
            Entry::Seen { input, key_is_lhs } if input.is(&sequence) => {
                if c.built >= MAX_INDEXES {
                    return None;
                }
                let key_is_lhs = *key_is_lhs;
                // While the keys are computed, the filter tests items one
                // by one if it is reached again (through a function the
                // key calls), as it does if the index cannot be built.
                c.filters.insert(id, Entry::Never);
                (key_is_lhs, None)
            }
            Entry::Seen { key_is_lhs, .. } | Entry::Built { key_is_lhs, .. } => {
                // Another input: remember it, and index it if it comes back.
                let key_is_lhs = *key_is_lhs;
                let old = c.filters.insert(
                    id,
                    Entry::Seen {
                        input: sequence.identity()?,
                        key_is_lhs,
                    },
                );
                if matches!(old, Some(Entry::Built { .. })) {
                    c.built -= 1;
                }
                return None;
            }
        }
    };
    let (key, probe) = if key_is_lhs { (lhs, rhs) } else { (rhs, lhs) };

    let index = match index {
        Some(index) => index,
        None => {
            let index = Rc::new(build(key, &sequence, cx, predicate.span)?);
            let mut c = cache.borrow_mut();
            let old = c.filters.insert(
                id,
                Entry::Built {
                    input: sequence.identity()?,
                    key_is_lhs,
                    index: Rc::clone(&index),
                },
            );
            if !matches!(old, Some(Entry::Built { .. })) {
                c.built += 1;
            }
            index
        }
    };
    lookup(&index, probe, sequence, cx)
}

/// Indexes the items of `sequence` by the values `key` gives each. `None`
/// when one of them cannot be indexed: an error, a value that is not a
/// string, or more memory than the query has left.
fn build(key: &Op, sequence: &Sequence, cx: &Cx<'_>, span: Span) -> Option<KeyIndex> {
    let ctx = cx.q.ctx;
    let mut held = ctx.interrupt.reserve(0, span).ok()?;
    let mut positions: HashMap<Box<str>, Vec<u32>> = HashMap::new();
    let size = sequence.len();
    let mut values = Vec::new();
    for (i, item) in sequence.iter().enumerate() {
        ctx.interrupt.check(span).ok()?;
        let position = u32::try_from(i).ok()?;
        values.clear();
        for r in eval(key, cx.with_focus(Focus::sized(item.clone(), i + 1, size))) {
            atomize(r.ok()?, &mut values, key.span).ok()?;
        }
        let mut bytes = 0;
        for v in &values {
            let s = string_key(v)?;
            match positions.get_mut(s) {
                Some(list) => {
                    // An item with the same key twice is listed once.
                    if list.last() != Some(&position) {
                        list.push(position);
                        bytes += std::mem::size_of::<u32>();
                    }
                }
                None => {
                    positions.insert(s.into(), vec![position]);
                    bytes += s.len() + ENTRY_BYTES;
                }
            }
        }
        if !held.try_grow(bytes) {
            return None;
        }
    }
    Some(KeyIndex {
        positions,
        _held: held,
    })
}

/// About what one key takes in the table beside its text: the boxed
/// string, the list and the table's own slot.
const ENTRY_BYTES: usize = 64;

/// The items of `sequence` whose keys equal a value of `probe`, in order.
/// `None` when a probe value is not a string or `probe` fails: testing
/// each item then gives the right result or error.
fn lookup<'a>(
    index: &KeyIndex,
    probe: &'a Op,
    sequence: Sequence,
    cx: &Cx<'a>,
) -> Option<Items<'a>> {
    let mut values = Vec::new();
    for r in eval(probe, cx.clone()) {
        atomize(r.ok()?, &mut values, probe.span).ok()?;
    }
    let mut found: Vec<u32> = Vec::new();
    for v in &values {
        if let Some(list) = index.positions.get(string_key(v)?) {
            found.extend_from_slice(list);
        }
    }
    if values.len() > 1 {
        found.sort_unstable();
        found.dedup();
    }
    Some(Box::new(found.into_iter().filter_map(move |p| {
        sequence.get(p as usize).cloned().map(Ok::<Item, _>)
    })))
}

/// The string a value is compared by, when `=` compares it with other
/// such values as strings.
fn string_key(v: &AtomicValue) -> Option<&str> {
    match v.type_annotation().primitive() {
        AtomicType::String | AtomicType::UntypedAtomic | AtomicType::AnyUri => v.as_str(),
        _ => None,
    }
}
