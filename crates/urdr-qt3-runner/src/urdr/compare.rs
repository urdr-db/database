//! Comparing results with expected values, independently of the query
//! engine (maintainer's choice): `assert-eq`, `assert-deep-eq`,
//! `assert-permutation` and `assert-xml` are graded by this code, so an
//! engine bug cannot make a wrong answer look right. Only the expected
//! value itself, written in the catalog as an XPath expression, is computed
//! by the engine.

use urdr_xdm::{AtomicValue, Item, NodeHandle, NodeKind, Payload, Sequence};
use urdr_xsd_types::{Comparison, compare};

/// Whether `n` is NaN (`xs:double` or `xs:float`).
fn is_nan(a: &AtomicValue) -> bool {
    match a.payload() {
        Payload::Double(d) => d.is_nan(),
        Payload::Float(f) => f.is_nan(),
        _ => false,
    }
}

/// `eq` between two atomic values, with NaN equal to itself and
/// incomparable values unequal (the `op:same-key`-like rule of
/// `fn:deep-equal`).
#[must_use]
pub fn atomic_equal(a: &AtomicValue, b: &AtomicValue) -> bool {
    if is_nan(a) && is_nan(b) {
        return true;
    }
    compare(a, b, Comparison::Eq, 0).unwrap_or(false)
}

/// `fn:deep-equal` with the codepoint collation (Functions and Operators
/// 3.1, section 14.2.1).
#[must_use]
pub fn deep_equal(a: &Sequence, b: &Sequence) -> bool {
    a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| item_equal(x, y))
}

fn item_equal(a: &Item, b: &Item) -> bool {
    match (a, b) {
        (Item::Atomic(x), Item::Atomic(y)) => atomic_equal(x, y),
        (Item::Node(x), Item::Node(y)) => node_equal(x, y, false),
        (Item::Map(x), Item::Map(y)) => {
            x.len() == y.len()
                && x.iter().all(|(k, v)| {
                    y.iter()
                        .find(|(k2, _)| same_key(k, k2))
                        .is_some_and(|(_, v2)| deep_equal(v, v2))
                })
        }
        (Item::Array(x), Item::Array(y)) => {
            x.len() == y.len()
                && x.members()
                    .iter()
                    .zip(y.members())
                    .all(|(m, n)| deep_equal(m, n))
        }
        // Function items are never deep-equal (FOTY0015 in the function;
        // here simply unequal).
        _ => false,
    }
}

/// `op:same-key`: like `eq`, but NaN equals NaN and values that cannot be
/// compared are different keys.
fn same_key(a: &AtomicValue, b: &AtomicValue) -> bool {
    atomic_equal(a, b)
}

/// The children deep-equal compares: comments and processing
/// instructions are ignored unless `all` is set.
fn children(n: &NodeHandle, all: bool) -> Vec<NodeHandle> {
    n.children()
        .filter(|c| {
            all || !matches!(
                c.kind(),
                NodeKind::Comment | NodeKind::ProcessingInstruction
            )
        })
        .collect()
}

fn same_name(a: &NodeHandle, b: &NodeHandle) -> bool {
    match (a.name(), b.name()) {
        (Some(x), Some(y)) => {
            x.local_name() == y.local_name()
                && x.namespace().unwrap_or("") == y.namespace().unwrap_or("")
        }
        (None, None) => true,
        _ => false,
    }
}

/// Node comparison of `fn:deep-equal`. With `all`, comments and processing
/// instructions count too (for `assert-xml`).
fn node_equal(a: &NodeHandle, b: &NodeHandle, all: bool) -> bool {
    if a.kind() != b.kind() {
        return false;
    }
    match a.kind() {
        NodeKind::Document => list_equal(&children(a, all), &children(b, all), all),
        NodeKind::Element => {
            if !same_name(a, b) {
                return false;
            }
            let (xa, xb): (Vec<_>, Vec<_>) = (a.attributes().collect(), b.attributes().collect());
            if xa.len() != xb.len() || !xa.iter().all(|x| xb.iter().any(|y| node_equal(x, y, all)))
            {
                return false;
            }
            list_equal(&children(a, all), &children(b, all), all)
        }
        NodeKind::Attribute | NodeKind::ProcessingInstruction | NodeKind::Namespace => {
            same_name(a, b) && a.string_value() == b.string_value()
        }
        NodeKind::Text | NodeKind::Comment => a.string_value() == b.string_value(),
    }
}

fn list_equal(a: &[NodeHandle], b: &[NodeHandle], all: bool) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| node_equal(x, y, all))
}

/// Whether `actual` holds the same items as `expected` in any order.
#[must_use]
pub fn permutation(actual: &Sequence, expected: &Sequence) -> bool {
    if actual.len() != expected.len() {
        return false;
    }
    let mut used = vec![false; expected.len()];
    'outer: for a in actual.iter() {
        for (i, e) in expected.iter().enumerate() {
            if !used[i] && item_equal(a, e) {
                used[i] = true;
                continue 'outer;
            }
        }
        return false;
    }
    true
}

/// Whether two parsed XML fragments (each wrapped in one element) are
/// equal, comments and processing instructions included.
#[must_use]
pub fn xml_equal(a: &NodeHandle, b: &NodeHandle) -> bool {
    node_equal(a, b, true)
}
