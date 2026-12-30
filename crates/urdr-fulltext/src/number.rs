//! The numbers of a document's units (work package U-11, decision
//! `unit-numbers`).
//!
//! Postings name a unit by its number in its document. Numbers grow in
//! document order, and a unit keeps its own for as long as it is there,
//! so a unit put in or taken out leaves the postings of the others alone.
//! That takes room between numbers. A number is therefore a pair: a *main*
//! part, which counts the units of a document when it is indexed whole
//! (1, 2, 3 …), and a *part between*, 0 for those units. A unit put in
//! between units 4 and 5 gets main part 4 and a part between from the
//! four thousand million there are. Both are kept in one `u64`, the main
//! part in the upper half, so numbers compare as units are ordered.
//!
//! Almost every unit of almost every document has part between 0, which
//! is therefore written in no bytes at all.

use urdr_index::{IndexError, Result};

use crate::index::{corrupt, put_doc, put_varint, read_doc, varint};

/// How far apart units are put that are added one after another in the
/// same place, so that the next ones find room too.
const STEP: u64 = 1 << 16;

/// Marks a part between in a key: more than any length byte of a number
/// written by [`put_doc`], so units between two others sort between them.
const BETWEEN: u8 = 0x10;

/// The number of the unit at place `i` (from 0) in a document indexed
/// whole.
pub(crate) fn fresh(i: usize) -> u64 {
    (i as u64 + 1) << 32
}

/// The place of the unit numbered `n` in a document indexed whole.
pub(crate) fn place(n: u64) -> usize {
    (n >> 32).saturating_sub(1) as usize
}

/// The number after `n` in a document whose units came one after another.
pub(crate) fn next_main(n: u64) -> u64 {
    ((n >> 32) + 1) << 32
}

fn between(n: u64) -> u64 {
    n & u64::from(u32::MAX)
}

/// Appends number `n`, which comes after `prev` or is the same.
pub(crate) fn put(prev: u64, n: u64, out: &mut Vec<u8>) {
    let gap = (n >> 32) - (prev >> 32);
    if n == prev {
        out.push(0);
    } else if between(n) == 0 {
        put_varint(gap as usize + 1, out);
    } else {
        out.push(1);
        put_varint(gap as usize, out);
        put_varint(between(n) as usize, out);
    }
}

/// Reads a number written by [`put`] after `prev`.
///
/// A search calls this for every posting it passes, and nearly all of
/// them are one byte: the gap to a unit with part between 0. That case is
/// decided here, inlined into the reading loops; the rest is a call.
#[inline]
pub(crate) fn read(b: &[u8], at: &mut usize, prev: u64) -> Result<u64> {
    match b.get(*at) {
        Some(&n @ 2..0x80) => {
            *at += 1;
            // The main parts are the upper halves, so a sum that does not
            // fit is a main part that does not. It is more than `prev`,
            // as the gap is at least 1.
            let gap = u64::from(n - 1) << 32;
            (prev - between(prev)).checked_add(gap).ok_or_else(bad)
        }
        _ => read_long(b, at, prev),
    }
}

#[cold]
fn bad() -> IndexError {
    corrupt("bad unit number")
}

/// [`read`] for numbers of any length.
#[inline(never)]
fn read_long(b: &[u8], at: &mut usize, prev: u64) -> Result<u64> {
    let (gap, sub) = match varint(b, at)? {
        0 => return Ok(prev),
        1 => (varint(b, at)?, varint(b, at)?),
        n => (n - 1, 0),
    };
    let main = (prev >> 32).checked_add(gap as u64).ok_or_else(bad)?;
    let main = u32::try_from(main).map_err(|_| bad())?;
    let sub = u32::try_from(sub).map_err(|_| bad())?;
    let n = u64::from(main) << 32 | u64::from(sub);
    if n <= prev {
        return Err(bad());
    }
    Ok(n)
}

/// Appends number `n` to a key.
pub(crate) fn put_key(out: &mut Vec<u8>, n: u64) {
    put_doc(out, n >> 32);
    if between(n) != 0 {
        out.push(BETWEEN);
        put_doc(out, between(n));
    }
}

/// Splits a number written by [`put_key`] off the front of `b`.
pub(crate) fn read_key(b: &[u8]) -> Result<(u64, &[u8])> {
    let part = |b| -> Result<(u64, &[u8])> {
        let (n, rest) = read_doc(b)?;
        let n = u32::try_from(n).map_err(|_| corrupt("bad unit number"))?;
        Ok((u64::from(n), rest))
    };
    let (main, rest) = part(b)?;
    match rest.split_first() {
        Some((&BETWEEN, rest)) => {
            let (sub, rest) = part(rest)?;
            Ok((main << 32 | sub, rest))
        }
        _ => Ok((main << 32, rest)),
    }
}

