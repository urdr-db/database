//! `fn:deep-equal` (Functions and Operators 3.1, section 14.2.1). Strings,
//! and the string values of text, comment and processing instruction
//! nodes, compare under the collation; map keys always compare as map keys
//! do. Attributes, and elements of simple content, compare their typed
//! values; two elements compare only when their types have the same
//! content variety (simple, empty, element-only or mixed, which untyped
//! elements are).

use urdr_collation::Collation;
use urdr_xdm::{
    AtomicType, AtomicValue, ContentVariety, Item, NodeHandle, NodeKind, Payload, Sequence,
    XdmError, XdmResult,
};
use urdr_xsd_types::Comparison;

/// Whether two sequences are deep-equal, with the codepoint collation.
///
/// # Errors
/// `FOTY0015` if either sequence holds a function item that is not a map
/// or an array.
pub fn deep_equal(a: &Sequence, b: &Sequence, tz: i16) -> XdmResult<bool> {
    deep_equal_with(a, b, tz, &Collation::codepoint())
}

/// Whether two sequences are deep-equal, with strings compared under
/// `collation`.
///
/// # Errors
/// As [`deep_equal`].
pub fn deep_equal_with(
    a: &Sequence,
    b: &Sequence,
    tz: i16,
    collation: &Collation,
) -> XdmResult<bool> {
    let cx = Cx { tz, collation };
    cx.sequences(a, b)
}

#[derive(Clone, Copy)]
struct Cx<'a> {
    tz: i16,
    collation: &'a Collation,
}

impl Cx<'_> {
    fn sequences(self, a: &Sequence, b: &Sequence) -> XdmResult<bool> {
        if a.len() != b.len() {
            return Ok(false);
        }
        for (x, y) in a.iter().zip(b.iter()) {
            if !self.items(x, y)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn strings(self, a: &str, b: &str) -> bool {
        self.collation.equals(a, b)
    }

    fn items(self, a: &Item, b: &Item) -> XdmResult<bool> {
        Ok(match (a, b) {
            (Item::Function(_), _) | (_, Item::Function(_)) => {
                return Err(XdmError::new(
                    "FOTY0015",
                    "fn:deep-equal cannot compare function items",
                ));
            }
            (Item::Atomic(x), Item::Atomic(y)) => self.atomic(x, y),
            (Item::Node(x), Item::Node(y)) => self.nodes(x, y),
            (Item::Array(x), Item::Array(y)) => {
                if x.len() != y.len() {
                    return Ok(false);
                }
                for (m, n) in x.members().iter().zip(y.members()) {
                    if !self.sequences(m, n)? {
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
                        Some(w) if self.sequences(v, w)? => {}
                        _ => return Ok(false),
                    }
                }
                true
            }
            _ => false,
        })
    }

    /// `eq`, except that NaN equals NaN and incomparable values are unequal.
    fn atomic(self, a: &AtomicValue, b: &AtomicValue) -> bool {
        (is_nan(a) && is_nan(b))
            || super::compare_with(a, b, Comparison::Eq, self.tz, self.collation).unwrap_or(false)
    }

    fn nodes(self, a: &NodeHandle, b: &NodeHandle) -> bool {
        if a.kind() != b.kind() {
            return false;
        }
        match a.kind() {
            NodeKind::Document => self.children(a, b),
            NodeKind::Element => {
                if a.name() != b.name() {
                    return false;
                }
                let attrs_a: Vec<NodeHandle> = a.attributes().collect();
                let attrs_b: Vec<NodeHandle> = b.attributes().collect();
                if attrs_a.len() != attrs_b.len()
                    || !attrs_a
                        .iter()
                        .all(|x| attrs_b.iter().any(|y| self.nodes(x, y)))
                {
                    return false;
                }
                // Both types must have the same content variety: typed
                // values are compared for simple content, children for
                // element-only and mixed content (F&O 3.1, 14.2.1).
                let variety = |n: &NodeHandle| {
                    n.type_annotation()
                        .map_or(ContentVariety::Mixed, |t| t.content_variety())
                };
                match (variety(a), variety(b)) {
                    (va, vb) if va != vb => false,
                    (ContentVariety::Simple, _) => self.typed(a, b),
                    (ContentVariety::Empty, _) => true,
                    _ => self.children(a, b),
                }
            }
            NodeKind::Attribute => a.name() == b.name() && self.typed(a, b),
            NodeKind::ProcessingInstruction | NodeKind::Namespace => {
                a.name() == b.name() && self.strings(&a.string_value(), &b.string_value())
            }
            _ => self.strings(&a.string_value(), &b.string_value()),
        }
    }

    /// Whether the typed values of two nodes are deep-equal. Untyped
    /// values compare as strings, with the collation.
    fn typed(self, a: &NodeHandle, b: &NodeHandle) -> bool {
        let (Some(ta), Some(tb)) = (a.typed_value(), b.typed_value()) else {
            return false;
        };
        let untyped = |v: &AtomicValue| v.type_annotation() == AtomicType::UntypedAtomic;
        ta.len() == tb.len()
            && ta.iter().zip(&tb).all(|(x, y)| {
                if untyped(x) && untyped(y) {
                    self.strings(
                        x.as_str().unwrap_or_default(),
                        y.as_str().unwrap_or_default(),
                    )
                } else {
                    self.atomic(x, y)
                }
            })
    }

    fn children(self, a: &NodeHandle, b: &NodeHandle) -> bool {
        let (ca, cb) = (significant(a), significant(b));
        ca.len() == cb.len() && ca.iter().zip(&cb).all(|(x, y)| self.nodes(x, y))
    }
}

fn is_nan(a: &AtomicValue) -> bool {
    match a.payload() {
        Payload::Double(d) => d.is_nan(),
        Payload::Float(f) => f.is_nan(),
        _ => false,
    }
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
