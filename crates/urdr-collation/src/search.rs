//! Finding one string inside another under a collation, for
//! `fn:contains`, `fn:starts-with`, `fn:ends-with`, `fn:substring-before`
//! and `fn:substring-after` (Functions and Operators 3.1, section 5.5).
//!
//! Under a collation, "contains" means that some stretch of the text
//! *compares equal* to the search string. With a case-blind collation,
//! `"Hello World"` contains `"WORLD"`; with one that ignores accents,
//! `"café"` contains `"cafe"`. The stretch need not have the same number of
//! characters as the search string: `æ` can equal `ae`, and characters the
//! collation ignores (such as hyphens with `alternate=shifted`) can sit
//! anywhere in it.
//!
//! The search tries each starting point from the left and, from there,
//! each end point from the shortest up, and takes the first stretch that
//! compares equal: the *minimal match* of the specification. A stretch
//! never starts on a character the collation ignores, and never starts or
//! ends in the middle of a combining sequence (a base letter and the
//! accents after it), so `e` does not match the first half of `é`
//! written as `e` plus a combining accent.
//!
//! Collation-aware comparison does not let a search skip ahead the way
//! plain text search does, so each attempt compares a stretch with the
//! search string. Two rules keep the number of attempts down: a stretch
//! that already compares greater than the search string cannot become
//! equal by growing (its weights only get longer), and a stretch never
//! holds more non-ignorable characters than [`max_chars`] allows.

use std::cmp::Ordering;
use std::ops::Range;

use icu_normalizer::properties::CanonicalCombiningClassMapBorrowed;

/// The positions of `haystack` where a match may start or end, with
/// whether the character that starts there is ignorable.
struct Boundaries {
    /// Byte offsets of every character, then the length.
    offsets: Vec<usize>,
    /// For each character: whether a match may start or end before it.
    boundary: Vec<bool>,
    /// For each character: whether the collation ignores it entirely.
    ignorable: Vec<bool>,
}

impl Boundaries {
    fn new(haystack: &str, compare: &dyn Fn(&str, &str) -> Ordering) -> Self {
        let ccc = CanonicalCombiningClassMapBorrowed::new();
        let mut offsets = Vec::with_capacity(haystack.len() + 1);
        let mut boundary = Vec::with_capacity(haystack.len());
        let mut ignorable = Vec::with_capacity(haystack.len());
        for (i, c) in haystack.char_indices() {
            offsets.push(i);
            boundary.push(ccc.get_u8(c) == 0);
            let s = &haystack[i..i + c.len_utf8()];
            ignorable.push(compare(s, "") == Ordering::Equal);
        }
        offsets.push(haystack.len());
        Boundaries {
            offsets,
            boundary,
            ignorable,
        }
    }

    fn chars(&self) -> usize {
        self.boundary.len()
    }

    /// Whether a match may end before character `j` (or at the end).
    fn may_end(&self, j: usize) -> bool {
        j == self.chars() || self.boundary[j]
    }
}

/// The most non-ignorable characters of the text a match of `needle` can
/// hold. A character of the search string has at most a few collation
/// elements (expansions such as `æ` = `ae`), and a few characters of the
/// text can make one element together (contractions such as Czech `ch`),
/// so four characters of text for each of the search string's is ample.
fn max_chars(needle: &str) -> usize {
    needle.chars().count().saturating_mul(4).saturating_add(4)
}

/// The first minimal match of `needle` in `haystack`, as a byte range.
pub(crate) fn find(
    haystack: &str,
    needle: &str,
    compare: &dyn Fn(&str, &str) -> Ordering,
) -> Option<Range<usize>> {
    if compare(needle, "") == Ordering::Equal {
        return Some(0..0);
    }
    let b = Boundaries::new(haystack, compare);
    let limit = max_chars(needle);
    for i in 0..b.chars() {
        if !b.boundary[i] || b.ignorable[i] {
            continue;
        }
        if let Some(j) = shortest_from(haystack, needle, &b, i, limit, compare) {
            return Some(b.offsets[i]..b.offsets[j]);
        }
    }
    None
}

/// The end of the shortest prefix of `haystack` that matches `needle`.
pub(crate) fn prefix(
    haystack: &str,
    needle: &str,
    compare: &dyn Fn(&str, &str) -> Ordering,
) -> Option<usize> {
    if compare(needle, "") == Ordering::Equal {
        return Some(0);
    }
    let b = Boundaries::new(haystack, compare);
    let limit = max_chars(needle);
    shortest_from(haystack, needle, &b, 0, limit, compare).map(|j| b.offsets[j])
}

/// The start of the shortest suffix of `haystack` that matches `needle`.
pub(crate) fn suffix(
    haystack: &str,
    needle: &str,
    compare: &dyn Fn(&str, &str) -> Ordering,
) -> Option<usize> {
    if compare(needle, "") == Ordering::Equal {
        return Some(haystack.len());
    }
    let b = Boundaries::new(haystack, compare);
    let limit = max_chars(needle);
    let mut counted = 0;
    for i in (0..b.chars()).rev() {
        if !b.ignorable[i] {
            counted += 1;
            if counted > limit {
                break;
            }
        }
        if !b.boundary[i] {
            continue;
        }
        if compare(&haystack[b.offsets[i]..], needle) == Ordering::Equal {
            return Some(b.offsets[i]);
        }
    }
    None
}

/// The end (as a character index) of the shortest stretch starting at
/// character `i` that compares equal to `needle`.
fn shortest_from(
    haystack: &str,
    needle: &str,
    b: &Boundaries,
    i: usize,
    limit: usize,
    compare: &dyn Fn(&str, &str) -> Ordering,
) -> Option<usize> {
    let start = b.offsets[i];
    let mut counted = 0;
    for j in i + 1..=b.chars() {
        if !b.ignorable[j - 1] {
            counted += 1;
            if counted > limit {
                return None;
            }
        }
        if !b.may_end(j) {
            continue;
        }
        match compare(&haystack[start..b.offsets[j]], needle) {
            Ordering::Equal => return Some(j),
            Ordering::Greater => return None,
            Ordering::Less => {}
        }
    }
    None
}
