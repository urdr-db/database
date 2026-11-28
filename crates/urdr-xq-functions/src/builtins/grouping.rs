//! `urdr:group-by` and `urdr:group-adjacent`, which find the groups of
//! `xsl:for-each-group` (XSLT 3.0, section 19.1) for the codepoint
//! collation.
//!
//! Both take the population and the grouping keys of each of its items:
//! one array for each item, or one atomic value for an item whose key is
//! that value alone. They give one array for each group, in the order of
//! the groups' first items: its first member is the group's grouping key
//! and its second the group's items in population order.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use urdr_xdm::{AtomicType, AtomicValue, Item, MapKey, Payload, Sequence, XdmArray, XdmResult};
use urdr_xsd_types::Comparison;

use super::deep_equal::deep_equal;
use super::{Context, atomize_item, type_error};

pub(super) fn call(local: &str, args: &[Sequence], cx: &dyn Context) -> XdmResult<Sequence> {
    let tz = cx.implicit_timezone();
    let (items, keys) = (&args[0], &args[1]);
    if items.len() != keys.len() {
        return Err(type_error(format!(
            "{} items have {} grouping keys",
            items.len(),
            keys.len()
        )));
    }
    if local == "group-adjacent" {
        adjacent(items, keys, tz)
    } else {
        by(items, keys, tz)
    }
}

/// Puts the grouping keys of one item in `values`, in place of what is
/// there: the atomized members of its array, or its one atomic value,
/// with untyped values made strings if `strings`.
///
/// # Errors
/// `XPTY0004` when the keys are neither an array nor an atomic value, and
/// the errors of atomizing a member.
fn keys_of(key: &Item, strings: bool, values: &mut Vec<AtomicValue>) -> XdmResult<()> {
    values.clear();
    match key {
        Item::Array(members) => {
            for item in members.members().iter().flat_map(Sequence::iter) {
                atomize_item(item, values)?;
            }
        }
        Item::Atomic(value) => values.push(value.clone()),
        _ => {
            return Err(type_error(
                "the grouping keys of an item are an array or one atomic value",
            ));
        }
    }
    if strings {
        for value in values.iter_mut() {
            if value.type_annotation() == AtomicType::UntypedAtomic {
                *value = AtomicValue::string(value.as_str().unwrap_or_default());
            }
        }
    }
    Ok(())
}

/// A group being collected: its key, its items, and the position after
/// the item added last.
struct Group {
    key: Vec<AtomicValue>,
    items: Vec<Item>,
    last: usize,
}

fn groups(groups: Vec<Group>) -> Sequence {
    groups
        .into_iter()
        .map(|g| {
            let key: Sequence = g.key.into_iter().map(Item::Atomic).collect();
            Item::Array(XdmArray::from(vec![key, Sequence::from(g.items)]))
        })
        .collect()
}

/// The kinds of key for which two values can be equal (`eq`) without
/// being the same map key: a number that is a decimal or integer beside
/// one that is a float or double (they are compared as the latter, which
/// rounds the former), and a date or time with a timezone beside one
/// without (which takes the implicit timezone).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Loose {
    Exact,
    Binary,
    Zoned,
    Local,
}

impl Loose {
    pub(super) fn of(value: &AtomicValue) -> Option<Self> {
        match value.payload() {
            Payload::Integer(_) | Payload::Decimal(_) => Some(Self::Exact),
            Payload::Float(_) | Payload::Double(_) => Some(Self::Binary),
            Payload::DateTime(d) if d.timezone.is_some() => Some(Self::Zoned),
            Payload::DateTime(_) => Some(Self::Local),
            _ => None,
        }
    }

    /// The kind whose values may equal a value of this kind though they
    /// are other map keys.
    pub(super) fn other(self) -> Self {
        match self {
            Self::Exact => Self::Binary,
            Self::Binary => Self::Exact,
            Self::Zoned => Self::Local,
            Self::Local => Self::Zoned,
        }
    }
}

/// `urdr:group-by($items as item()*, $keys as item()*) as array(*)*`:
/// an item is in the group of each of its distinct keys ([`keys_of`]), and
/// a group's key is that of its first item. Keys are equal as `fn:distinct-values`
/// has them with the codepoint collation, and like its values an untyped
/// key is a string.
///
/// Groups are found by map key, which is the same equality except for
/// the kinds of [`Loose`]: a key of such a kind that is no map key yet is
/// compared with the keys of the other kind, when there are any.
fn by(items: &Sequence, keys: &Sequence, tz: i16) -> XdmResult<Sequence> {
    let mut found: Vec<Group> = Vec::new();
    let mut index: HashMap<MapKey, usize> = HashMap::new();
    // The groups whose key is of each loose kind.
    let mut loose: [Vec<usize>; 4] = Default::default();
    // The keys of the item at hand, in a list used again for each item.
    let mut values = Vec::new();
    for (p, (item, keys)) in items.iter().zip(keys.iter()).enumerate() {
        keys_of(keys, true, &mut values)?;
        for key in values.drain(..) {
            let kind = Loose::of(&key);
            let g = match index.entry(MapKey::new(key)) {
                Entry::Occupied(e) => *e.get(),
                Entry::Vacant(e) => {
                    let key = e.key().value();
                    let equal = kind.and_then(|k| {
                        loose[k.other() as usize].iter().copied().find(|&g| {
                            found[g].key.first().is_some_and(|other| {
                                urdr_xsd_types::compare(other, key, Comparison::Eq, tz)
                                    .unwrap_or(false)
                            })
                        })
                    });
                    let g = equal.unwrap_or_else(|| {
                        if let Some(k) = kind {
                            loose[k as usize].push(found.len());
                        }
                        found.push(Group {
                            key: vec![key.clone()],
                            items: Vec::new(),
                            last: 0,
                        });
                        found.len() - 1
                    });
                    e.insert(g);
                    g
                }
            };
            // An item with a key twice is in the key's group once.
            let group = &mut found[g];
            if group.last != p + 1 {
                group.last = p + 1;
                group.items.push(item.clone());
            }
        }
    }
    Ok(groups(found))
}

