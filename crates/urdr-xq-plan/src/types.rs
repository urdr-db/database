//! Sequence types as values: reading the types the specification writes
//! for built-in functions, and the subtype relation between sequence types
//! (XPath 3.1, section 2.5.6), which decides whether a function item
//! matches a function type such as `function(xs:string) as xs:integer`.

use std::sync::Arc;

use urdr_xdm::{AtomicType, NodeKind};

use crate::{ItemTest, NodeTest, Occurrence, SeqType};

/// `item()*`, the type of an undeclared parameter or result.
#[must_use]
pub fn any_sequence() -> SeqType {
    SeqType {
        item: Some(ItemTest::Any),
        occurrence: Occurrence::ZeroOrMore,
    }
}

/// `empty-sequence()`.
#[must_use]
pub fn empty_sequence() -> SeqType {
    SeqType {
        item: None,
        occurrence: Occurrence::Optional,
    }
}

/// Reads a sequence type in the form the function catalog of *Functions
/// and Operators 3.1* writes them (`xs:string?`, `node()*`,
/// `function(item()*) as xs:boolean`, `map(xs:string, item())`). `none`,
/// the result of a function that never returns, reads as
/// `empty-sequence()`, which is a subtype of every type that allows no
/// items. Returns `None` for anything else.
#[must_use]
pub fn parse_seq_type(text: &str) -> Option<SeqType> {
    let mut p = Parser { s: text.trim() };
    let t = p.seq_type()?;
    p.s.trim().is_empty().then_some(t)
}

struct Parser<'s> {
    s: &'s str,
}

impl Parser<'_> {
    fn eat(&mut self, token: &str) -> bool {
        self.s = self.s.trim_start();
        match self.s.strip_prefix(token) {
            Some(rest) => {
                self.s = rest;
                true
            }
            None => false,
        }
    }

    fn name(&mut self) -> &str {
        self.s = self.s.trim_start();
        let end = self
            .s
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, ':' | '-' | '_' | '.')))
            .unwrap_or(self.s.len());
        let (name, rest) = self.s.split_at(end);
        self.s = rest;
        name
    }

    fn seq_type(&mut self) -> Option<SeqType> {
        if self.eat("none") || self.eat("empty-sequence()") {
            return Some(empty_sequence());
        }
        let item = self.item_type()?;
        let occurrence = if self.eat("?") {
            Occurrence::Optional
        } else if self.eat("*") {
            Occurrence::ZeroOrMore
        } else if self.eat("+") {
            Occurrence::OneOrMore
        } else {
            Occurrence::One
        };
        Some(SeqType {
            item: Some(item),
            occurrence,
        })
    }

    fn item_type(&mut self) -> Option<ItemTest> {
        let name = self.name().to_owned();
        if let Some(local) = name.strip_prefix("xs:") {
            if local == "numeric" {
                return Some(ItemTest::Numeric);
            }
            if local == "error" {
                return Some(ItemTest::Error);
            }
            return AtomicType::from_local_name(local).map(ItemTest::Atomic);
        }
        if !self.eat("(") {
            return None;
        }
        let test = match name.as_str() {
            "item" => ItemTest::Any,
            "node" => ItemTest::Node(NodeTest::AnyKind),
            "element" => ItemTest::Node(self.element()?),
            "document-node" => ItemTest::Node(if self.s.trim_start().starts_with(')') {
                NodeTest::Kind(NodeKind::Document)
            } else {
                let ItemTest::Node(inner) = self.item_type()? else {
                    return None;
                };
                NodeTest::Document(Box::new(inner))
            }),
            "map" if self.eat("*") => ItemTest::AnyMap,
            "map" => {
                let ItemTest::Atomic(key) = self.item_type()? else {
                    return None;
                };
                if !self.eat(",") {
                    return None;
                }
                ItemTest::Map(key, Box::new(self.seq_type()?))
            }
            "array" if self.eat("*") => ItemTest::AnyArray,
            "array" => ItemTest::Array(Box::new(self.seq_type()?)),
            "function" if self.eat("*") => ItemTest::AnyFunction,
            "function" => {
                let mut params = Vec::new();
                while !self.s.trim_start().starts_with(')') {
                    params.push(self.seq_type()?);
                    if !self.eat(",") {
                        break;
                    }
                }
                if !(self.eat(")") && self.eat("as")) {
                    return None;
                }
                return Some(ItemTest::Function {
                    params,
                    ret: Box::new(self.seq_type()?),
                });
            }
            _ => return None,
        };
        self.eat(")").then_some(test)
    }

    /// The inside of `element(...)`.
    fn element(&mut self) -> Option<NodeTest> {
        let name = if self.eat("*") {
            String::new()
        } else {
            self.name().to_owned()
        };
        let (namespace, local) = match name.as_str() {
            "" => (None, None),
            n => {
                let (prefix, local) = n.split_once(':')?;
                let uri = match prefix {
                    "fn" => "http://www.w3.org/2005/xpath-functions",
                    _ => return None,
                };
                (Some(Arc::from(uri)), Some(Arc::from(local)))
            }
        };
        Some(NodeTest::Name {
            kind: NodeKind::Element,
            namespace,
            local,
        })
    }
}

