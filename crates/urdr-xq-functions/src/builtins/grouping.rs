//! `urdr:group-by` and `urdr:group-adjacent`, which find the groups of
//! `xsl:for-each-group` (XSLT 3.0, section 19.1) for the codepoint
//! collation.
//!
//! Both take the population and one array of grouping keys for each of
//! its items, and give one array for each group, in the order of the
//! groups' first items: its first member is the group's grouping key and
//! its second the group's items in population order.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use urdr_xdm::{AtomicType, AtomicValue, Item, MapKey, Payload, Sequence, XdmArray, XdmResult};
use urdr_xsd_types::Comparison;

use super::deep_equal::deep_equal;
use super::{Context, atomize_item, type_error};

pub(super) fn call(local: &str, args: &[Sequence], cx: &dyn Context) -> XdmResult<Sequence> {
    let tz = cx.implicit_timezone();
    let (items, keys) = (&args[0], &args[1]);
    if local == "group-adjacent" {
        adjacent(items, keys_of(items, keys, false)?, tz)
    } else {
        Ok(by(items, keys_of(items, keys, true)?, tz))
    }
}

/// The grouping keys of each item: the atomized members of its array,
/// with untyped values made strings if `strings`.
///
/// # Errors
/// `XPTY0004` when there is not one array for each item, and the errors
/// of atomizing a member.
fn keys_of(items: &Sequence, keys: &Sequence, strings: bool) -> XdmResult<Vec<Vec<AtomicValue>>> {
    if items.len() != keys.len() {
        return Err(type_error(format!(
            "{} items have {} arrays of grouping keys",
            items.len(),
            keys.len()
        )));
    }
    let mut out = Vec::with_capacity(keys.len());
    for key in keys.iter() {
        let Item::Array(members) = key else {
            return Err(type_error("the grouping keys of an item are an array"));
        };
        let mut values = Vec::new();
        for item in members.members().iter().flat_map(Sequence::iter) {
            atomize_item(item, &mut values)?;
        }
        for value in &mut values {
            if strings && value.type_annotation() == AtomicType::UntypedAtomic {
                *value = AtomicValue::string(value.as_str().unwrap_or_default());
            }
        }
        out.push(values);
    }
    Ok(out)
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
enum Loose {
    Exact,
    Binary,
    Zoned,
    Local,
}

impl Loose {
    fn of(value: &AtomicValue) -> Option<Self> {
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
    fn other(self) -> Self {
        match self {
            Self::Exact => Self::Binary,
            Self::Binary => Self::Exact,
            Self::Zoned => Self::Local,
            Self::Local => Self::Zoned,
        }
    }
}

/// `urdr:group-by($items as item()*, $keys as array(*)*) as array(*)*`:
/// an item is in the group of each of its distinct keys, and a group's
/// key is that of its first item. Keys are equal as `fn:distinct-values`
/// has them with the codepoint collation, and like its values an untyped
/// key is a string.
///
/// Groups are found by map key, which is the same equality except for
/// the kinds of [`Loose`]: a key of such a kind that is no map key yet is
/// compared with the keys of the other kind, when there are any.
fn by(items: &Sequence, keys: Vec<Vec<AtomicValue>>, tz: i16) -> Sequence {
    let mut found: Vec<Group> = Vec::new();
    let mut index: HashMap<MapKey, usize> = HashMap::new();
    // The groups whose key is of each loose kind.
    let mut loose: [Vec<usize>; 4] = Default::default();
    for (p, (item, keys)) in items.iter().zip(keys).enumerate() {
        for key in keys {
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
    groups(found)
}

/// `urdr:group-adjacent($items as item()*, $keys as array(*)*) as
/// array(*)*`: items that follow one another with keys that are
/// `fn:deep-equal` (with the codepoint collation) are one group, whose
/// key is that of its first item, as it is.
///
/// # Errors
/// Those of `fn:deep-equal`; none for atomic values.
fn adjacent(items: &Sequence, keys: Vec<Vec<AtomicValue>>, tz: i16) -> XdmResult<Sequence> {
    let mut found: Vec<(Sequence, Vec<Item>)> = Vec::new();
    for (item, key) in items.iter().zip(keys) {
        let key: Sequence = key.into_iter().map(Item::Atomic).collect();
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
