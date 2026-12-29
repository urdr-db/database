//! Changing the entries of single units of a document (work package U-11,
//! decision `unit-numbers`).
//!
//! An edit that keeps a document's other units as they are changes only
//! the postings of the words its own units had or have, the records that
//! list those units, and the document's totals. Records it touches are
//! read, changed and written again: one that grows past its size is cut
//! in pieces of even size, and one that shrinks to little takes in the one
//! after it. Where the records of an edited document are cut therefore
//! depends on its edits, and they are found by the start of their keys.
//!
//! The postings of a term in a document are either all in records of its
//! own or all in shared ones, and an edit keeps them where they are.

use std::collections::{BTreeMap, HashMap};

use urdr_index::{DocEdit, PathIndex, Result};
use urdr_io::Fs;
use urdr_nodestore::OrdPath;
use urdr_txn::{Snapshot, Txn, VTree, prefix_end};

use crate::index::{
    DocTerms, FullTextHandle, FullTextIndex, PIECE_POSITIONS, PostPacker, RECORD_BYTES, UnitRows,
    corrupt, decode_own, doc_key, piece_body, put_doc, read_unit_row, read_words, term_key,
};
use crate::number;
use crate::shared::{self, Posting};

/// A record is written in one piece up to this many bytes: a little more
/// than [`RECORD_BYTES`], so that a record closed when it got full is not
/// cut at the first unit added to it.
const RECORD_MAX: usize = RECORD_BYTES + RECORD_BYTES / 8;

/// A record of fewer bytes takes in the one after it.
const RECORD_MIN: usize = RECORD_BYTES / 4;

/// A stored record: key and value.
type Record = (Vec<u8>, Vec<u8>);

/// One unit's words for a term: the unit's number of words and the term's
/// positions; `None` when it has none.
type Entry = Option<(u32, Vec<u32>)>;

/// The start of a term's keys, and its new entries by unit.
type TermChange = (Vec<u8>, Vec<(u64, Entry)>);

/// The records `encode` makes with at most the size given: one, or
/// several of about the same size.
fn even(encode: impl Fn(usize) -> Vec<Record>) -> Vec<Record> {
    let one = encode(RECORD_MAX);
    if one.len() <= 1 {
        return one;
    }
    let bytes = bytes_of(&one);
    encode(bytes / bytes.div_ceil(RECORD_BYTES) + RECORD_BYTES / 10)
}

fn bytes_of(records: &[Record]) -> usize {
    records.iter().map(|(_, v)| v.len()).sum()
}

/// Puts `new` in the place of `old` in `tree`.
async fn replace<F: Fs + Clone>(
    tree: &VTree,
    txn: &Txn<F>,
    old: &[Record],
    new: &[Record],
) -> Result<()> {
    for (k, _) in old {
        if !new.iter().any(|(n, _)| n == k) {
            tree.delete(txn, k).await?;
        }
    }
    for e in new {
        if !old.contains(e) {
            tree.put(txn, &e.0, &e.1).await?;
        }
    }
    Ok(())
}

/// The first record of `tree` after `key` and before `end`.
async fn after<F: Fs + Clone>(
    ft: &FullTextIndex<F>,
    tree: &VTree,
    snapshot: &Snapshot,
    key: &[u8],
    end: Option<&[u8]>,
) -> Result<Option<Record>> {
    // The shortest key after `key`.
    let mut from = key.to_vec();
    from.push(0);
    let mut found = tree.range_limit(&ft.db, snapshot, &from, end, 1).await?;
    Ok(found.pop())
}

// ---------------------------------------------------------------------------
// Units.

/// A unit as its document's units records list it.
#[derive(Debug, Clone)]
struct Row {
    label: Vec<u8>,
    /// 0 for a new unit until it gets one.
    number: u64,
    words: u32,
}

/// The units of a units record.
fn rows_of(v: &[u8], out: &mut Vec<Row>) -> Result<()> {
    let (mut label, mut number) = (Vec::new(), 0);
    let mut at = 0;
    while at < v.len() {
        let words = read_unit_row(v, &mut at, &mut label, &mut number)?;
        out.push(Row {
            label: label.clone(),
            number,
            words,
        });
    }
    Ok(())
}

/// The numbers of a document's units, in document order, from its units
/// records.
pub(crate) fn numbers_of(records: &[Record]) -> Result<Vec<u64>> {
    let mut rows = Vec::new();
    for (_, v) in records {
        rows_of(v, &mut rows)?;
    }
    Ok(rows.into_iter().map(|r| r.number).collect())
}

/// Units records next to each other that an edit changes, with the units
/// they will hold.
struct Run {
    old: Vec<Record>,
    /// Whether the document's first record is among them.
    first: bool,
    rows: Vec<Row>,
}

/// What an edit does to the units of a document in one index: those it
/// may change, before and after, with their numbers.
struct Plan {
    old: Vec<OrdPath>,
    new: Vec<OrdPath>,
    old_numbers: Vec<u64>,
    new_numbers: Vec<u64>,
    runs: Vec<Run>,
}