/// Whether every value of `a` is a value of `b` (XPath 3.1, section
/// 2.5.6.1). Where a node or atomic case is not decided here, the answer
/// is `false`.
#[must_use]
pub fn is_subtype(a: &SeqType, b: &SeqType) -> bool {
    // xs:error has no values: `xs:error?` and `xs:error*` hold only the
    // empty sequence, `xs:error` and `xs:error+` nothing at all.
    if a.item == Some(ItemTest::Error) {
        return !a.occurrence.allows(0) || is_subtype(&empty_sequence(), b);
    }
    if b.item == Some(ItemTest::Error) {
        return b.occurrence.allows(0) && is_subtype(a, &empty_sequence());
    }
    let Some(ai) = &a.item else {
        // empty-sequence() is a subtype of every type that allows no items.
        return b.item.is_none() || b.occurrence.allows(0);
    };
    let Some(bi) = &b.item else {
        return false;
    };
    occurrence_within(a.occurrence, b.occurrence) && is_item_subtype(ai, bi)
}

fn occurrence_within(a: Occurrence, b: Occurrence) -> bool {
    use Occurrence::{One, OneOrMore, Optional, ZeroOrMore};
    match b {
        ZeroOrMore => true,
        Optional => matches!(a, One | Optional),
        OneOrMore => matches!(a, One | OneOrMore),
        One => a == One,
    }
}

fn is_numeric_type(t: AtomicType) -> bool {
    t.is_subtype_of(AtomicType::Double)
        || t.is_subtype_of(AtomicType::Float)
        || t.is_subtype_of(AtomicType::Decimal)
}

/// Whether every item of type `a` is of type `b` (XPath 3.1, section
/// 2.5.6.2).
#[must_use]
pub fn is_item_subtype(a: &ItemTest, b: &ItemTest) -> bool {
    use ItemTest as T;
    match (a, b) {
        (_, T::Any) | (T::Error, _) => true,
        (T::Atomic(x), T::Atomic(y)) => x.is_subtype_of(*y),
        (T::Atomic(x), T::Numeric) => is_numeric_type(*x),
        (T::Numeric, T::Numeric) => true,
        (T::Numeric, T::Atomic(y)) => *y == AtomicType::AnyAtomicType,
        // A schema-defined type: by its derivation, and through the
        // nearest built-in type of an atomic type.
        (T::Schema(x), T::Schema(y)) => x.is_subtype_of(y),
        (T::Schema(x), T::Atomic(y)) => x.is_subtype_of_atomic(*y),
        (T::Schema(x), T::Numeric) => {
            x.builtin() != AtomicType::AnyAtomicType && is_numeric_type(x.builtin())
        }
        (T::Atomic(x), T::Schema(y)) => y.admits_atomic(&urdr_xdm::TypeAnnotation::Atomic(*x)),
        (T::Node(x), T::Node(y)) => is_node_subtype(x, y),
        (
            T::AnyFunction
            | T::Function { .. }
            | T::AnyMap
            | T::Map(..)
            | T::AnyArray
            | T::Array(_),
            T::AnyFunction,
        )
        | (T::AnyMap | T::Map(..), T::AnyMap)
        | (T::AnyArray | T::Array(_), T::AnyArray) => true,
        (T::AnyMap, T::Map(k, v)) => {
            *k == AtomicType::AnyAtomicType && is_subtype(&any_sequence(), v)
        }
        (T::Map(k1, v1), T::Map(k2, v2)) => k1.is_subtype_of(*k2) && is_subtype(v1, v2),
        (T::AnyArray, T::Array(t)) => is_subtype(&any_sequence(), t),
        (T::Array(t1), T::Array(t2)) => is_subtype(t1, t2),
        (
            T::Function {
                params: pa,
                ret: ra,
            },
            T::Function {
                params: pb,
                ret: rb,
            },
        ) => {
            pa.len() == pb.len()
                && pa.iter().zip(pb).all(|(a, b)| is_subtype(b, a))
                && is_subtype(ra, rb)
        }
        // A map is a function of one atomic key that returns the value or
        // nothing; an array a function of one integer position.
        (T::AnyMap | T::Map(..), T::Function { params, ret }) => {
            let value = match a {
                T::Map(_, v) => optional(v),
                _ => any_sequence(),
            };
            params.len() == 1
                && is_subtype(&params[0], &atomic(AtomicType::AnyAtomicType))
                && is_subtype(&value, ret)
        }
        (T::AnyArray | T::Array(_), T::Function { params, ret }) => {
            let member = match a {
                T::Array(t) => (**t).clone(),
                _ => any_sequence(),
            };
            params.len() == 1
                && is_subtype(&params[0], &atomic(AtomicType::Integer))
                && is_subtype(&member, ret)
        }
        _ => false,
    }
}

fn atomic(t: AtomicType) -> SeqType {
    SeqType {
        item: Some(ItemTest::Atomic(t)),
        occurrence: Occurrence::One,
    }
}

