//! The `map:` functions (Functions and Operators 3.1, section 17.1) that
//! do not call functions; `map:for-each` lives in the evaluator.

use std::collections::HashMap;

use urdr_xdm::{AtomicValue, Item, MapKey, Sequence, XdmArray, XdmError, XdmMap, XdmResult};

use super::{atomize, integer, required_atomic, required_string, type_error};

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    Some(match local {
        "size" => one_map(&args[0]).map(|m| integer(i64::try_from(m.len()).unwrap_or(i64::MAX))),
        "keys" => one_map(&args[0]).map(|m| m.keys().cloned().map(Item::Atomic).collect()),
        "contains" => one_map(&args[0]).and_then(|m| {
            let k = required_atomic(&args[1])?;
            Ok(super::boolean(m.contains_key(&k)))
        }),
        "get" => one_map(&args[0]).and_then(|m| {
            let k = required_atomic(&args[1])?;
            Ok(m.get(&k).cloned().unwrap_or_default())
        }),
        "put" => one_map(&args[0]).and_then(|mut m| {
            m.insert(required_atomic(&args[1])?, args[2].clone());
            Ok(Sequence::one(Item::Map(m)))
        }),
        "entry" => required_atomic(&args[0]).map(|k| {
            let mut m = XdmMap::new();
            m.insert(k, args[1].clone());
            Sequence::one(Item::Map(m))
        }),
        "remove" => one_map(&args[0]).and_then(|mut m| {
            for k in atomize(&args[1])? {
                m.remove(&k);
            }
            Ok(Sequence::one(Item::Map(m)))
        }),
        "merge" => merge(args),
        "find" => required_atomic(&args[1]).map(|k| {
            let mut found = Vec::new();
            for item in args[0].iter() {
                find(item, &k, &mut found);
            }
            Sequence::one(Item::Array(XdmArray::from(found)))
        }),
        _ => return None,
    })
}

/// A `map(*)` argument.
pub(crate) fn one_map(seq: &Sequence) -> XdmResult<XdmMap> {
    match (seq.get(0), seq.len()) {
        (Some(Item::Map(m)), 1) => Ok(m.clone()),
        _ => Err(type_error("expected a single map")),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Duplicates {
    UseFirst,
    UseLast,
    Combine,
    Reject,
}

fn merge(args: &[Sequence]) -> XdmResult<Sequence> {
    let mut policy = Duplicates::UseFirst;
    if let Some(options) = args.get(1) {
        let options = one_map(options)?;
        if let Some(d) = options.get(&AtomicValue::string("duplicates")) {
            let d = required_string(d)?;
            policy = match &*d {
                "use-first" | "use-any" => Duplicates::UseFirst,
                "use-last" => Duplicates::UseLast,
                "combine" => Duplicates::Combine,
                "reject" => Duplicates::Reject,
                other => {
                    return Err(XdmError::new(
                        "FOJS0005",
                        format!("'{other}' is not a valid duplicates option"),
                    ));
                }
            };
        }
    }
    if policy == Duplicates::Combine {
        return Ok(Sequence::one(Item::Map(combine(&args[0])?)));
    }
    let mut out = XdmMap::new();
    for item in args[0].iter() {
        let Item::Map(m) = item else {
            return Err(type_error("map:merge takes maps"));
        };
        for (k, v) in m.iter() {
            match out.get(k) {
                None => out.insert(k.clone(), v.clone()),
                Some(old) => match policy {
                    Duplicates::UseFirst => {}
                    Duplicates::UseLast => out.insert(k.clone(), v.clone()),
                    Duplicates::Combine => {
                        let combined: Sequence = old.iter().chain(v.iter()).cloned().collect();
                        out.insert(k.clone(), combined);
                    }
                    Duplicates::Reject => {
                        return Err(XdmError::new("FOJS0003", "the maps have a key in common"));
                    }
                },
            }
        }
    }
    Ok(Sequence::one(Item::Map(out)))
}

/// `map:merge` with `duplicates: combine`: the values of each key are
/// gathered first and joined once, so that a key that many maps share
/// costs time in proportion to its values, not to their square. Keys keep
/// the order in which they are first seen.
fn combine(maps: &Sequence) -> XdmResult<XdmMap> {
    let mut slots: HashMap<MapKey, usize> = HashMap::new();
    let mut entries: Vec<(AtomicValue, Vec<Item>)> = Vec::new();
    for item in maps.iter() {
        let Item::Map(m) = item else {
            return Err(type_error("map:merge takes maps"));
        };
        for (k, v) in m.iter() {
            let slot = *slots.entry(MapKey::new(k.clone())).or_insert_with(|| {
                entries.push((k.clone(), Vec::new()));
                entries.len() - 1
            });
            entries[slot].1.extend(v.iter().cloned());
        }
    }
    let mut out = XdmMap::new();
    for (k, v) in entries {
        out.insert(k, Sequence::from(v));
    }
    Ok(out)
}

/// Collects the values for `key` in maps anywhere inside `item`.
fn find(item: &Item, key: &AtomicValue, found: &mut Vec<Sequence>) {
    match item {
        Item::Map(m) => {
            if let Some(v) = m.get(key) {
                found.push(v.clone());
            }
            for (_, v) in m.iter() {
                for i in v.iter() {
                    find(i, key, found);
                }
            }
        }
        Item::Array(a) => {
            for member in a.members() {
                for i in member.iter() {
                    find(i, key, found);
                }
            }
        }
        _ => {}
    }
}