/// `urdr:group-adjacent($items as item()*, $keys as item()*) as
/// array(*)*`: items that follow one another with keys ([`keys_of`]) that are
/// `fn:deep-equal` (with the codepoint collation) are one group, whose
/// key is that of its first item, as it is.
///
/// # Errors
/// Those of `fn:deep-equal`; none for atomic values.
fn adjacent(items: &Sequence, keys: &Sequence, tz: i16) -> XdmResult<Sequence> {
    let mut found: Vec<(Sequence, Vec<Item>)> = Vec::new();
    let mut values = Vec::new();
    for (item, key) in items.iter().zip(keys.iter()) {
        keys_of(key, false, &mut values)?;
        let key = match values.as_slice() {
            [one] => Sequence::one(Item::Atomic(one.clone())),
            _ => values.drain(..).map(Item::Atomic).collect(),
        };
        match found.last_mut() {
            Some((last, group)) if deep_equal(last, &key, tz)? => group.push(item.clone()),
            _ => found.push((key, vec![item.clone()])),
        }
    }
    Ok(found
        .into_iter()
        .map(|(key, items)| Item::Array(XdmArray::from(vec![key, Sequence::from(items)])))
        .collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use super::*;
    use urdr_xdm::{XdmError, XdmMap};

    /// A context with the defaults and no clock.
    struct Plain;

    impl Context for Plain {
        fn implicit_timezone(&self) -> i16 {
            0
        }

        fn current_datetime(&self) -> XdmResult<urdr_xdm::DateTime> {
            Err(XdmError::new("FOER0000", "this test has no clock"))
        }
    }

    fn atomic(value: &str) -> Item {
        Item::Atomic(AtomicValue::string(value))
    }

    fn array(values: &[&str]) -> Item {
        let members: Vec<Sequence> = values.iter().map(|v| Sequence::one(atomic(v))).collect();
        Item::Array(XdmArray::from(members))
    }

    /// The groups as text: `key: items|` for each.
    fn groups_of(function: &str, keys: Vec<Item>) -> XdmResult<String> {
        let items: Sequence = (1..=keys.len())
            .map(|n| Item::Atomic(AtomicValue::integer(n as i64)))
            .collect();
        let found = call(function, &[items, Sequence::from(keys)], &Plain)?;
        let text = |s: &Sequence| {
            let values: Vec<_> = s
                .iter()
                .filter_map(Item::as_atomic)
                .map(urdr_xsd_types::to_string)
                .collect();
            values.join(" ")
        };
        Ok(found
            .iter()
            .map(|group| {
                let Item::Array(group) = group else {
                    panic!("a group is an array")
                };
                let members = group.members();
                format!("{}: {}|", text(&members[0]), text(&members[1]))
            })
            .collect())
    }

    #[test]
    fn an_atomic_value_is_the_one_key_of_its_item() {
        for function in ["group-by", "group-adjacent"] {
            let flat = groups_of(
                function,
                vec![atomic("b"), atomic("a"), atomic("a"), atomic("b")],
            );
            let arrays = groups_of(
                function,
                vec![array(&["b"]), array(&["a"]), array(&["a"]), array(&["b"])],
            );
            let mixed = groups_of(
                function,
                vec![atomic("b"), array(&["a"]), atomic("a"), array(&["b"])],
            );
            assert_eq!(flat, arrays, "{function}");
            assert_eq!(flat, mixed, "{function}");
        }
        assert_eq!(
            groups_of("group-by", vec![atomic("b"), atomic("a"), atomic("b")]).unwrap(),
            "b: 1 3|a: 2|"
        );
        assert_eq!(
            groups_of(
                "group-adjacent",
                vec![atomic("b"), atomic("a"), atomic("b")]
            )
            .unwrap(),
            "b: 1|a: 2|b: 3|"
        );
        // An array may hold no key or several; an item with a key twice
        // is in the key's group once.
        assert_eq!(
            groups_of(
                "group-by",
                vec![array(&["b", "a", "b"]), array(&[]), atomic("a")]
            )
            .unwrap(),
            "b: 1|a: 1 3|"
        );
        assert_eq!(
            groups_of(
                "group-adjacent",
                vec![
                    array(&["b", "a"]),
                    array(&["b", "a"]),
                    array(&[]),
                    atomic("b")
                ]
            )
            .unwrap(),
            "b a: 1 2|: 3|b: 4|"
        );
    }

    #[test]
    fn keys_of_another_kind_or_number_are_a_type_error() {
        for function in ["group-by", "group-adjacent"] {
            let map = Item::Map(XdmMap::new());
            let error = groups_of(function, vec![atomic("a"), map]).unwrap_err();
            assert_eq!(error.code(), "XPTY0004", "{function}");
            let items = Sequence::from(vec![atomic("x"), atomic("y")]);
            let keys = Sequence::one(atomic("a"));
            let error = call(function, &[items, keys], &Plain).unwrap_err();
            assert_eq!(error.code(), "XPTY0004", "{function}");
        }
    }
}
