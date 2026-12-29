//! Checking that a full-text index holds exactly the words of its
//! documents (work package U-09, decision `index-check`; see
//! [`urdr_index::check`]).
//!
//! What is compared is each word at each position of each unit, not how
//! records are cut or whether a document's postings are its own or were
//! packed into shared records. The number a unit has depends on the edits
//! its document went through, so a document's words are counted with the
//! numbers its stored units have.

use urdr_index::Result;
use urdr_index::check::{Compared, Records, Tally, hash_bytes, hash_number};

use crate::build::DocWords;
use crate::edit::numbers_of;
use crate::index::{corrupt, decode_own, index_of, read_doc, read_unit_row, split_term, unit_key};
use crate::{number, shared};

// What an entry says, before its parts.
const WORD: u64 = 1;
const UNIT: u64 = 2;
const STATS: u64 = 3;

/// The least a record holds, in bytes, when the next one goes on with the
/// same words: a record is closed when a piece of at most 64 positions
/// does not fit any more.
const FULL_RECORD: usize = 200;

/// The words of one term in one document, tallied: units come in order,
/// and so do positions in each. A position given twice in a row counts
/// once, as an index build counts it: two lemmas of a word may be the
/// same.
#[derive(Debug, Default)]
struct Words {
    term: u64,
    last: Option<(u64, u32)>,
    /// Whether the next position must come after `last`, not repeat it:
    /// it is in another record, though the last one was not full, so that
    /// record is there twice.
    apart: bool,
}

impl Words {
    fn new(term: &[u8]) -> Self {
        Self {
            term: hash_bytes(WORD, term),
            last: None,
            apart: false,
        }
    }

    /// Adds one piece; `false` when it does not come after the last one.
    fn add(&mut self, unit: u64, words: u32, positions: &[u32], tally: &mut Tally) -> bool {
        let head = hash_number(hash_number(self.term, unit), u64::from(words));
        for &p in positions {
            match self.last {
                Some(last) if last == (unit, p) && !self.apart => continue,
                Some(last) if last == (unit, p) => return false,
                Some(last) if last > (unit, p) => return false,
                _ => {}
            }
            self.last = Some((unit, p));
            self.apart = false;
            tally.add_hash(hash_number(head, u64::from(p)));
        }
        true
    }
}

/// The units of one document, tallied from its records in order.
#[derive(Debug, Default)]
struct Units {
    /// The last one's label and number.
    last: Option<(Vec<u8>, u64)>,
}

impl Units {
    fn add(&mut self, record: &[u8], tally: &mut Tally) -> Result<()> {
        let (mut label, mut number) = (Vec::new(), 0);
        let mut at = 0;
        while at < record.len() {
            let words = read_unit_row(record, &mut at, &mut label, &mut number)?;
            if let Some((l, n)) = &self.last
                && (*l >= label || *n >= number)
            {
                return Err(corrupt("full-text units are out of order"));
            }
            self.last = Some((label.clone(), number));
            tally.add_hash(hash_bytes(hash_number(UNIT, u64::from(words)), &label));
        }
        Ok(())
    }
}

impl DocWords {
    /// The ID of the index the words are for.
    pub fn index(&self) -> u64 {
        self.index
    }

    /// The document's entries in the index counted for a check
    /// ([`urdr_index::check`]), its units with the numbers they have in
    /// `stored`, the document's units records
    /// ([`units_of`](crate::FullTextIndex::units_of)).
    ///
    /// # Errors
    /// None in practice: the words were just read.
    pub fn tally(&self, stored: &Records) -> Result<Tally> {
        let mut t = Tally::default();
        // Damaged records, or ones of other units, do not match in any
        // case; the check says so when it comes to them.
        let numbers = numbers_of(stored).unwrap_or_default();
        self.each_term(|term, postings| {
            let mut words = Words::new(term.as_bytes());
            for (_, unit, count, positions) in postings {
                let place = number::place(unit);
                let unit = numbers.get(place).copied().unwrap_or(unit);
                if !words.add(unit, count, &positions, &mut t) {
                    return Err(corrupt("words are out of order"));
                }
            }
            Ok(())
        })?;
        let mut units = Units::default();
        for (_, v) in &self.records.units {
            units.add(v, &mut t)?;
        }
        t.add_hash(hash_bytes(STATS, &self.records.stats));
        Ok(t)
    }
}

/// Which tree of a full-text index records were read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullTextTree {
    /// The documents' own postings.
    Own,
    /// The postings many documents share.
    Shared,
    /// Units: their labels and lengths.
    Units,
    /// Each document's numbers of units and words.
    Stats,
}

