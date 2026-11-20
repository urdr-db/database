//! `fn:deep-equal` (Functions and Operators 3.1, section 14.2.1), with the
//! codepoint collation.

use urdr_xdm::{AtomicValue, Item, NodeHandle, NodeKind, Payload, Sequence, XdmError, XdmResult};
use urdr_xsd_types::{Comparison, compare};

/// Whether two sequences are deep-equal.
///
/// # Errors
/// `FOTY0015` if either sequence holds a function item that is not a map
/// or an array.
pub fn deep_equal(a: &Sequence, b: &Sequence, tz: i16) -> XdmResult<bool> {
    if a.len() != b.len() {
        return Ok(false);
    }
    for (x, y) in a.iter().zip(b.iter()) {
        if !items_equal(x, y, tz)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn items_equal(a: &Item, b: &Item, tz: i16) -> XdmResult<bool> {
    Ok(match (a, b) {
        (Item::Function(_), _) | (_, Item::Function(_)) => {
            return Err(XdmError::new(
                "FOTY0015",
                "fn:deep-equal cannot compare function items",
            ));
        }
        (Item::Atomic(x), Item::Atomic(y)) => atomic_equal(x, y, tz),
        (Item::Node(x), Item::Node(y)) => nodes_equal(x, y),
        (Item::Array(x), Item::Array(y)) => {
            if x.len() != y.len() {
                return Ok(false);
            }
            for (m, n) in x.members().iter().zip(y.members()) {
                if !deep_equal(m, n, tz)? {
                    return Ok(false);
                }
            }
            true
        }
        (Item::Map(x), Item::Map(y)) => {
            if x.len() != y.len() {
                return Ok(false);
            }
            for (k, v) in x.iter() {
                match y.get(k) {
                    Some(w) if deep_equal(v, w, tz)? => {}
                    _ => return Ok(false),
                }
            }
            true
        }
        _ => false,
    })
}

fn is_nan(a: &AtomicValue) -> bool {
    match a.payload() {
        Payload::Double(d) => d.is_nan(),
        Payload::Float(f) => f.is_nan(),
        _ => false,
    }
}

/// `eq`, except that NaN equals NaN and incomparable values are unequal.
fn atomic_equal(a: &AtomicValue, b: &AtomicValue, tz: i16) -> bool {
    (is_nan(a) && is_nan(b)) || compare(a, b, Comparison::Eq, tz).unwrap_or(false)
}

/// Children that take part in the comparison: comments and processing
/// instructions are ignored.
fn significant(n: &NodeHandle) -> Vec<NodeHandle> {
    n.children()
        .filter(|c| {
            !matches!(
                c.kind(),
                NodeKind::Comment | NodeKind::ProcessingInstruction
            )
        })
        .collect()
}

fn nodes_equal(a: &NodeHandle, b: &NodeHandle) -> bool {
    if a.kind() != b.kind() {
        return false;
    }
    match a.kind() {
        NodeKind::Document => children_equal(a, b),
        NodeKind::Element => {
            if a.name() != b.name() {
                return false;
            }
            let attrs_a: Vec<NodeHandle> = a.attributes().collect();
            let attrs_b: Vec<NodeHandle> = b.attributes().collect();
            if attrs_a.len() != attrs_b.len()
                || !attrs_a
                    .iter()
                    .all(|x| attrs_b.iter().any(|y| nodes_equal(x, y)))
            {
                return false;
            }
            children_equal(a, b)
        }
        NodeKind::Attribute | NodeKind::ProcessingInstruction | NodeKind::Namespace => {
            a.name() == b.name() && a.string_value() == b.string_value()
        }
        _ => a.string_value() == b.string_value(),
    }
}

fn children_equal(a: &NodeHandle, b: &NodeHandle) -> bool {
    let (ca, cb) = (significant(a), significant(b));
    ca.len() == cb.len() && ca.iter().zip(&cb).all(|(x, y)| nodes_equal(x, y))
}
