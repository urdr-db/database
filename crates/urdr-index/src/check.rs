//! Checking that an index holds exactly the entries its documents should
//! have (work package U-09, decision `index-check`).
//!
//! An index is right when two lists are the same: the entries worked out
//! from the documents, and the entries stored. The lists can be larger
//! than memory, and they come in different orders. So neither is kept:
//! [`Compared`] keeps, for each document of each index, how many entries
//! each list has and the sum of their hashes, a [`Tally`]. A sum does not
//! depend on the order. An entry that is missing, left over or changed
//! makes the two tallies differ, unless two sums of 64 bits are equal by
//! chance, once in 2^64.
//!
//! What is compared is what an entry says (this node, on this path, with
//! this value), not how records are cut: a list of nodes may be split
//! into records in more than one way, and lookups read each.
//!
//! The database only hands out raw records ([`crate::PathIndex::stored`]
//! and the like), so reading them back and hashing them may run on
//! another thread.

use std::collections::HashMap;

/// Records of a tree, as stored: keys and values, in key order.
pub type Records = [(Vec<u8>, Vec<u8>)];

/// How many entries there are, and the sum of their hashes, which does not
/// depend on their order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    entries: u64,
    sum: u64,
}

/// Makes each bit of the result depend on each bit of `x` (the last step
/// of the SplitMix64 generator).
fn mix(x: u64) -> u64 {
    let x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Adds `n` to the hash `h`.
pub fn hash_number(h: u64, n: u64) -> u64 {
    mix(h.wrapping_add(0x9E37_79B9_7F4A_7C15) ^ n)
}

/// Adds the bytes `b` and their length to the hash `h`, so that no two
/// splits of the same bytes into parts are the same.
pub fn hash_bytes(h: u64, b: &[u8]) -> u64 {
    let mut h = hash_number(h, b.len() as u64);
    for part in b.chunks(8) {
        let mut word = [0u8; 8];
        word[..part.len()].copy_from_slice(part);
        h = hash_number(h, u64::from_le_bytes(word));
    }
    h
}

impl Tally {
    /// Counts an entry whose parts are `parts`.
    pub fn add(&mut self, parts: &[&[u8]]) {
        self.add_hash(parts.iter().fold(0, |h, p| hash_bytes(h, p)));
    }

    /// Counts an entry with the hash `hash`, made with [`hash_bytes`] and
    /// [`hash_number`].
    pub fn add_hash(&mut self, hash: u64) {
        self.entries += 1;
        self.sum = self.sum.wrapping_add(hash);
    }

    /// Counts the entries of `other` too.
    pub fn merge(&mut self, other: Self) {
        self.entries += other.entries;
        self.sum = self.sum.wrapping_add(other.sum);
    }

    /// How many entries were counted.
    pub fn entries(&self) -> u64 {
        self.entries
    }
}

/// A document whose entries in an index are not those it should have, or a
/// record that says nothing readable.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Difference {
    /// The index: the ID of a range or full-text index, 0 for the path and
    /// value indexes, of which a database has one.
    pub index: u64,
    /// The document; `None` when a damaged record does not say.
    pub doc: Option<u64>,
    /// How many entries the document should have.
    pub expected: u64,
    /// How many it has.
    pub stored: u64,
    /// What is wrong with a record, when one is damaged.
    pub damage: Option<String>,
}

/// The entries the documents should have and those stored, tallied for
/// each document of each index of one kind.
#[derive(Debug, Default)]
pub struct Compared {
    docs: HashMap<(u64, u64), (Tally, Tally)>,
    /// The first damaged record of each document, or of none.
    damaged: HashMap<(u64, Option<u64>), String>,
    stored: u64,
}

impl Compared {
    /// Document `doc` should have the entries counted in `tally` in
    /// `index`.
    pub fn expect(&mut self, index: u64, doc: u64, tally: Tally) {
        if tally.entries > 0 {
            self.docs.entry((index, doc)).or_default().0.merge(tally);
        }
    }

    /// Document `doc` has the entries counted in `tally` in `index`.
    pub fn found(&mut self, index: u64, doc: u64, tally: Tally) {
        if tally.entries > 0 {
            self.stored += tally.entries;
            self.docs.entry((index, doc)).or_default().1.merge(tally);
        }
    }

