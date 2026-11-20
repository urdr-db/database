//! The `array:` functions (Functions and Operators 3.1, section 17.3)
//! that do not call functions; the higher-order ones live in the
//! evaluator.

use urdr_xdm::{Item, Sequence, XdmArray, XdmError, XdmResult};

use super::{integer, required_integer, type_error};

pub(super) fn call(local: &str, args: &[Sequence]) -> Option<XdmResult<Sequence>> {
    if local == "join" {
        return Some(join(&args[0]));
    }
    if local == "flatten" {
        let mut out = Vec::new();
        for item in args[0].iter() {
            flatten(item, &mut out);
        }
        return Some(Ok(Sequence::from(out)));
    }
    let a = match one_array(&args[0]) {
        Ok(a) => a,
        Err(e) => {
            return matches!(
                local,
                "size"
                    | "get"
                    | "put"
                    | "append"
                    | "subarray"
                    | "remove"
                    | "insert-before"
                    | "head"
                    | "tail"
                    | "reverse"
            )
            .then_some(Err(e));
        }
    };
    let members = a.members();
    Some(match local {
        "size" => Ok(integer(i64::try_from(members.len()).unwrap_or(i64::MAX))),
        "get" => position(&args[1], members.len()).map(|i| members[i].clone()),
        "put" => position(&args[1], members.len()).map(|i| {
            let mut v = members.to_vec();
            v[i] = args[2].clone();
            array(v)
        }),
        "append" => {
            let mut v = members.to_vec();
            v.push(args[1].clone());
            Ok(array(v))
        }
        "subarray" => subarray(members, args),
        "remove" => remove(members, &args[1]),
        "insert-before" => {
            // Inserting at size + 1 appends.
            position(&args[1], members.len() + 1).map(|i| {
                let mut v = members.to_vec();
                v.insert(i, args[2].clone());
                array(v)
            })
        }
        "head" => members.first().cloned().ok_or_else(empty_array),
        "tail" => {
            if members.is_empty() {
                Err(empty_array())
            } else {
                Ok(array(members[1..].to_vec()))
            }
        }
        "reverse" => Ok(array(members.iter().rev().cloned().collect())),
        _ => return None,
    })
}

fn array(members: Vec<Sequence>) -> Sequence {
    Sequence::one(Item::Array(XdmArray::from(members)))
}

/// An `array(*)` argument.
pub(crate) fn one_array(seq: &Sequence) -> XdmResult<XdmArray> {
    match (seq.get(0), seq.len()) {
        (Some(Item::Array(a)), 1) => Ok(a.clone()),
        _ => Err(type_error("expected a single array")),
    }
}

fn out_of_bounds() -> XdmError {
    XdmError::new("FOAY0001", "the array position is out of bounds")
}

fn empty_array() -> XdmError {
    XdmError::new("FOAY0001", "the array is empty")
}

/// A 1-based position argument as a 0-based index below `len`.
fn position(arg: &Sequence, len: usize) -> XdmResult<usize> {
    let p = required_integer(arg)?;
    usize::try_from(p)
        .ok()
        .and_then(|p| p.checked_sub(1))
        .filter(|i| *i < len)
        .ok_or_else(out_of_bounds)
}

fn subarray(members: &[Sequence], args: &[Sequence]) -> XdmResult<Sequence> {
    let start = required_integer(&args[1])?;
    let start = usize::try_from(start)
        .ok()
        .filter(|s| *s >= 1 && *s <= members.len() + 1)
        .ok_or_else(out_of_bounds)?
        - 1;
    let len = match args.get(2) {
        Some(l) => {
            let l = required_integer(l)?;
            let l = usize::try_from(l)
                .map_err(|_| XdmError::new("FOAY0002", "the length is negative"))?;
            if start + l > members.len() {
                return Err(out_of_bounds());
            }
            l
        }
        None => members.len() - start,
    };
    Ok(array(members[start..start + len].to_vec()))
}

fn remove(members: &[Sequence], positions: &Sequence) -> XdmResult<Sequence> {
    let mut drop = Vec::new();
    for p in positions.iter() {
        drop.push(position(&Sequence::one(p.clone()), members.len())?);
    }
    Ok(array(
        members
            .iter()
            .enumerate()
            .filter(|(i, _)| !drop.contains(i))
            .map(|(_, m)| m.clone())
            .collect(),
    ))
}

fn join(arrays: &Sequence) -> XdmResult<Sequence> {
    let mut out = Vec::new();
    for item in arrays.iter() {
        let Item::Array(a) = item else {
            return Err(type_error("array:join takes arrays"));
        };
        out.extend(a.members().iter().cloned());
    }
    Ok(array(out))
}

fn flatten(item: &Item, out: &mut Vec<Item>) {
    match item {
        Item::Array(a) => {
            for member in a.members() {
                for i in member.iter() {
                    flatten(i, out);
                }
            }
        }
        other => out.push(other.clone()),
    }
}