/// Gives numbers to the units of `rows` that have none, between those of
/// the units around them, `after` and `before` at the ends. Whether there
/// was room.
fn give_numbers(rows: &mut [Row], after: u64, before: Option<u64>) -> bool {
    let mut at = 0;
    let mut last = after;
    while at < rows.len() {
        if rows[at].number != 0 {
            last = rows[at].number;
            at += 1;
            continue;
        }
        let n = rows[at..].iter().take_while(|r| r.number == 0).count();
        let next = rows.get(at + n).map(|r| r.number).or(before);
        let Some(numbers) = number::assign(last, next, n) else {
            return false;
        };
        for (row, number) in rows[at..].iter_mut().zip(numbers) {
            row.number = number;
        }
        at += n;
    }
    true
}

impl<F: Fs + Clone> FullTextIndex<F> {
    /// Works out the units `edit` may change and the numbers of the new
    /// ones. `None` when the document's entries must be made again as a
    /// whole: there is no number left between two units, or the entries
    /// do not list the units the document has.
    async fn plan(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        paths: &PathIndex<F>,
        edit: &DocEdit,
    ) -> Result<Option<Plan>> {
        let doc = edit.new_version().doc_id();
        let head = doc_key(index.id(), doc);
        if self.stats.get(&self.db, snapshot, &head).await?.is_none() {
            return Ok(None);
        }
        let (old, new) = edit.matching(paths, &index.def().units).await?;
        // Which units were there before, and which are after.
        let mut changes: BTreeMap<&[u8], (bool, bool)> = BTreeMap::new();
        for l in &old {
            changes.entry(l.as_bytes()).or_default().0 = true;
        }
        for l in &new {
            changes.entry(l.as_bytes()).or_default().1 = true;
        }
        let end = prefix_end(&head);
        let end = end.as_deref();
        let mut runs = Vec::new();
        let mut before: HashMap<Vec<u8>, u64> = HashMap::new();
        let mut changes = changes.into_iter().peekable();
        while let Some(&(label, _)) = changes.peek() {
            // The record the unit is or belongs in: the last that starts
            // at or before it. The first one's key says no label.
            let mut upto = head.to_vec();
            upto.extend_from_slice(label);
            upto.push(0);
            let found = self.units.before(&self.db, snapshot, &head, &upto).await?;
            let mut run = Run {
                old: Vec::new(),
                first: found.as_ref().is_none_or(|(k, _)| k.len() == head.len()),
                rows: Vec::new(),
            };
            let mut old_rows = Vec::new();
            let mut next = None;
            if let Some((k, v)) = found {
                rows_of(&v, &mut old_rows)?;
                next = after(self, &self.units, snapshot, &k, end).await?;
                run.old.push((k, v));
            }
            // New units come after this one: the unit before the first
            // of the run, or no more than that one itself.
            let low = match old_rows.first() {
                Some(r) if !run.first => r.number,
                _ => 0,
            };
            loop {
                // The changes before the next record belong here.
                let limit = next.as_ref().and_then(|(k, _)| k.get(head.len()..));
                let mut here = std::iter::from_fn(|| {
                    changes.next_if(|(l, _)| limit.is_none_or(|end| *l < end))
                })
                .peekable();
                let new_row = |label: &[u8]| Row {
                    label: label.to_vec(),
                    number: 0,
                    words: 0,
                };
                for row in old_rows.drain(..) {
                    while let Some((l, (was, _))) = here.next_if(|(l, _)| *l < &row.label[..]) {
                        if was {
                            return Ok(None);
                        }
                        run.rows.push(new_row(l));
                    }
                    if let Some((_, (was, is))) = here.next_if(|(l, _)| *l == &row.label[..]) {
                        if !was {
                            return Ok(None);
                        }
                        before.insert(row.label.clone(), row.number);
                        if !is {
                            continue;
                        }
                    }
                    run.rows.push(row);
                }
                for (l, (was, _)) in here {
                    if was {
                        return Ok(None);
                    }
                    run.rows.push(new_row(l));
                }
                // About what they take: labels share most of their bytes.
                let enough = run.rows.len() * 5 >= RECORD_MIN;
                if enough || (run.rows.is_empty() && !run.first) {
                    break;
                }
                let Some((k, v)) = next.take() else { break };
                rows_of(&v, &mut old_rows)?;
                next = after(self, &self.units, snapshot, &k, end).await?;
                run.old.push((k, v));
            }
            let high = match &next {
                Some((_, v)) => {
                    let (mut label, mut number) = (Vec::new(), 0);
                    read_unit_row(v, &mut 0, &mut label, &mut number)?;
                    Some(number)
                }
                None => None,
            };
            if !give_numbers(&mut run.rows, low, high) {
                return Ok(None);
            }
            runs.push(run);
        }
        drop(changes);
        let mut numbers: HashMap<&[u8], u64> = HashMap::new();
        for row in runs.iter().flat_map(|r| &r.rows) {
            numbers.insert(&row.label, row.number);
        }
        let known = |n: Option<u64>| n.ok_or_else(|| corrupt("a unit got no number"));
        let old_numbers = old
            .iter()
            .map(|l| known(before.get(l.as_bytes()).copied()))
            .collect::<Result<_>>()?;
        let new_numbers = new
            .iter()
            .map(|l| known(numbers.get(l.as_bytes()).copied()))
            .collect::<Result<_>>()?;
        Ok(Some(Plan {
            old,
            new,
            old_numbers,
            new_numbers,
            runs,
        }))
    }