/// Numbers for `n` new units between those numbered `after` and `before`
/// (`None`: at the end), in order. `None` when there is no room.
pub(crate) fn assign(after: u64, before: Option<u64>, n: usize) -> Option<Vec<u64>> {
    let n = n as u64;
    let first = (after >> 32) + 1;
    // Whole numbers where they fit, as in a document indexed whole.
    let mains = match before {
        None => u64::from(u32::MAX) + 1,
        Some(b) => (b >> 32) + u64::from(between(b) != 0),
    };
    if n <= mains.saturating_sub(first) {
        return Some((first..first + n).map(|m| m << 32).collect());
    }
    let before = before?;
    let gap = before.checked_sub(after)?;
    if n >= gap {
        return None;
    }
    let even = gap / (n + 1);
    let step = even.min(STEP);
    Some(match (between(after) != 0, between(before) != 0) {
        // Close to the unit put in last: the next one probably comes on
        // the same side of it.
        (true, false) => (1..=n).map(|i| after + step * i).collect(),
        (false, true) => (1..=n).rev().map(|i| before - step * i).collect(),
        _ => (1..=n).map(|i| after + even * i).collect(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use proptest::prelude::*;

    use super::*;

    fn number() -> impl Strategy<Value = u64> {
        let main = prop_oneof![0u32..300, any::<u32>()];
        let sub = prop_oneof![3 => Just(0u32), 1 => 0u32..300, 1 => any::<u32>()];
        (main, sub).prop_map(|(m, s)| u64::from(m) << 32 | u64::from(s))
    }

    proptest! {
        #[test]
        fn numbers_come_back_as_written(a in number(), b in number(), rest in 0u8..8) {
            let (a, b) = (a.min(b), a.max(b));
            let mut v = Vec::new();
            put(a, b, &mut v);
            let mut at = 0;
            prop_assert_eq!(read(&v, &mut at, a).unwrap(), b);
            prop_assert_eq!(at, v.len());
            let mut k = Vec::new();
            put_key(&mut k, b);
            k.push(rest);
            prop_assert_eq!(read_key(&k).unwrap(), (b, &[rest][..]));
        }

        /// Keys sort by number first, then by the position after it.
        #[test]
        fn keys_sort_as_numbers(
            a in (number(), any::<u32>()),
            b in (number(), any::<u32>()),
        ) {
            let key = |(n, position): (u64, u32)| {
                let mut k = Vec::new();
                put_key(&mut k, n);
                put_doc(&mut k, u64::from(position));
                k
            };
            prop_assert_eq!(key(a).cmp(&key(b)), a.cmp(&b));
        }

        #[test]
        fn new_numbers_lie_between_their_neighbours(
            a in number(),
            b in number(),
            n in 1usize..200,
            end in any::<bool>(),
        ) {
            let (a, b) = (a.min(b), a.max(b));
            let before = (!end).then_some(b);
            match assign(a, before, n) {
                Some(got) => {
                    prop_assert_eq!(got.len(), n);
                    prop_assert!(got[0] > a);
                    prop_assert!(got.windows(2).all(|w| w[0] < w[1]));
                    prop_assert!(end || got[n - 1] < b);
                }
                None => prop_assert!(end || b - a <= n as u64),
            }
        }
    }

    #[test]
    fn a_document_indexed_whole_takes_no_more_bytes() {
        for (prev, n, want) in [
            (0, fresh(0), 1),
            (fresh(3), fresh(4), 1),
            (0, fresh(125), 1),
        ] {
            let mut v = Vec::new();
            put(prev, n, &mut v);
            assert_eq!(v.len(), want);
        }
        assert_eq!(next_main(fresh(6)), fresh(7));
        assert_eq!(next_main(fresh(6) + 9), fresh(7));
    }

    /// Units put in one after another in the same place, on either side
    /// of the last one, find room thousands of times.
    #[test]
    fn units_added_in_one_place_find_room() {
        for upwards in [true, false] {
            let (mut after, mut before) = (fresh(3), fresh(4));
            for i in 0..30_000 {
                let n = assign(after, Some(before), 1).unwrap_or_else(|| panic!("{i}"))[0];
                if upwards {
                    after = n;
                } else {
                    before = n;
                }
            }
        }
        // Always between the last two: the least room there can be.
        let (mut after, mut before) = (fresh(3), fresh(4));
        let mut i = 0;
        while let Some(n) = assign(after, Some(before), 1) {
            if i % 2 == 0 {
                after = n[0];
            } else {
                before = n[0];
            }
            i += 1;
        }
        assert!(i >= 16, "{i}");
    }

    #[test]
    fn damaged_numbers_are_refused() {
        // Not after the one before it, or too large.
        for b in [&[1u8, 0, 5][..], &[1, 0], &[0xff, 0xff, 0xff, 0xff, 0x7f]] {
            read(b, &mut 0, fresh(1) + 5).unwrap_err();
        }
        // Cut short, and past the last main part, in one byte.
        read(&[], &mut 0, 0).unwrap_err();
        read(&[0x80], &mut 0, 0).unwrap_err();
        let last = u64::from(u32::MAX) << 32;
        read(&[2], &mut 0, last).unwrap_err();
        read(&[2], &mut 0, last + 7).unwrap_err();
        assert_eq!(read(&[2], &mut 0, last - (1 << 32) + 7).unwrap(), last);
        let mut k = Vec::new();
        put_doc(&mut k, 1 << 40);
        read_key(&k).unwrap_err();
    }
}