    /// A record of `index` is damaged: `what` says how.
    pub fn damage(&mut self, index: u64, doc: Option<u64>, what: String) {
        self.damaged.entry((index, doc)).or_insert(what);
    }

    /// How many stored entries were read.
    pub fn stored(&self) -> u64 {
        self.stored
    }

    /// Where the entries differ, by index and document.
    pub fn differences(mut self) -> Vec<Difference> {
        let mut out: Vec<Difference> = Vec::new();
        for ((index, doc), (expected, stored)) in self.docs {
            let damage = self.damaged.remove(&(index, Some(doc)));
            if expected != stored || damage.is_some() {
                out.push(Difference {
                    index,
                    doc: Some(doc),
                    expected: expected.entries,
                    stored: stored.entries,
                    damage,
                });
            }
        }
        out.extend(
            self.damaged
                .into_iter()
                .map(|((index, doc), what)| Difference {
                    index,
                    doc,
                    expected: 0,
                    stored: 0,
                    damage: Some(what),
                }),
        );
        out.sort();
        out
    }
}

/// Remembers the last node read of a list that may go on in the next
/// record, to see that nodes come in document order: lookups merge the
/// lists they read and need them sorted.
#[derive(Debug, Default)]
pub struct Ordered {
    list: Vec<u8>,
    last: Vec<u8>,
}

impl Ordered {
    /// Whether the node labeled `label` comes after the last one of the
    /// list `list` (a key without its label).
    pub fn goes_on(&mut self, list: &[u8], label: &[u8]) -> bool {
        let same = self.list == list;
        let ok = !same || self.last.as_slice() < label;
        if !same {
            self.list.clear();
            self.list.extend_from_slice(list);
        }
        self.last.clear();
        self.last.extend_from_slice(label);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally(entries: &[(&[u8], &[u8])]) -> Tally {
        let mut t = Tally::default();
        for (a, b) in entries {
            t.add(&[a, b]);
        }
        t
    }

    #[test]
    fn a_tally_sees_what_changed_and_not_the_order() {
        let t = tally(&[(b"x", b"1"), (b"y", b"2")]);
        assert_eq!(t, tally(&[(b"y", b"2"), (b"x", b"1")]));
        // Two entries that swap a part, which a plain sum of weak hashes
        // often misses.
        assert_ne!(t, tally(&[(b"x", b"2"), (b"y", b"1")]));
        assert_ne!(t, tally(&[(b"x", b"1")]));
        assert_ne!(t, tally(&[(b"x", b"1"), (b"y", b"2"), (b"y", b"2")]));
        // Where one part ends matters.
        assert_ne!(tally(&[(b"ab", b"c")]), tally(&[(b"a", b"bc")]));
        assert_ne!(tally(&[(b"a", b"")]), tally(&[(b"a\0", b"")]));
    }

    #[test]
    fn differences_name_the_document() {
        let mut c = Compared::default();
        c.expect(0, 1, tally(&[(b"a", b"b")]));
        c.found(0, 1, tally(&[(b"a", b"b")]));
        c.expect(0, 2, tally(&[(b"a", b"b")]));
        c.found(0, 3, tally(&[(b"a", b"b")]));
        c.expect(0, 4, tally(&[(b"a", b"b")]));
        c.found(0, 4, tally(&[(b"a", b"c")]));
        c.damage(7, None, "bad".into());
        assert_eq!(c.stored(), 3);
        let d: Vec<_> = c
            .differences()
            .into_iter()
            .map(|d| (d.index, d.doc, d.expected, d.stored))
            .collect();
        assert_eq!(
            d,
            [
                (0, Some(2), 1, 0),
                (0, Some(3), 0, 1),
                (0, Some(4), 1, 1),
                (7, None, 0, 0)
            ]
        );
    }

    #[test]
    fn a_list_out_of_order_is_seen() {
        let mut o = Ordered::default();
        assert!(o.goes_on(b"l", b"1"));
        assert!(o.goes_on(b"l", b"2"));
        assert!(o.goes_on(b"m", b"1"));
        assert!(!o.goes_on(b"m", b"1"));
        assert!(!o.goes_on(b"m", b"0"));
    }
}