    /// Whether [`edit`](Self::edit) can follow `edit`: if not, the
    /// document's entries must be removed and added again. Tells before
    /// anything is written, also for an edit read in parts.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn can_edit(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        paths: &PathIndex<F>,
        edit: &DocEdit,
    ) -> Result<bool> {
        Ok(self.plan(snapshot, index, paths, edit).await?.is_some())
    }

    /// Changes the entries of a document in `index` to those of its new
    /// version, in `txn`: only those of the units `edit` may change. The
    /// edit must hold those units and all of their content, in both
    /// versions. Returns `false`, having written nothing, when the
    /// document's entries must be removed and added again instead.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn edit(
        &self,
        txn: &Txn<F>,
        index: &FullTextHandle,
        paths: &PathIndex<F>,
        edit: &DocEdit,
    ) -> Result<bool> {
        let Some(mut plan) = self.plan(txn.snapshot(), index, paths, edit).await? else {
            return Ok(false);
        };
        let doc = edit.new_version().doc_id();
        // The words of each unit before and after, by term and unit.
        let mut terms: HashMap<String, BTreeMap<u64, [Entry; 2]>, foldhash::fast::RandomState> =
            HashMap::default();
        let mut totals = [0u64; 2];
        let mut words_now = Vec::new();
        let versions = [
            (edit.old(), &plan.old, &plan.old_numbers),
            (edit.new_version(), &plan.new, &plan.new_numbers),
        ];
        for (side, (version, labels, numbers)) in versions.into_iter().enumerate() {
            let mut read = DocTerms::default();
            read_words(index, version, labels, &mut read, |_, words| {
                totals[side] += words as u64;
            })?;
            for (term, units) in read.terms {
                let entry = terms.entry(term).or_default();
                for (i, positions) in units {
                    let words = read.words.get(i).copied().unwrap_or(0);
                    entry.entry(numbers[i]).or_default()[side] = Some((words, positions));
                }
            }
            words_now = read.words;
        }
        let mut changes: Vec<TermChange> = Vec::with_capacity(terms.len());
        for (term, units) in terms {
            let units = units.into_iter();
            let changed: Vec<(u64, Entry)> = units
                .filter(|(_, [was, is])| was != is)
                .map(|(unit, [_, is])| (unit, is))
                .collect();
            if !changed.is_empty() {
                changes.push((term_key(index.id(), &term), changed));
            }
        }
        changes.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let keys: Vec<Vec<u8>> = changes
            .iter()
            .map(|(term, units)| unit_key(term, doc, units[0].0))
            .collect();
        let keys: Vec<&[u8]> = keys.iter().map(Vec::as_slice).collect();
        self.post.prefetch(txn.database(), &keys).await?;
        for (term, units) in &changes {
            self.edit_term(txn, term, doc, units).await?;
        }

        let words: HashMap<&[u8], u32> = plan
            .new
            .iter()
            .zip(&words_now)
            .map(|(l, words)| (l.as_bytes(), *words))
            .collect();
        let head = doc_key(index.id(), doc);
        for run in &mut plan.runs {
            for row in &mut run.rows {
                if let Some(n) = words.get(&row.label[..]) {
                    row.words = *n;
                }
            }
            let new = even(|size| {
                let mut out = UnitRows::new(head.to_vec(), run.first, size);
                for row in &run.rows {
                    out.add(&row.label, row.number, row.words);
                }
                out.out
            });
            replace(&self.units, txn, &run.old, &new).await?;
        }
        self.edit_stats(txn, &head, [plan.old.len(), plan.new.len()], totals)
            .await?;
        Ok(true)
    }

    /// Changes a document's totals by those of its changed units, before
    /// and after.
    async fn edit_stats(
        &self,
        txn: &Txn<F>,
        head: &[u8],
        units: [usize; 2],
        words: [u64; 2],
    ) -> Result<()> {
        if units[0] == units[1] && words[0] == words[1] {
            return Ok(());
        }
        let bad = || corrupt("bad full-text statistics");
        let old = self.stats.get(&self.db, txn.snapshot(), head).await?;
        let old = <[u8; 12]>::try_from(old.ok_or_else(bad)?).map_err(|_| bad())?;
        let [a, b, c, d, total @ ..] = old;
        let count = u64::from(u32::from_le_bytes([a, b, c, d]));
        let change = |n: u64, by: [u64; 2]| n.checked_sub(by[0])?.checked_add(by[1]);
        let count = change(count, units.map(|n| n as u64)).ok_or_else(bad)?;
        let total = change(u64::from_le_bytes(total), words).ok_or_else(bad)?;
        let mut new = (count as u32).to_le_bytes().to_vec();
        new.extend_from_slice(&total.to_le_bytes());
        self.stats.put(txn, head, &new).await?;
        Ok(())
    }

    /// Makes `changes` to the postings of one term in document `doc`, by
    /// unit. `term` is the start of the term's keys.
    async fn edit_term(
        &self,
        txn: &Txn<F>,
        term: &[u8],
        doc: u64,
        changes: &[(u64, Entry)],
    ) -> Result<()> {
        let mut head = term.to_vec();
        put_doc(&mut head, doc);
        let own = Own {
            head: head.clone(),
            doc,
        };
        // A document's first record of a term has the shortest key.
        if self
            .post
            .get(&self.db, txn.snapshot(), &head)
            .await?
            .is_some()
        {
            return self.edit_postings(txn, &self.post, &own, changes).await;
        }
        let end = prefix_end(term);
        let at = self
            .shared
            .range_limit(&self.db, txn.snapshot(), &head, end.as_deref(), 1)
            .await?;
        let mut packed = false;
        for (_, v) in &at {
            shared::decode_some(
                v,
                |d, _| {
                    packed |= d == doc;
                    false
                },
                |_, _, _, _| (),
            )?;
        }
        if packed {
            let shared = Shared {
                term: term.to_vec(),
                doc,
            };
            return self
                .edit_postings(txn, &self.shared, &shared, changes)
                .await;
        }
        self.edit_postings(txn, &self.post, &own, changes).await
    }

    /// Makes `changes` to document `doc`'s postings of one term, which
    /// are in `tree` as `kind` files them.
    async fn edit_postings(
        &self,
        txn: &Txn<F>,
        tree: &VTree,
        kind: &impl Filing,
        changes: &[(u64, Entry)],
    ) -> Result<()> {
        let (db, snapshot) = (&self.db, txn.snapshot());
        let start = kind.start();
        let end = prefix_end(start);
        let end = end.as_deref();
        let mut changes = changes.iter().peekable();
        while let Some(&(unit, _)) = changes.peek() {
            let place = (kind.doc(), *unit);
            let at = kind.key(*unit);
            let found = if kind.keys_are_last() {
                let mut found = tree.range_limit(db, snapshot, &at, end, 1).await?;
                match (found.pop(), end) {
                    // After every record: it goes in the last one.
                    (None, Some(end)) => tree.before(db, snapshot, start, end).await?,
                    (found, _) => found,
                }
            } else {
                tree.before(db, snapshot, start, &at).await?
            };
            let first = found.as_ref().is_none_or(|(k, _)| k.len() == start.len());
            let mut old: Vec<Record> = Vec::new();
            let mut postings: Vec<Posting> = Vec::new();
            let mut next = found;
            // Where the next record begins, once it is read.
            let mut limit = Some((0, 0));
            // The record found and those that go on with the unit.
            while let Some((k, v)) = next.take_if(|_| limit.is_some_and(|l| l <= place)) {
                kind.decode(&v, &mut postings)?;
                next = after(self, tree, snapshot, &k, end).await?;
                old.push((k, v));
                limit = next.as_ref().map(|(_, v)| kind.first(v)).transpose()?;
            }
            if next.is_none() {
                limit = None;
            }
            let new = loop {
                while let Some((unit, entry)) =
                    changes.next_if(|(u, _)| limit.is_none_or(|l| (place.0, *u) < l))
                {
                    change(&mut postings, (place.0, *unit), entry);
                }
                let new = even(|size| kind.encode(&postings, first, size));
                // The first record's key is the shortest, so while there
                // are others there is a first one.
                let enough = if postings.is_empty() {
                    kind.keys_are_last() || !first
                } else {
                    bytes_of(&new) >= RECORD_MIN
                };
                if enough {
                    break new;
                }
                let Some((k, v)) = next.take() else {
                    break new;
                };
                kind.decode(&v, &mut postings)?;
                next = after(self, tree, snapshot, &k, end).await?;
                old.push((k, v));
                limit = next.as_ref().map(|(_, v)| kind.first(v)).transpose()?;
            };
            replace(tree, txn, &old, &new).await?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Postings.

/// The key an own postings record of `doc` starting with `unit` would
/// begin with, `term` being the start of the term's keys.
fn unit_key(term: &[u8], doc: u64, unit: u64) -> Vec<u8> {
    let mut k = term.to_vec();
    put_doc(&mut k, doc);
    number::put_key(&mut k, unit);
    k
}

/// Makes the words of one unit those of `entry`.
fn change(postings: &mut Vec<Posting>, unit: (u64, u64), entry: &Entry) {
    let at = postings.partition_point(|p| (p.0, p.1) < unit);
    let there = postings.get(at).is_some_and(|p| (p.0, p.1) == unit);
    match entry {
        Some((words, positions)) => {
            let new = (unit.0, unit.1, *words, positions.clone());
            if there {
                postings[at] = new;
            } else {
                postings.insert(at, new);
            }
        }
        None if there => {
            postings.remove(at);
        }
        None => {}
    }
}

/// Adds the next piece read, to the last unit when it goes on with it.
fn push(postings: &mut Vec<Posting>, unit: (u64, u64), words: u32, positions: &[u32]) {
    match postings.last_mut() {
        Some(p) if (p.0, p.1) == unit => p.3.extend_from_slice(positions),
        _ => postings.push((unit.0, unit.1, words, positions.to_vec())),
    }
}

/// How a term's postings are filed in records.
trait Filing {
    /// The document whose postings change.
    fn doc(&self) -> u64;

    /// What the keys of the records start with.
    fn start(&self) -> &[u8];

    /// Whether a key says the last posting of its record; else it says
    /// the first.
    fn keys_are_last(&self) -> bool;

    /// The least key a record could have that begins or ends with the
    /// document's unit `unit`.
    fn key(&self, unit: u64) -> Vec<u8>;

    /// The document and unit a record begins with.
    fn first(&self, v: &[u8]) -> Result<(u64, u64)>;

    fn decode(&self, v: &[u8], to: &mut Vec<Posting>) -> Result<()>;

    /// The records of `postings`, of at most `size` bytes. `first`:
    /// whether they come before all others.
    fn encode(&self, postings: &[Posting], first: bool, size: usize) -> Vec<Record>;
}

/// Records of one document (`ft.post`).
struct Own {
    head: Vec<u8>,
    doc: u64,
}

impl Filing for Own {
    fn doc(&self) -> u64 {
        self.doc
    }

    fn start(&self) -> &[u8] {
        &self.head
    }

    fn keys_are_last(&self) -> bool {
        false
    }

    fn key(&self, unit: u64) -> Vec<u8> {
        let mut k = self.head.clone();
        number::put_key(&mut k, unit);
        k
    }

    fn first(&self, v: &[u8]) -> Result<(u64, u64)> {
        Ok((self.doc, number::read(v, &mut 0, 0)?))
    }

    fn decode(&self, v: &[u8], to: &mut Vec<Posting>) -> Result<()> {
        decode_own(
            v,
            &mut Vec::new(),
            |_| true,
            |unit, words, ps| push(to, (self.doc, unit), words, ps),
        )
    }

    fn encode(&self, postings: &[Posting], first: bool, size: usize) -> Vec<Record> {
        let mut out = Vec::new();
        let mut packer = PostPacker::with(self.head.clone(), first, size);
        for (_, unit, words, positions) in postings {
            for piece in positions.chunks(PIECE_POSITIONS) {
                out.extend(packer.piece(*unit, piece[0], &piece_body(*words, piece)));
            }
        }
        out.extend(packer.finish());
        out
    }
}

/// Records many documents share (`ft.shared`).
struct Shared {
    term: Vec<u8>,
    doc: u64,
}

impl Filing for Shared {
    fn doc(&self) -> u64 {
        self.doc
    }

    fn start(&self) -> &[u8] {
        &self.term
    }

    fn keys_are_last(&self) -> bool {
        true
    }

    fn key(&self, unit: u64) -> Vec<u8> {
        unit_key(&self.term, self.doc, unit)
    }

    fn first(&self, v: &[u8]) -> Result<(u64, u64)> {
        shared::first(v)
    }

    fn decode(&self, v: &[u8], to: &mut Vec<Posting>) -> Result<()> {
        shared::decode_each(v, |doc, unit, words, ps| push(to, (doc, unit), words, ps))
    }

    fn encode(&self, postings: &[Posting], _: bool, size: usize) -> Vec<Record> {
        shared::encode_in(&self.term, postings, size)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;
    use std::sync::Arc;

    use urdr_bufmgr::BufferConfig;
    use urdr_nodestore::{NodeStore, StoredDocument};
    use urdr_sim::{Sim, SimFs, SimHandle};
    use urdr_txn::{Database, DbConfig};
    use urdr_wal::WalConfig;
    use urdr_xdm::TreeSource;
    use urdr_xml_parse::{Event, QName, StartElement};

    use super::*;
    use crate::{FtQuery, FullTextDef, FullTextTree};

    /// A unit of the document edited: its label once stored, those of its
    /// other nodes, and its words.
    #[derive(Clone, Default)]
    struct Unit {
        label: Option<OrdPath>,
        text: Option<OrdPath>,
        words: String,
    }

    fn start(name: &str) -> Event {
        Event::StartElement(StartElement {
            name: QName {
                prefix: None,
                local: name.into(),
                uri: None,
            },
            attributes: Vec::new(),
            namespaces: Vec::new(),
            empty: false,
        })
    }

    fn end(name: &str) -> Event {
        Event::EndElement(QName {
            prefix: None,
            local: name.into(),
            uri: None,
        })
    }

    struct Test {
        db: Database<SimFs>,
        nodes: NodeStore<SimFs>,
        paths: PathIndex<SimFs>,
        ft: FullTextIndex<SimFs>,
        /// The index edited, and one made anew after every edit.
        edited: FullTextHandle,
        anew: FullTextHandle,
        root: OrdPath,
        doc: Arc<StoredDocument>,
        units: Vec<Unit>,
    }

    impl Test {
        async fn new(fs: &SimFs, words: &[String]) -> Self {
            let config = DbConfig {
                buffer: BufferConfig {
                    capacity: 512,
                    max_pages: 1 << 16,
                },
                wal: WalConfig {
                    segment_size: 4 * 1024 * 1024,
                },
            };
            let db = Database::create(fs, Path::new("/db"), *b"fulltext-edits-t", config)
                .await
                .unwrap();
            let nodes = NodeStore::open(&db).await.unwrap();
            let paths = PathIndex::open(&db).await.unwrap();
            let ft = FullTextIndex::open(&db).await.unwrap();
            let handle = |id| FullTextHandle::new(id, FullTextDef::elements("e")).unwrap();
            let (edited, anew) = (handle(1), handle(2));
            let xml: String = words.iter().map(|w| format!("<e>{w}</e>")).collect();
            let t = db.begin().await.unwrap();
            // Documents on both sides, which share packed records with it.
            for id in [4, 6] {
                let other = format!("<r>{}</r>", "<e>a a pes dum</e><e>kocka</e>".repeat(9));
                let (_, doc) = nodes.store_xml_doc(&t, id, other.as_bytes()).await.unwrap();
                paths.add(&t, &doc).await.unwrap();
                ft.add(&t, &edited, &paths, &doc).await.unwrap();
                ft.add(&t, &anew, &paths, &doc).await.unwrap();
            }
            let (_, doc) = nodes
                .store_xml_doc(&t, 5, format!("<r>{xml}</r>").as_bytes())
                .await
                .unwrap();
            paths.add(&t, &doc).await.unwrap();
            ft.add(&t, &edited, &paths, &doc).await.unwrap();
            ft.add(&t, &anew, &paths, &doc).await.unwrap();
            t.commit().await.unwrap();
            let root = doc.first_child(doc.root()).unwrap();
            let mut test = Self {
                root: doc.label(root).unwrap().clone(),
                units: words
                    .iter()
                    .map(|w| Unit {
                        words: w.clone(),
                        ..Unit::default()
                    })
                    .collect(),
                db,
                nodes,
                paths,
                ft,
                edited,
                anew,
                doc: Arc::new(doc),
            };
            test.take_labels();
            test
        }

        fn take_labels(&mut self) {
            let doc = &self.doc;
            let mut at = doc.first_child(doc.find(&self.root).unwrap());
            for u in &mut self.units {
                let e = at.unwrap();
                u.label = doc.label(e).cloned();
                u.text = doc.first_child(e).and_then(|t| doc.label(t).cloned());
                at = doc.next_sibling(e);
            }
            assert!(at.is_none());
        }

        /// Stores the units as they are now, and changes both indexes.
        /// Whether the first could follow.
        async fn save(&mut self) -> bool {
            let mut events = vec![start("r")];
            let mut kept = vec![Some(self.root.clone())];
            for u in &self.units {
                events.push(start("e"));
                kept.push(u.label.clone());
                if !u.words.is_empty() {
                    events.push(Event::Text(u.words.clone()));
                    kept.push(u.text.clone());
                }
                events.push(end("e"));
            }
            events.push(end("r"));
            let t = self.db.begin().await.unwrap();
            let version = self.doc.version() + 1;
            let (_, new, changes) = self
                .nodes
                .store_version(&t, &self.doc, 5, version, &events, &kept)
                .await
                .unwrap();
            let new = Arc::new(new);
            let edit = DocEdit::new(Arc::clone(&self.doc), Arc::clone(&new), &changes.unwrap());
            self.paths.edit(&t, &edit).await.unwrap();
            let (ft, paths) = (&self.ft, &self.paths);
            let can = ft
                .can_edit(t.snapshot(), &self.edited, paths, &edit)
                .await
                .unwrap();
            let done = ft.edit(&t, &self.edited, paths, &edit).await.unwrap();
            assert_eq!(done, can);
            let whole = [Some(&self.anew), (!done).then_some(&self.edited)];
            for h in whole.into_iter().flatten() {
                ft.remove(&t, h, paths, &self.doc).await.unwrap();
                ft.add(&t, h, paths, &new).await.unwrap();
            }
            t.commit().await.unwrap();
            self.doc = new;
            self.take_labels();
            done
        }

        /// Every record of an index, by tree.
        async fn records(&self, index: u64) -> [Vec<Record>; 4] {
            let mut out = [const { Vec::new() }; 4];
            for (tree, out) in FullTextTree::ALL.into_iter().zip(&mut out) {
                let all = self
                    .ft
                    .stored(&self.db.snapshot(), tree, &[], 1 << 30)
                    .await
                    .unwrap();
                *out = all
                    .into_iter()
                    .filter(|(k, _)| match tree {
                        FullTextTree::Own | FullTextTree::Shared => {
                            crate::index::index_of(k) == index
                        }
                        _ => crate::index::unit_key(k).unwrap().0 == index,
                    })
                    .collect();
            }
            out
        }

        /// The number each unit of the document has, by label.
        async fn numbers(&self) -> BTreeMap<OrdPath, u64> {
            let s = self.db.snapshot();
            let mut rows = Vec::new();
            for (k, v) in self.ft.units_of(&s, 1, 5).await.unwrap() {
                let from = rows.len();
                rows_of(&v, &mut rows).unwrap();
                // The first record's key is the shortest, the others say
                // their first unit.
                let label: &[u8] = if from == 0 { &[] } else { &rows[from].label };
                assert_eq!(&k[16..], label);
            }
            assert!(rows.windows(2).all(|w| w[0].number < w[1].number));
            rows.iter()
                .map(|r| (OrdPath::from_bytes(&r.label).unwrap(), r.number))
                .collect()
        }

        async fn assert_same(&self, when: &str) {
            let s = self.db.snapshot();
            let (a, b) = (&self.edited, &self.anew);
            assert_eq!(
                self.ft.totals(&s, a).await.unwrap(),
                self.ft.totals(&s, b).await.unwrap(),
                "{when}"
            );
            let word = |w: &str| FtQuery::Words(w.into());
            for q in [
                word("a"),
                word("pes"),
                word("a pes"),
                word("dum"),
                FtQuery::Prefix("k".into()),
                FtQuery::Prefix("w1".into()),
                FtQuery::And(vec![word("kocka"), word("a a")]),
            ] {
                // Also in the same order.
                let a = self.ft.search(&s, a, &q, usize::MAX).await.unwrap();
                let b = self.ft.search(&s, b, &q, usize::MAX).await.unwrap();
                assert!(a == b, "{when}, {q:?}: {} and {}", a.len(), b.len());
            }
        }
    }

    fn words(h: &SimHandle) -> String {
        // Now and then more of one word than a piece or a record holds.
        let n = match h.random_below(40) {
            0 => 1200,
            1..=3 => 150,
            _ => h.random_below(8),
        };
        let words: Vec<String> = (0..n)
            .map(|_| match h.random_below(10) {
                0..=4 => "a".into(),
                5 => "pes".into(),
                6 => "dům".into(),
                7 => "kočka".into(),
                _ => format!("w{}", h.random_below(300)),
            })
            .collect();
        words.join(" ")
    }

    async fn many_edits(h: SimHandle, fs: SimFs) {
        let count = [0, 1, 30, 1200][h.random_below(4) as usize];
        let first: Vec<String> = (0..count).map(|_| words(&h)).collect();
        let mut test = Test::new(&fs, &first).await;
        let mut followed = 0;
        for round in 0..40 {
            if h.random_below(8) == 0 {
                let mut from = Vec::new();
                loop {
                    let t = test.db.begin().await.unwrap();
                    let next = test.ft.pack(&t, &test.edited, &from, 50).await.unwrap();
                    t.commit().await.unwrap();
                    match next {
                        Some(k) => from = k,
                        None => break,
                    }
                }
            }
            // One unit, a few near each other or everywhere, or many.
            let n = [1, 1, 1, 6, 150][h.random_below(5) as usize];
            let near = h.random_below(2) == 0;
            let place = h.random_below(test.units.len() as u64 + 1);
            for _ in 0..n {
                let len = test.units.len() as u64;
                let at = if near {
                    (place + h.random_below(4)).min(len)
                } else {
                    h.random_below(len + 1)
                } as usize;
                // Grows first, shrinks at the end.
                let gone = if round < 25 { 2 } else { 6 };
                match h.random_below(10) {
                    r if r < gone && at < test.units.len() => {
                        test.units.remove(at);
                    }
                    r if r < 8 || at >= test.units.len() => {
                        let words = words(&h);
                        let unit = Unit {
                            words,
                            ..Unit::default()
                        };
                        test.units.insert(at, unit);
                    }
                    _ => test.units[at].words = words(&h),
                }
            }
            let before = test.numbers().await;
            let done = test.save().await;
            followed += u32::from(done);
            let now = test.numbers().await;
            assert_eq!(now.len(), test.units.len());
            if done {
                for (label, number) in &before {
                    if let Some(n) = now.get(label) {
                        assert_eq!(n, number, "round {round}: {label}");
                    }
                }
            }
            test.assert_same(&format!("round {round}")).await;
        }
        assert!(followed >= 38, "{followed}");
        // Records stay about as full as new ones.
        let [own, _, units, _] = test.records(1).await;
        let heads: BTreeSet<&[u8]> = own
            .iter()
            .map(|(k, _)| {
                let (_, rest) = crate::index::read_doc(k).unwrap();
                let (_, rest) = crate::index::split_term(rest).unwrap();
                &k[..k.len() - rest.len()]
            })
            .collect();
        for (records, lists) in [(&own, heads.len() * 3), (&units, 3)] {
            let most = bytes_of(records) / (RECORD_MIN / 2) + lists;
            assert!(records.len() <= most, "{} records", records.len());
        }
        // Everything is found again to be removed.
        let t = test.db.begin().await.unwrap();
        for id in [4, 5, 6] {
            let doc = test.nodes.read(t.snapshot(), id).await.unwrap().unwrap();
            let (ft, paths) = (&test.ft, &test.paths);
            ft.remove(&t, &test.edited, paths, &doc).await.unwrap();
        }
        t.commit().await.unwrap();
        assert!(test.records(1).await.iter().all(Vec::is_empty));
        assert!(!test.records(2).await[2].is_empty());
    }

    #[test]
    fn an_edited_index_answers_as_a_new_one() {
        let runs = std::env::var("URDR_EDIT_RUNS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(4);
        for seed in 1..=runs {
            let sim = Sim::new(seed);
            let (h, fs) = (sim.handle(), sim.fs());
            sim.handle().block_on(many_edits(h, fs)).unwrap();
        }
    }

    /// An edit of one unit writes records of its own words only, also in
    /// the middle of a document and of packed records.
    #[test]
    fn an_edit_leaves_the_other_units_alone() {
        for packed in [false, true] {
            let sim = Sim::new(1);
            let fs = sim.fs();
            let edits = async {
                let all: Vec<String> = (0..3000).map(|i| format!("a w{i} pes")).collect();
                let mut test = Test::new(&fs, &all).await;
                if packed {
                    let t = test.db.begin().await.unwrap();
                    let left = test.ft.pack(&t, &test.edited, &[], usize::MAX).await;
                    assert_eq!(left.unwrap(), None);
                    t.commit().await.unwrap();
                }
                for (what, at) in [("insert", 1500), ("change", 700), ("delete", 2000)] {
                    let before = test.records(1).await;
                    match what {
                        "insert" => test.units.insert(
                            at,
                            Unit {
                                words: "a new pes".into(),
                                ..Unit::default()
                            },
                        ),
                        "change" => test.units[at].words = "a other pes".into(),
                        _ => {
                            test.units.remove(at);
                        }
                    }
                    assert!(test.save().await);
                    test.assert_same(what).await;
                    let after = test.records(1).await;
                    let changed: usize = before
                        .iter()
                        .zip(&after)
                        .map(|(a, b)| {
                            let a: BTreeSet<_> = a.iter().collect();
                            b.iter().filter(|r| !a.contains(r)).count()
                        })
                        .sum();
                    // Its three or four words, its place, the totals; a
                    // full record may become two.
                    assert!(changed <= 9, "{what}: {changed} records");
                }
            };
            sim.handle().block_on(edits).unwrap();
        }
    }

    /// Units put in always between the last two run out of numbers. Then
    /// the document is indexed again, which makes room.
    #[test]
    fn a_document_without_room_is_indexed_again() {
        let sim = Sim::new(1);
        let fs = sim.fs();
        let edits = async {
            let mut test = Test::new(&fs, &["pes a".into(), "a pes".into()]).await;
            let mut again = Vec::new();
            let mut at = 1;
            for round in 0..60 {
                let words = "dům a".into();
                let unit = Unit {
                    words,
                    ..Unit::default()
                };
                test.units.insert(at, unit);
                if round % 2 == 0 {
                    at += 1;
                }
                if !test.save().await {
                    again.push(round);
                }
                test.assert_same(&format!("round {round}")).await;
            }
            assert!(again.first().is_some_and(|r| *r >= 16), "{again:?}");
            assert!(again.len() <= 4, "{again:?}");
        };
        sim.handle().block_on(edits).unwrap();
    }

    #[test]
    fn records_are_cut_evenly() {
        let own = Own {
            head: b"head".to_vec(),
            doc: 5,
        };
        for n in [1, 90, 140, 141, 150, 400, 5000] {
            let postings: Vec<Posting> = (0..n)
                .map(|i| (5, number::fresh(i), 9, vec![1, 4]))
                .collect();
            let records = even(|size| own.encode(&postings, true, size));
            let mut back = Vec::new();
            for (i, (k, v)) in records.iter().enumerate() {
                assert!(v.len() <= RECORD_MAX);
                assert!(
                    records.len() == 1 || v.len() >= RECORD_MIN,
                    "{n}: {}",
                    v.len()
                );
                assert_eq!(k.len() == 4, i == 0);
                own.decode(v, &mut back).unwrap();
            }
            assert!(records.windows(2).all(|w| w[0].0 < w[1].0));
            assert_eq!(back, postings);
        }
    }
}