impl FullTextTree {
    /// Every tree, in the order a check reads them.
    pub const ALL: [Self; 4] = [Self::Own, Self::Shared, Self::Units, Self::Stats];
}

/// Tallies the stored records of the full-text indexes
/// ([`crate::FullTextIndex::stored`]) for a check
/// ([`urdr_index::check`]): every record of each tree once, in key order.
#[derive(Debug, Default)]
pub struct StoredWords {
    /// The term's key and the document the last record of the own
    /// postings was of.
    own: (Vec<u8>, Words),
    /// The term's key, document and words the last shared record ended
    /// with.
    shared: (Vec<u8>, u64, Words),
    units: (Vec<u8>, Units),
}

impl StoredWords {
    /// Tallies the next records of `tree`.
    pub fn take(&mut self, tree: FullTextTree, records: &Records, into: &mut Compared) {
        for (k, v) in records {
            match tree {
                FullTextTree::Own => self.own(k, v, into),
                FullTextTree::Shared => self.shared(k, v, into),
                FullTextTree::Units => self.units(k, v, into),
                FullTextTree::Stats => match unit_key(k) {
                    Some((index, doc)) => {
                        let mut t = Tally::default();
                        t.add_hash(hash_bytes(STATS, v));
                        into.found(index, doc, t);
                    }
                    None => into.damage(0, None, "short full-text statistics key".into()),
                },
            }
        }
    }

    fn own(&mut self, k: &[u8], v: &[u8], into: &mut Compared) {
        let (index, term, doc, head) = match own_key(k) {
            Ok(parts) => parts,
            Err(e) => {
                into.damage(index_of(k), None, e.to_string());
                return;
            }
        };
        if self.own.0 != k[..head] {
            self.own = (k[..head].to_vec(), Words::new(&term));
        }
        let words = &mut self.own.1;
        let mut t = Tally::default();
        let mut sorted = true;
        let read = decode_own(
            v,
            &mut Vec::new(),
            |_| true,
            |unit, count, ps| {
                sorted &= words.add(unit, count, ps, &mut t);
            },
        );
        match read {
            Ok(()) if sorted => {
                words.apart = v.len() < FULL_RECORD;
                into.found(index, doc, t);
            }
            Ok(()) => into.damage(index, Some(doc), "words are out of order".into()),
            Err(e) => into.damage(index, Some(doc), e.to_string()),
        }
    }

    fn shared(&mut self, k: &[u8], v: &[u8], into: &mut Compared) {
        let index = index_of(k);
        let split = read_doc(k).and_then(|(_, rest)| {
            let (term, last) = split_term(rest)?;
            Ok((term, k.len() - last.len()))
        });
        let (term, head) = match split {
            Ok(s) => s,
            Err(e) => {
                into.damage(index, None, e.to_string());
                return;
            }
        };
        if self.shared.0 != k[..head] {
            self.shared = (k[..head].to_vec(), 0, Words::new(&term));
        }
        let (_, last_doc, words) = &mut self.shared;
        let mut unsorted = None;
        let read = shared::decode_each(v, |doc, unit, count, ps| {
            if doc != *last_doc {
                if doc < *last_doc {
                    unsorted = Some(doc);
                }
                *last_doc = doc;
                *words = Words::new(&term);
            }
            let mut t = Tally::default();
            if !words.add(unit, count, ps, &mut t) {
                unsorted = Some(doc);
            }
            into.found(index, doc, t);
        });
        words.apart = v.len() < FULL_RECORD;
        if let Err(e) = read {
            into.damage(index, None, e.to_string());
        }
        if let Some(doc) = unsorted {
            into.damage(index, Some(doc), "words are out of order".into());
        }
    }

    fn units(&mut self, k: &[u8], v: &[u8], into: &mut Compared) {
        let Some((index, doc)) = unit_key(k) else {
            into.damage(0, None, "short full-text units key".into());
            return;
        };
        if self.units.0 != k[..16] {
            self.units = (k[..16].to_vec(), Units::default());
        }
        let mut t = Tally::default();
        match self.units.1.add(v, &mut t) {
            Ok(()) => into.found(index, doc, t),
            Err(e) => into.damage(index, Some(doc), e.to_string()),
        }
    }
}

/// The index, term and document of an own postings record's key, and how
/// long they are in it.
fn own_key(k: &[u8]) -> Result<(u64, Vec<u8>, u64, usize)> {
    let (index, rest) = read_doc(k)?;
    let (term, rest) = split_term(rest)?;
    let (doc, rest) = read_doc(rest)?;
    Ok((index, term, doc, k.len() - rest.len()))
}