/// `t` with an occurrence that also allows no items.
fn optional(t: &SeqType) -> SeqType {
    SeqType {
        item: t.item.clone(),
        occurrence: match t.occurrence {
            Occurrence::One | Occurrence::Optional => Occurrence::Optional,
            _ => Occurrence::ZeroOrMore,
        },
    }
}

pub(crate) fn kind_of(t: &NodeTest) -> Option<NodeKind> {
    match t {
        NodeTest::AnyKind => None,
        NodeTest::Kind(k) | NodeTest::Name { kind: k, .. } => Some(*k),
        NodeTest::Pi(_) => Some(NodeKind::ProcessingInstruction),
        NodeTest::Document(_) => Some(NodeKind::Document),
        NodeTest::Typed { test, .. } => kind_of(test),
        NodeTest::Schema { kind, .. } => Some(*kind),
    }
}

fn is_node_subtype(a: &NodeTest, b: &NodeTest) -> bool {
    use NodeTest as N;
    match (a, b) {
        (_, N::AnyKind) => true,
        (N::AnyKind, _) => false,
        (N::Typed { test, .. }, N::Kind(_) | N::Name { .. } | N::Pi(_) | N::Document(_)) => {
            is_node_subtype(test, b)
        }
        // `element(N1, T1)` is a subtype of `element(N2, T2)` when T1 is
        // T2 or derived from it (XPath 3.1, section 2.5.6.2).
        (
            N::Typed {
                test: ta,
                namespace: na,
                local: la,
                nillable: xa,
                ty: da,
            },
            N::Typed {
                test: tb,
                namespace: nb,
                local: lb,
                nillable: xb,
                ty: db,
            },
        ) if (na == nb && la == lb)
            || matches!((da, db), (Some(x), Some(y)) if y.derives(&x.annotation())) =>
        {
            is_node_subtype(ta, tb) && (!xa || *xb)
        }
        // Every type derives from `xs:anyType`: `element(N, xs:anyType?)`
        // is `element(N)`, which also allows nilled elements, and
        // `attribute(N, xs:anySimpleType)` is `attribute(N)`.
        (
            _,
            N::Typed {
                test: tb,
                namespace,
                local,
                nillable,
                ..
            },
        ) if &**namespace == urdr_xdm::XS_NAMESPACE
            && (&**local == "anyType"
                || (&**local == "anySimpleType" && kind_of(tb) == Some(NodeKind::Attribute))) =>
        {
            let nilled = match a {
                N::Typed { nillable, .. } => *nillable,
                _ => kind_of(a) != Some(NodeKind::Attribute),
            };
            is_node_subtype(a, tb) && (*nillable || !nilled)
        }
        (_, N::Typed { .. }) => false,
        (_, N::Kind(k)) => kind_of(a) == Some(*k),
        (N::Pi(x), N::Pi(y)) => x == y,
        (
            N::Name {
                kind: ka,
                namespace: na,
                local: la,
            },
            N::Name {
                kind: kb,
                namespace: nb,
                local: lb,
            },
        ) => ka == kb && (nb.is_none() || na == nb) && (lb.is_none() || la == lb),
        (
            N::Kind(ka),
            N::Name {
                kind: kb,
                namespace: None,
                local: None,
            },
        ) => ka == kb,
        (N::Document(x), N::Document(y)) => is_node_subtype(x, y),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> SeqType {
        parse_seq_type(s).unwrap_or_else(|| panic!("{s}"))
    }

    #[test]
    fn reads_catalog_types() {
        for s in [
            "xs:string?",
            "item()*",
            "node()",
            "element(*)",
            "element(fn:analyze-string-result)",
            "document-node(element(*))?",
            "function(item()*, item()) as item()*",
            "map(xs:string, item())",
            "array(*)*",
            "none",
            "xs:numeric?",
        ] {
            assert!(parse_seq_type(s).is_some(), "{s}");
        }
        assert!(parse_seq_type("xs:nope").is_none());
    }

    #[test]
    fn subtypes() {
        assert!(is_subtype(&t("xs:integer"), &t("xs:decimal?")));
        assert!(!is_subtype(&t("xs:decimal?"), &t("xs:integer")));
        assert!(is_subtype(&t("xs:integer"), &t("xs:numeric")));
        assert!(is_subtype(&t("none"), &t("xs:string*")));
        assert!(!is_subtype(&t("none"), &t("xs:string")));
        assert!(is_subtype(&t("element(*)"), &t("node()")));
        // Parameters are contravariant, results covariant.
        let f = t("function(xs:numeric?) as xs:numeric?");
        assert!(is_subtype(&f, &t("function(xs:integer) as xs:numeric?")));
        assert!(!is_subtype(&f, &t("function(xs:numeric) as xs:numeric")));
        assert!(!is_subtype(&f, &t("function(item()) as xs:numeric?")));
        assert!(is_subtype(
            &t("map(*)"),
            &t("function(xs:anyAtomicType) as item()*")
        ));
        assert!(!is_subtype(&t("map(*)"), &t("map(xs:string, item())")));
        assert!(is_subtype(
            &t("array(xs:string)"),
            &t("function(xs:integer) as xs:string")
        ));
    }
}
