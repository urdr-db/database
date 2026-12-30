//! The inverted index (FT-02, decision 66).
//!
//! An inverted index is the index at the back of a book turned into data:
//! for each word, the places it occurs. Here a place is a *unit* (a node
//! such as a dictionary entry) and the word positions inside it, so a
//! phrase can be checked by looking for positions that follow each other.
//!
//! Five versioned B+trees hold it, so it lives under the same undo chains,
//! log and garbage collection as the documents, and every snapshot sees
//! the index exactly as it was when the snapshot's data was committed:
//!
//! - `ft.post`, the postings of each document: key = index ID, term,
//!   document (and for a further record, its first unit and position);
//!   value = the units of that document with that term, by number, each
//!   with its number of words (for ranking) and the term's positions,
//!   until the record is about 640 bytes.
//! - `ft.shared`, postings of many documents per record, made by
//!   [`FullTextIndex::pack`] before compaction and by
//!   [`FullTextIndex::build`] (see `shared`).
//! - `ft.units`: the label, number and number of words of every unit. A
//!   unit keeps its number when others come or go (see `number`).
//! - `ft.stats`: per document, its number of units and words. The totals
//!   over all documents give the averages ranking needs; keeping them per
//!   document means two transactions loading different documents never
//!   write the same record.
//! - `ft.meta`: the fold, analyzer and layout versions the entries were
//!   built with.
//!
//! `docs/storage/fulltext.md` describes the bytes.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use urdr_collation::FOLD_VERSION;
use urdr_index::sort::Sorter;
use urdr_index::{IndexError, PathIndex, Result};
use urdr_io::Fs;
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_txn::{Database, Snapshot, Txn, VTree, prefix_end};
use urdr_xdm::{NodeKey, TreeSource};

use urdr_fulltext_core::analysis::{ANALYZER_VERSION, AnalysisConfig, Analyzer};
use urdr_fulltext_core::pattern::TermPattern;
use urdr_fulltext_core::postings::{Postings, UnitKey, Within};
use urdr_fulltext_core::search::{
    Lookups, MAX_PREFIX_TERMS, Needed, Pairs, TermPostings, TextSearch, best_by, combine, cut_term,
    lemma_key, past_keys, rank, too_many_pattern_terms, too_many_prefix_terms,
};
use urdr_fulltext_core::unit::{Langs, Out, Words};
use urdr_fulltext_core::{FtQuery, FullTextDef, UnitText};

use crate::build::FullTextBuild;
use crate::check::FullTextTree;
use crate::{number, shared};

/// A damaged index.
pub(crate) fn corrupt(w: impl Into<String>) -> IndexError {
    IndexError::Corrupt(w.into())
}

/// How many units records of a document a label lookup reads first
/// (`FullTextIndex::labels_of`).
const FIRST_UNIT_RECORDS: usize = 4;

/// Bytes of postings a [`FullTextBuild`] keeps in memory, by default,
/// before it writes them out. They are kept as varints: the 100 MB
/// dictionary benchmark's take about 27 MB.
pub const BUILD_MEMORY: usize = 64 << 20;

/// Target size of one postings or units record's value.
pub(crate) const RECORD_BYTES: usize = 640;
/// Most positions written in one piece of a postings record.
pub(crate) const PIECE_POSITIONS: usize = 64;
/// Version of the entry layout; 4 added the pair terms of common words
/// (decision `fulltext-common-pairs`), 5 unit numbers that stay (decision
/// `unit-numbers`).
const LAYOUT_VERSION: u32 = 5;
const VERSION_KEY: &[u8] = b"version";

/// What `is_current` compares: the fold, analyzer and layout versions.
fn built_with() -> [u8; 12] {
    let mut v = [0u8; 12];
    v[..4].copy_from_slice(&FOLD_VERSION.to_le_bytes());
    v[4..8].copy_from_slice(&ANALYZER_VERSION.to_le_bytes());
    v[8..].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
    v
}

// ---------------------------------------------------------------------------
// Encoding helpers.

pub(crate) fn put_varint(mut v: usize, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Reads a number written by [`put_varint`]. Most are one byte, which is
/// decided here, inlined into the loops that read postings.
#[inline]
pub(crate) fn varint(b: &[u8], at: &mut usize) -> Result<usize> {
    match b.get(*at) {
        Some(&byte @ 0..0x80) => {
            *at += 1;
            Ok(usize::from(byte))
        }
        _ => varint_long(b, at),
    }
}

/// [`varint`] for numbers of any length.
#[inline(never)]
fn varint_long(b: &[u8], at: &mut usize) -> Result<usize> {
    let mut v = 0usize;
    for shift in (0..64).step_by(7) {
        let byte = *b
            .get(*at)
            .ok_or_else(|| corrupt("full-text record is cut short"))?;
        *at += 1;
        v |= usize::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(corrupt("full-text record has a bad number"))
}

/// Calls `f` with each (unit, words, positions) of the value of a
/// document's own postings record, for only the units that `want` says
/// yes to; the positions of the others are stepped over. `ps` is room
/// for the positions.
pub(crate) fn decode_own(
    v: &[u8],
    ps: &mut Vec<u32>,
    mut want: impl FnMut(u64) -> bool,
    mut f: impl FnMut(u64, u32, &[u32]),
) -> Result<()> {
    let mut unit = 0u64;
    let mut at = 0;
    while at < v.len() {
        unit = number::read(v, &mut at, unit)?;
        let words =
            u32::try_from(varint(v, &mut at)?).map_err(|_| corrupt("bad full-text unit length"))?;
        let n = varint(v, &mut at)?;
        if !want(unit) {
            skip_varints(v, &mut at, n)?;
            continue;
        }
        ps.clear();
        let mut p = 0u32;
        for _ in 0..n {
            p = p
                .checked_add(varint(v, &mut at)? as u32)
                .ok_or_else(|| corrupt("full-text position overflows"))?;
            ps.push(p);
        }
        f(unit, words, ps);
    }
    Ok(())
}

/// Steps over the next `n` numbers written by [`put_varint`] without
/// decoding them.
pub(crate) fn skip_varints(b: &[u8], at: &mut usize, n: usize) -> Result<()> {
    let mut left = n;
    while left > 0 {
        let byte = *b
            .get(*at)
            .ok_or_else(|| corrupt("full-text record is cut short"))?;
        *at += 1;
        if byte & 0x80 == 0 {
            left -= 1;
        }
    }
    Ok(())
}

/// Appends `label` as its shared prefix with `prev` and the rest.
fn put_label(prev: &[u8], label: &[u8], out: &mut Vec<u8>) {
    let shared = prev.iter().zip(label).take_while(|(a, b)| a == b).count();
    put_varint(shared, out);
    put_varint(label.len() - shared, out);
    out.extend_from_slice(&label[shared..]);
}

/// Reads a label written by [`put_label`] against `prev`, which it
/// becomes.
pub(crate) fn read_label(b: &[u8], at: &mut usize, prev: &mut Vec<u8>) -> Result<()> {
    let shared = varint(b, at)?;
    let len = varint(b, at)?;
    let rest = b
        .get(*at..*at + len)
        .ok_or_else(|| corrupt("full-text record is cut short"))?;
    if shared > prev.len() {
        return Err(corrupt("full-text label shares more than its neighbour"));
    }
    prev.truncate(shared);
    prev.extend_from_slice(rest);
    *at += len;
    Ok(())
}

fn label_of(b: &[u8]) -> Result<OrdPath> {
    OrdPath::from_bytes(b).map_err(|e| corrupt(format!("bad label in full-text index: {e}")))
}

/// Appends `v` escaped (`0x00` → `0x00 0xFF`), without a terminator, so
/// that the escaped form of a prefix is a prefix of the escaped word.
fn put_escaped(out: &mut Vec<u8>, v: &[u8]) {
    for &b in v {
        out.push(b);
        if b == 0 {
            out.push(0xFF);
        }
    }
}

/// Splits an escaped, terminated term off the front of `b`.
pub(crate) fn split_term(b: &[u8]) -> Result<(Vec<u8>, &[u8])> {
    let mut term = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == 0 {
            match b.get(i + 1) {
                Some(0) => return Ok((term, &b[i + 2..])),
                Some(0xFF) => {
                    term.push(0);
                    i += 2;
                    continue;
                }
                _ => return Err(corrupt("bad escape in full-text term")),
            }
        }
        term.push(b[i]);
        i += 1;
    }
    Err(corrupt("full-text term has no end"))
}

/// Appends a document ID as its length and its significant big-endian
/// bytes: short, and still ordered like the numbers.
pub(crate) fn put_doc(out: &mut Vec<u8>, doc: u64) {
    let n = 8 - (doc.leading_zeros() / 8) as usize;
    out.push(n as u8);
    out.extend_from_slice(&doc.to_be_bytes()[8 - n..]);
}

pub(crate) fn read_doc(b: &[u8]) -> Result<(u64, &[u8])> {
    let n = usize::from(*b.first().ok_or_else(|| corrupt("short full-text key"))?);
    if n > 8 || b.len() < 1 + n {
        return Err(corrupt("bad document in full-text key"));
    }
    let mut d = [0u8; 8];
    d[8 - n..].copy_from_slice(&b[1..=n]);
    Ok((u64::from_be_bytes(d), &b[1 + n..]))
}

/// The index a postings key starts with, 0 when it does not say.
pub(crate) fn index_of(k: &[u8]) -> u64 {
    read_doc(k).map_or(0, |(index, _)| index)
}

/// The index and document a units or stats key starts with.
pub(crate) fn unit_key(k: &[u8]) -> Option<(u64, u64)> {
    let number = |at: usize| {
        let b = <[u8; 8]>::try_from(k.get(at..at + 8)?).ok()?;
        Some(u64::from_be_bytes(b))
    };
    Some((number(0)?, number(8)?))
}

/// The start of every postings key of index `id`: its ID, short.
fn post_id(id: u64) -> Vec<u8> {
    let mut k = Vec::with_capacity(9);
    put_doc(&mut k, id);
    k
}

/// The key prefix of `term` in index `id`: ID, escaped term, terminator.
pub(crate) fn term_key(id: u64, term: &str) -> Vec<u8> {
    let mut k = post_id(id);
    put_escaped(&mut k, cut_term(term).as_bytes());
    k.extend_from_slice(&[0, 0]);
    k
}

pub(crate) fn doc_key(id: u64, doc: u64) -> [u8; 16] {
    let mut k = [0u8; 16];
    k[..8].copy_from_slice(&id.to_be_bytes());
    k[8..].copy_from_slice(&doc.to_be_bytes());
    k
}

/// Reads one unit of a units record: its label becomes `label` and its
/// number `number`, which were those of the unit before it (nothing and 0
/// at the start of a record). Returns its number of words.
pub(crate) fn read_unit_row(
    b: &[u8],
    at: &mut usize,
    label: &mut Vec<u8>,
    number: &mut u64,
) -> Result<u32> {
    read_label(b, at, label)?;
    let words = varint(b, at)?;
    *number = if words & 1 == 0 {
        number::next_main(*number)
    } else {
        number::read(b, at, *number)?
    };
    u32::try_from(words >> 1).map_err(|_| corrupt("bad full-text unit length"))
}

/// Units records: lists of units, each with its label written against the
/// previous one (the first in full), its number of words, and its number
/// unless that is the next one. A new record starts when the next unit
/// would pass the size limit. The first record of a document has the
/// shortest key, the index and document; later ones add their first
/// unit's label.
pub(crate) struct UnitRows {
    pub(crate) out: Vec<(Vec<u8>, Vec<u8>)>,
    /// The key of the document's first record.
    head: Vec<u8>,
    /// Whether the first record made is the document's first.
    first: bool,
    /// Most bytes of a record.
    size: usize,
    label: Vec<u8>,
    number: u64,
}

impl UnitRows {
    pub(crate) fn new(head: Vec<u8>, first: bool, size: usize) -> Self {
        Self {
            out: Vec::new(),
            head,
            first,
            size,
            label: Vec::new(),
            number: 0,
        }
    }

    pub(crate) fn add(&mut self, label: &[u8], number: u64, words: u32) {
        let piece = |prev: &[u8], prev_number: u64| {
            let mut out = Vec::with_capacity(label.len() + 8);
            put_label(prev, label, &mut out);
            let next = number::next_main(prev_number) == number;
            put_varint((words as usize) << 1 | usize::from(!next), &mut out);
            if !next {
                number::put(prev_number, number, &mut out);
            }
            out
        };
        let full = match self.out.last_mut() {
            Some((k, v)) => {
                let piece = piece(&self.label, self.number);
                let limit = self.size.min(VTree::max_value(k.len()));
                let fits = v.len() + piece.len() <= limit;
                if fits {
                    v.extend_from_slice(&piece);
                }
                !fits
            }
            None => true,
        };
        if full {
            let mut k = self.head.clone();
            if !(self.first && self.out.is_empty()) {
                k.extend_from_slice(label);
            }
            self.out.push((k, piece(&[], 0)));
        }
        self.label.clear();
        self.label.extend_from_slice(label);
        self.number = number;
    }
}

// ---------------------------------------------------------------------------

/// A full-text index ready for use: its ID, definition and analyzers.
#[derive(Clone)]
pub struct FullTextHandle {
    id: u64,
    text: TextSearch,
}

impl fmt::Debug for FullTextHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FullTextHandle")
            .field("id", &self.id)
            .field("def", self.text.def())
            .finish_non_exhaustive()
    }
}

impl FullTextHandle {
    /// Prepares index `id` with definition `def`; fails when `def` has no
    /// unit path.
    pub fn new(id: u64, def: FullTextDef) -> Result<Self> {
        def.check()?;
        Ok(Self {
            id,
            text: TextSearch::new(def),
        })
    }

    /// Analyzers for searching nodes directly, without an index
    /// ([`search_units`](Self::search_units)): units are read and
    /// analyzed as `def` says, and its unit paths are not used.
    pub fn unindexed(def: FullTextDef) -> Self {
        Self {
            id: 0,
            text: TextSearch::new(def),
        }
    }

    /// The index ID.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The definition.
    pub fn def(&self) -> &FullTextDef {
        self.text.def()
    }

    /// The analyzers.
    pub fn analysis(&self) -> &AnalysisConfig {
        self.text.analysis()
    }

    /// The analyzers and unit reader, as `urdr-fulltext-core` has them.
    pub fn text(&self) -> &TextSearch {
        &self.text
    }

    /// The text and words of unit `node` of `doc`, as the index reads it.
    pub fn read(&self, doc: &StoredDocument, node: NodeKey) -> UnitText {
        self.text.read_tree(doc, node)
    }

    /// [`read`](Self::read) for a node of any tree.
    pub fn read_tree<T: TreeSource + ?Sized>(&self, tree: &T, node: NodeKey) -> UnitText {
        self.text.read_tree(tree, node)
    }

    /// The words of `query` to highlight in a snippet.
    pub fn highlight_terms(&self, query: &FtQuery) -> urdr_fulltext_core::HighlightTerms {
        self.text.highlight_terms(query)
    }

    /// Searches `units` directly, as [`FullTextIndex::search`] searches an
    /// index holding exactly these units: the positions in `units` of the
    /// matching ones with their BM25 scores, best first, ties in the
    /// order of `units`.
    ///
    /// # Errors
    /// [`IndexError::Definition`] when a `NOT` has no part to subtract
    /// from, or a prefix matches more than [`MAX_PREFIX_TERMS`] words.
    pub fn search_units(&self, units: &[UnitText], query: &FtQuery) -> Result<Vec<(usize, f64)>> {
        Ok(self.text.search_units(units, query)?)
    }
}

/// One unit found by a search.
#[derive(Debug, Clone, PartialEq)]
pub struct FtHit {
    /// The document ID.
    pub doc: u64,
    /// The unit's label.
    pub label: OrdPath,
    /// Its BM25 score: higher is better.
    pub score: f64,
}

/// The entries one document makes in one index.
struct DocEntries {
    post: Vec<(Vec<u8>, Vec<u8>)>,
    units: Vec<(Vec<u8>, Vec<u8>)>,
    stats: [u8; 12],
}

/// Takes the words of one document's units, unit after unit in document
/// order, from [`FullTextIndex::text_of`].
pub(crate) trait Terms {
    /// Word `term` (already cut to [`MAX_TERM`](crate::MAX_TERM)) at `position` of the
    /// document's unit number `unit`.
    fn add(&mut self, unit: usize, term: &str, position: u32);

    /// Unit number `unit`, whose words came before, has ended with
    /// `words` words.
    fn unit_done(&mut self, unit: usize, words: usize);
}

/// Each term of one document with the units it is in, by number, each
/// with its word positions, units in document order; and each unit's
/// number of words.
#[derive(Default)]
pub(crate) struct DocTerms {
    pub(crate) terms: HashMap<String, Vec<(usize, Vec<u32>)>, foldhash::fast::RandomState>,
    pub(crate) words: Vec<u32>,
}

impl Terms for DocTerms {
    fn add(&mut self, unit: usize, term: &str, position: u32) {
        let list = match self.terms.get_mut(term) {
            Some(list) => list,
            None => self.terms.entry(term.to_owned()).or_default(),
        };
        match list.last_mut() {
            Some((u, ps)) if *u == unit => ps.push(position),
            _ => list.push((unit, vec![position])),
        }
    }

    fn unit_done(&mut self, unit: usize, words: usize) {
        if self.words.len() <= unit {
            self.words.resize(unit + 1, 0);
        }
        self.words[unit] = u32::try_from(words).unwrap_or(u32::MAX);
    }
}

/// Gives the words of one unit to [`Terms`], counting them, and the pair
/// term of each two common words one right after the other ([`Pairs`]).
struct UnitWords<'a, T> {
    terms: &'a mut T,
    config: &'a AnalysisConfig,
    pairs: Pairs,
    unit: usize,
    count: usize,
}

impl<T: Terms> Words for UnitWords<'_, T> {
    fn word(&mut self, analyzer: &Analyzer, term: &str, _: usize, _: usize, position: u32) {
        self.count += 1;
        let cut = cut_term(term);
        self.terms.add(self.unit, cut, position);
        // Lemma keys at the word's position (FT-07); they are not words,
        // so the unit's length leaves them out.
        if analyzer.has_lemmatizer() {
            for l in analyzer.lemmas(term) {
                self.terms
                    .add(self.unit, &lemma_key(cut_term(&l)), position);
            }
        }
        if let Some((pair, at)) = self.pairs.next(self.config, cut, position) {
            self.terms.add(self.unit, pair, at);
        }
    }
}

/// The units and stats records one document makes in one index.
pub(crate) struct DocRecords {
    pub(crate) units: Vec<(Vec<u8>, Vec<u8>)>,
    pub(crate) stats: [u8; 12],
}

/// Reads units `labels` of `doc` for `index`, giving their words to
/// `terms`, and makes the document's units and stats records. Reads no
/// storage, so a build runs it on other threads.
pub(crate) fn read_units(
    index: &FullTextHandle,
    doc: &StoredDocument,
    labels: &[OrdPath],
    terms: &mut impl Terms,
) -> Result<DocRecords> {
    let mut u = UnitRecords::new(index.id, doc.doc_id());
    u.read(index, doc, labels, terms)?;
    Ok(u.finish())
}

/// Reads units `labels` of `doc` for `index`: their words go to `terms`,
/// numbered from 0 in `labels`, and each unit's number of words to `done`.
pub(crate) fn read_words(
    index: &FullTextHandle,
    doc: &StoredDocument,
    labels: &[OrdPath],
    terms: &mut impl Terms,
    mut done: impl FnMut(usize, usize),
) -> Result<()> {
    // Inherited languages, by node of `doc`.
    let mut langs = Langs::default();
    let mut out = Out::new(UnitWords {
        terms,
        config: index.analysis(),
        pairs: Pairs::default(),
        unit: 0,
        count: 0,
    });
    for (i, label) in labels.iter().enumerate() {
        let node = doc
            .find(label)
            .ok_or_else(|| corrupt(format!("node {label} vanished")))?;
        out.words.unit = i;
        out.words.count = 0;
        out.words.pairs.clear();
        index.text().read_into(doc, node, &mut langs, &mut out);
        let count = out.words.count;
        out.words.terms.unit_done(i, count);
        done(i, count);
    }
    Ok(())
}

/// The units and stats records of one document, made as its units are
/// read, all at once ([`read_units`]) or a part at a time
/// ([`FullTextParts`]).
struct UnitRecords {
    units: UnitRows,
    /// Units read so far.
    count: usize,
    /// Their words.
    total: u64,
}

impl UnitRecords {
    fn new(index: u64, doc: u64) -> Self {
        Self {
            units: UnitRows::new(doc_key(index, doc).to_vec(), true, RECORD_BYTES),
            count: 0,
            total: 0,
        }
    }

    /// Reads the next units, `labels` of `doc`, in document order after
    /// those read before; their words go to `terms`, numbered from 0 in
    /// `labels`.
    fn read(
        &mut self,
        index: &FullTextHandle,
        doc: &StoredDocument,
        labels: &[OrdPath],
        terms: &mut impl Terms,
    ) -> Result<()> {
        read_words(index, doc, labels, terms, |i, words| {
            self.total += words as u64;
            let number = number::fresh(self.count + i);
            let words = u32::try_from(words).unwrap_or(u32::MAX);
            self.units.add(labels[i].as_bytes(), number, words);
        })?;
        self.count += labels.len();
        Ok(())
    }

    fn finish(self) -> DocRecords {
        let mut stats = [0u8; 12];
        stats[..4].copy_from_slice(&(self.count as u32).to_le_bytes());
        stats[4..].copy_from_slice(&self.total.to_le_bytes());
        DocRecords {
            units: self.units.out,
            stats,
        }
    }
}

/// One piece of a postings record: a unit's number of words and up to
/// [`PIECE_POSITIONS`] of a term's positions in it, as gaps.
pub(crate) fn piece_body(unit_words: u32, piece: &[u32]) -> Vec<u8> {
    let mut body = Vec::with_capacity(piece.len() + 4);
    put_varint(unit_words as usize, &mut body);
    put_varint(piece.len(), &mut body);
    let mut prev = 0u32;
    for &p in piece {
        put_varint((p - prev) as usize, &mut body);
        prev = p;
    }
    body
}

/// Packs the pieces of one term in one document, in unit order, into
/// postings records of about [`RECORD_BYTES`].
pub(crate) struct PostPacker {
    /// The first record's key: index, term, document.
    prefix: Vec<u8>,
    /// Whether the next record made is the term's first in the document.
    first: bool,
    /// Most bytes of a record.
    size: usize,
    open: Option<(Vec<u8>, Vec<u8>)>,
    prev_unit: u64,
}

impl PostPacker {
    fn new(prefix: Vec<u8>) -> Self {
        Self::with(prefix, true, RECORD_BYTES)
    }

    pub(crate) fn with(prefix: Vec<u8>, first: bool, size: usize) -> Self {
        Self {
            prefix,
            first,
            size,
            open: None,
            prev_unit: 0,
        }
    }

    /// Adds the piece `body` of the unit numbered `unit`, whose first
    /// position is `position`; returns the record it closes, if any.
    pub(crate) fn piece(
        &mut self,
        unit: u64,
        position: u32,
        body: &[u8],
    ) -> Option<(Vec<u8>, Vec<u8>)> {
        // A piece starts with its unit number, written against the
        // previous piece's, or against 0 in a record's first piece.
        if let Some((k, v)) = &mut self.open {
            let mut gap = Vec::with_capacity(2);
            number::put(self.prev_unit, unit, &mut gap);
            let limit = self.size.min(VTree::max_value(k.len()));
            if v.len() + gap.len() + body.len() <= limit {
                v.extend_from_slice(&gap);
                v.extend_from_slice(body);
                self.prev_unit = unit;
                return None;
            }
        }
        let closed = self.open.take();
        let mut k = self.prefix.clone();
        if !std::mem::take(&mut self.first) {
            // The unit and first position: unique, and in order.
            number::put_key(&mut k, unit);
            put_doc(&mut k, u64::from(position));
        }
        let mut v = Vec::with_capacity(body.len() + 2);
        number::put(0, unit, &mut v);
        v.extend_from_slice(body);
        self.open = Some((k, v));
        self.prev_unit = unit;
        closed
    }

    /// The last record.
    pub(crate) fn finish(self) -> Option<(Vec<u8>, Vec<u8>)> {
        self.open
    }
}

/// Bytes of a sorted piece's key after its term prefix: unit number and
/// piece number.
const PIECE_SUFFIX: usize = 12;

/// The entries of one document in one full-text index, collected a part
/// of the document at a time ([`FullTextIndex::parts`]), so a document
/// too big to read whole is indexed, or its entries removed, holding
/// only one part of it. The pieces of postings go through an external
/// sorter; the records written are exactly the ones
/// [`FullTextIndex::add`] writes for the whole document.
pub struct FullTextParts<F: Fs + Clone> {
    index: u64,
    doc: u64,
    units: UnitRecords,
    sorter: Sorter<F>,
}

impl<F: Fs + Clone> fmt::Debug for FullTextParts<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FullTextParts")
            .field("index", &self.index)
            .field("doc", &self.doc)
            .field("units", &self.units.count)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> FullTextParts<F> {
    /// Reads the next units of the document, `labels`, in document order
    /// after those read before, from `part`: the document, or the part
    /// of it [`read_partial`](urdr_nodestore::NodeStore::read_partial)
    /// reads for `labels`. A unit's text is read from its subtree and
    /// its language from its ancestors, which a partial read keeps.
    ///
    /// # Errors
    /// A label not in `part`, or storage errors.
    pub async fn push(
        &mut self,
        index: &FullTextHandle,
        part: &StoredDocument,
        labels: &[OrdPath],
    ) -> Result<()> {
        if index.id != self.index {
            return Err(corrupt("full-text parts of another index"));
        }
        let base = self.units.count;
        let mut terms = DocTerms::default();
        self.units.read(index, part, labels, &mut terms)?;
        let mut key = Vec::new();
        let mut value = Vec::new();
        for (term, list) in &terms.terms {
            let prefix = {
                let mut k = term_key(self.index, term);
                put_doc(&mut k, self.doc);
                k
            };
            for (i, positions) in list {
                let unit_words = terms.words.get(*i).copied().unwrap_or(0);
                for (n, piece) in positions.chunks(PIECE_POSITIONS).enumerate() {
                    key.clear();
                    key.extend_from_slice(&prefix);
                    key.extend_from_slice(&((base + i) as u64).to_be_bytes());
                    key.extend_from_slice(&(n as u32).to_be_bytes());
                    value.clear();
                    value.extend_from_slice(&piece[0].to_be_bytes());
                    value.extend_from_slice(&piece_body(unit_words, piece));
                    self.sorter.push(&key, &value).await?;
                }
            }
        }
        Ok(())
    }

    /// Hands each postings record to `f`, in key order, then removes the
    /// run files; returns the units and stats records.
    async fn each(
        self,
        mut f: impl AsyncFnMut(Vec<u8>, Vec<u8>) -> Result<()>,
    ) -> Result<DocRecords> {
        let mut merged = self.sorter.finish().await?;
        let mut packer: Option<PostPacker> = None;
        while let Some((k, v)) = merged.next().await? {
            let (Some(at), Some(first), Some(body)) =
                (k.len().checked_sub(PIECE_SUFFIX), v.get(..4), v.get(4..))
            else {
                return Err(corrupt("short sorted full-text piece"));
            };
            let mut unit = [0u8; 8];
            unit.copy_from_slice(&k[at..at + 8]);
            let unit = usize::try_from(u64::from_be_bytes(unit))
                .map_err(|_| corrupt("bad unit number"))?;
            let first = u32::from_be_bytes([first[0], first[1], first[2], first[3]]);
            let prefix = &k[..at];
            if packer.as_ref().is_none_or(|p| p.prefix != prefix) {
                if let Some(rec) = packer.take().and_then(PostPacker::finish) {
                    f(rec.0, rec.1).await?;
                }
                packer = Some(PostPacker::new(prefix.to_vec()));
            }
            let unit = number::fresh(unit);
            if let Some(rec) = packer.as_mut().and_then(|p| p.piece(unit, first, body)) {
                f(rec.0, rec.1).await?;
            }
        }
        if let Some(rec) = packer.and_then(PostPacker::finish) {
            f(rec.0, rec.1).await?;
        }
        merged.close().await?;
        Ok(self.units.finish())
    }

    /// Writes the document's entries in `txn`.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn add(self, ft: &FullTextIndex<F>, txn: &Txn<F>) -> Result<()> {
        let (index, doc) = (self.index, self.doc);
        let mut batch: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        let write = async |batch: &mut Vec<(Vec<u8>, Vec<u8>)>| -> Result<()> {
            let keys: Vec<&[u8]> = batch.iter().map(|(k, _)| k.as_slice()).collect();
            ft.post.prefetch(txn.database(), &keys).await?;
            for (k, v) in batch.drain(..) {
                ft.post.put(txn, &k, &v).await?;
            }
            Ok(())
        };
        let records = self
            .each(async |k, v| {
                batch.push((k, v));
                if batch.len() >= WRITE_BATCH {
                    write(&mut batch).await?;
                }
                Ok(())
            })
            .await?;
        write(&mut batch).await?;
        for (k, v) in &records.units {
            ft.units.put(txn, k, v).await?;
        }
        ft.stats
            .put(txn, &doc_key(index, doc), &records.stats)
            .await?;
        Ok(())
    }

    /// Deletes the document's entries in `txn`, as
    /// [`FullTextIndex::remove`] does: the parts pushed are those of the
    /// document as it was indexed. Does nothing when the document has
    /// no entries in the index.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn remove(self, ft: &FullTextIndex<F>, txn: &Txn<F>) -> Result<()> {
        let (index, doc) = (self.index, self.doc);
        if !ft.stats.delete(txn, &doc_key(index, doc)).await? {
            self.each(async |_, _| Ok(())).await?;
            return Ok(());
        }
        let mut batch: Vec<Vec<u8>> = Vec::new();
        self.each(async |k, _| {
            // A term's first record has the shortest key: the term and
            // document. The others add to it.
            if batch.last().is_some_and(|b| k.starts_with(b)) {
                return Ok(());
            }
            if batch.len() >= WRITE_BATCH {
                ft.remove_postings(txn, doc, &batch).await?;
                batch.clear();
            }
            batch.push(k);
            Ok(())
        })
        .await?;
        ft.remove_postings(txn, doc, &batch).await?;
        ft.remove_units(txn, index, doc).await
    }
}

/// Postings records [`FullTextParts`] prefetches and writes at a time.
const WRITE_BATCH: usize = 4096;

/// The full-text indexes of one database.
pub struct FullTextIndex<F: Fs + Clone> {
    pub(crate) db: Database<F>,
    pub(crate) post: VTree,
    /// Postings of many documents per record, made by
    /// [`pack`](FullTextIndex::pack) and [`build`](FullTextIndex::build).
    pub(crate) shared: VTree,
    pub(crate) units: VTree,
    pub(crate) stats: VTree,
    meta: VTree,
}

impl<F: Fs + Clone> fmt::Debug for FullTextIndex<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FullTextIndex").finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> FullTextIndex<F> {
    /// The full-text indexes of `db`, creating their trees on first use.
    pub async fn open(db: &Database<F>) -> Result<Self> {
        Ok(Self {
            db: db.clone(),
            post: VTree::named(db, "ft.post").await?,
            shared: VTree::named(db, "ft.shared").await?,
            units: VTree::named(db, "ft.units").await?,
            stats: VTree::named(db, "ft.stats").await?,
            meta: VTree::named(db, "ft.meta").await?,
        })
    }

    /// Whether the entries visible in `snapshot` were built with the
    /// current fold, analyzer and layout versions. When not, the caller
    /// clears and rebuilds every index, then calls
    /// [`mark_current`](Self::mark_current).
    pub async fn is_current(&self, snapshot: &Snapshot) -> Result<bool> {
        let v = self.meta.get(&self.db, snapshot, VERSION_KEY).await?;
        Ok(v.as_deref() == Some(&built_with()[..]))
    }

    /// Records in `txn` that the entries match the current versions.
    pub async fn mark_current(&self, txn: &Txn<F>) -> Result<()> {
        self.meta.put(txn, VERSION_KEY, &built_with()).await?;
        Ok(())
    }

    /// Reads the units of `doc` for `index`, giving their words to
    /// `terms`, and makes its units and stats records.
    async fn text_of(
        &self,
        index: &FullTextHandle,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
        terms: &mut impl Terms,
    ) -> Result<DocRecords> {
        let labels = paths.nodes_matching(doc, &index.def().units).await?;
        read_units(index, doc, &labels, terms)
    }

    /// The entries `doc` makes in `index`: its own postings records, and
    /// its units and stats records.
    async fn entries_of(
        &self,
        index: &FullTextHandle,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
    ) -> Result<DocEntries> {
        let id = index.id;
        let mut terms = DocTerms::default();
        let DocRecords { units, stats } = self.text_of(index, paths, doc, &mut terms).await?;
        let mut post = Vec::new();
        let words = std::mem::take(&mut terms.words);
        // In term order, so the records are written in key order.
        let mut terms: Vec<_> = terms.terms.into_iter().collect();
        terms.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (term, list) in terms {
            let mut prefix = term_key(id, &term);
            put_doc(&mut prefix, doc.doc_id());
            let mut packer = PostPacker::new(prefix);
            for (i, positions) in list {
                let unit_words = words.get(i).copied().unwrap_or(0);
                for piece in positions.chunks(PIECE_POSITIONS) {
                    let body = piece_body(unit_words, piece);
                    post.extend(packer.piece(number::fresh(i), piece[0], &body));
                }
            }
            post.extend(packer.finish());
        }
        Ok(DocEntries { post, units, stats })
    }

    /// Adds the units of `doc` to `index` in `txn`.
    pub async fn add(
        &self,
        txn: &Txn<F>,
        index: &FullTextHandle,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
    ) -> Result<()> {
        let e = self.entries_of(index, paths, doc).await?;
        let keys: Vec<&[u8]> = e.post.iter().map(|(k, _)| k.as_slice()).collect();
        self.post.prefetch(txn.database(), &keys).await?;
        for (k, v) in &e.post {
            self.post.put(txn, k, v).await?;
        }
        for (k, v) in &e.units {
            self.units.put(txn, k, v).await?;
        }
        self.stats
            .put(txn, &doc_key(index.id, doc.doc_id()), &e.stats)
            .await?;
        Ok(())
    }

    /// Starts adding many documents to `index` at once, such as all of a
    /// collection's when the index is declared: unlike [`add`](Self::add),
    /// the postings go straight into shared records, already packed, so
    /// the index is written in far fewer, bigger records, in key order.
    /// The postings are kept in memory until they take about `memory`
    /// bytes, then written out. The text is read on several threads
    /// (decision `parallel-builds`). See [`FullTextBuild`].
    pub fn build<'a>(&'a self, index: &'a FullTextHandle, memory: usize) -> FullTextBuild<'a, F> {
        FullTextBuild::new(self, index, memory)
    }

    /// Removes the units of `doc` from `index` in `txn`. Reading text is
    /// deterministic for one definition and one set of versions, so the
    /// document's terms are found by reading it again.
    pub async fn remove(
        &self,
        txn: &Txn<F>,
        index: &FullTextHandle,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
    ) -> Result<()> {
        let key = doc_key(index.id, doc.doc_id());
        if !self.stats.delete(txn, &key).await? {
            return Ok(());
        }
        let id = doc.doc_id();
        let mut terms = DocTerms::default();
        self.text_of(index, paths, doc, &mut terms).await?;
        let mut heads: Vec<Vec<u8>> = terms
            .terms
            .keys()
            .map(|term| {
                let mut k = term_key(index.id, term);
                put_doc(&mut k, id);
                k
            })
            .collect();
        heads.sort_unstable();
        self.remove_postings(txn, id, &heads).await?;
        self.remove_units(txn, index.id, id).await
    }

    /// Removes the postings of document `doc` for the terms whose first
    /// records there have the keys `heads`. A term's postings of one
    /// document are either all its own records or all packed into shared
    /// ones. Where its own are cut depends on the document's edits, so
    /// they are found by their key's start.
    async fn remove_postings(&self, txn: &Txn<F>, doc: u64, heads: &[Vec<u8>]) -> Result<()> {
        let keys: Vec<&[u8]> = heads.iter().map(Vec::as_slice).collect();
        self.post.prefetch(txn.database(), &keys).await?;
        let mut doc_enc = Vec::new();
        put_doc(&mut doc_enc, doc);
        for head in heads {
            let own = self.post.prefix(&self.db, txn.snapshot(), head).await?;
            for (k, _) in &own {
                self.post.delete(txn, k).await?;
            }
            if own.is_empty() {
                let term = &head[..head.len() - doc_enc.len()];
                self.remove_shared(txn, term, doc).await?;
            }
        }
        Ok(())
    }

    /// Removes the units records of document `doc` in index `index`.
    async fn remove_units(&self, txn: &Txn<F>, index: u64, doc: u64) -> Result<()> {
        for (k, _) in self.units_of(txn.snapshot(), index, doc).await? {
            self.units.delete(txn, &k).await?;
        }
        Ok(())
    }

    /// Starts collecting the entries of document `doc` in `index` a part
    /// of the document at a time ([`FullTextParts`]), to add them or to
    /// remove them, sorting what does not fit in `memory` bytes in run
    /// files in the database directory. One may be open at a time.
    ///
    /// # Errors
    /// Storage errors removing the runs an earlier sort left.
    pub async fn parts(
        &self,
        index: &FullTextHandle,
        doc: u64,
        memory: usize,
    ) -> Result<FullTextParts<F>> {
        Ok(FullTextParts {
            index: index.id,
            doc,
            units: UnitRecords::new(index.id, doc),
            sorter: Sorter::named(self.db.fs().clone(), self.db.dir(), "fulltext", memory).await?,
        })
    }

    /// Whether document `doc` has entries in `index`, as `snapshot` sees
    /// it.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn indexed(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        doc: u64,
    ) -> Result<bool> {
        Ok(self
            .stats
            .get(&self.db, snapshot, &doc_key(index.id, doc))
            .await?
            .is_some())
    }

    /// The first `limit` records of `tree`, of all indexes, with a key at
    /// or after `from`, as stored, for a check
    /// ([`StoredWords`](crate::StoredWords)).
    ///
    /// # Errors
    /// Storage errors.
    pub async fn stored(
        &self,
        snapshot: &Snapshot,
        tree: FullTextTree,
        from: &[u8],
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let tree = match tree {
            FullTextTree::Own => &self.post,
            FullTextTree::Shared => &self.shared,
            FullTextTree::Units => &self.units,
            FullTextTree::Stats => &self.stats,
        };
        Ok(tree
            .range_limit(&self.db, snapshot, from, None, limit)
            .await?)
    }

    /// The units records of document `doc` in index `index`, as stored,
    /// for a check ([`DocWords::tally`](crate::DocWords::tally)).
    ///
    /// # Errors
    /// Storage errors.
    pub async fn units_of(
        &self,
        snapshot: &Snapshot,
        index: u64,
        doc: u64,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let head = doc_key(index, doc);
        Ok(self.units.prefix(&self.db, snapshot, &head).await?)
    }

    /// Deletes every entry of index `id` in `txn`.
    pub async fn clear(&self, txn: &Txn<F>, id: u64) -> Result<()> {
        let short = post_id(id);
        let long = id.to_be_bytes();
        for (tree, prefix) in [
            (&self.post, &short[..]),
            (&self.shared, &short[..]),
            (&self.units, &long[..]),
            (&self.stats, &long[..]),
        ] {
            for (k, _) in tree.prefix(&self.db, txn.snapshot(), prefix).await? {
                tree.delete(txn, &k).await?;
            }
        }
        Ok(())
    }

    /// The number of units in `index` and their total number of words.
    pub async fn totals(&self, snapshot: &Snapshot, index: &FullTextHandle) -> Result<(u64, u64)> {
        let (mut units, mut words) = (0u64, 0u64);
        for (_, v) in self
            .stats
            .prefix(&self.db, snapshot, &index.id.to_be_bytes())
            .await?
        {
            if v.len() != 12 {
                return Err(corrupt("full-text statistics are not 12 bytes"));
            }
            let mut u = [0u8; 4];
            u.copy_from_slice(&v[..4]);
            let mut w = [0u8; 8];
            w.copy_from_slice(&v[4..]);
            units += u64::from(u32::from_le_bytes(u));
            words += u64::from_le_bytes(w);
        }
        Ok((units, words))
    }

    /// The labels of units `wanted` of `doc`, numbers in increasing order,
    /// in that order. Only their labels are built, and the records after
    /// the last one are not read: they are read a few at first, then
    /// twice as many each time.
    async fn labels_of(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        doc: u64,
        wanted: &[u64],
    ) -> Result<Vec<OrdPath>> {
        let prefix = doc_key(index.id, doc);
        let end = prefix_end(&prefix);
        let mut from = prefix.to_vec();
        let mut batch = FIRST_UNIT_RECORDS;
        let mut out = Vec::with_capacity(wanted.len());
        let mut next = wanted.iter().copied().peekable();
        'records: while next.peek().is_some() {
            let records = self
                .units
                .range_limit(&self.db, snapshot, &from, end.as_deref(), batch)
                .await?;
            for (_, v) in &records {
                let (mut label, mut unit) = (Vec::new(), 0);
                let mut at = 0;
                while at < v.len() {
                    let Some(&want) = next.peek() else {
                        break 'records;
                    };
                    read_unit_row(v, &mut at, &mut label, &mut unit)?;
                    if unit == want {
                        out.push(label_of(&label)?);
                        next.next();
                    }
                }
            }
            match records.last() {
                Some((k, _)) if records.len() == batch => {
                    from.clone_from(k);
                    from.push(0);
                }
                _ => break,
            }
            batch = batch.saturating_mul(2);
        }
        if let Some(missing) = next.peek() {
            return Err(corrupt(format!("document {doc} has no unit {missing}")));
        }
        Ok(out)
    }

    /// Decodes postings records into `out`.
    fn decode_postings(records: &[(Vec<u8>, Vec<u8>)], out: &mut Postings) -> Result<()> {
        let mut ps = Vec::new();
        for (k, v) in records {
            let (_, rest) = read_doc(k)?;
            let (_, rest) = split_term(rest)?;
            let (doc, _) = read_doc(rest)?;
            decode_own(
                v,
                &mut ps,
                |_| true,
                |unit, words, ps| {
                    out.push((doc, unit), words, ps);
                },
            )?;
        }
        Ok(())
    }

    /// Decodes shared records into `out`.
    fn decode_shared(records: &[(Vec<u8>, Vec<u8>)], out: &mut Postings) -> Result<()> {
        for (_, v) in records {
            shared::decode_each(v, |d, u, w, ps| out.push((d, u), w, ps))?;
        }
        Ok(())
    }

    /// Takes document `doc` out of the shared records of the term whose
    /// key prefix is `term`, in `txn`.
    async fn remove_shared(&self, txn: &Txn<F>, term: &[u8], doc: u64) -> Result<()> {
        // Keys end with their last document: the records holding `doc`
        // start at the first key at or after it.
        let mut from = term.to_vec();
        put_doc(&mut from, doc);
        let to = prefix_end(term);
        loop {
            let recs = self
                .shared
                .range_limit(&self.db, txn.snapshot(), &from, to.as_deref(), 4)
                .await?;
            let more = recs.len() == 4;
            for (k, v) in &recs {
                if shared::first_doc(v)? > doc {
                    return Ok(());
                }
                let mut kept: Vec<shared::Posting> = Vec::new();
                shared::decode(v, |d, u, w, ps| {
                    if d != doc {
                        kept.push((d, u, w, ps));
                    }
                })?;
                self.shared.delete(txn, k).await?;
                for (nk, nv) in shared::encode(term, &kept) {
                    self.shared.put(txn, &nk, &nv).await?;
                }
                from.clone_from(k);
                from.push(0);
            }
            if !more {
                return Ok(());
            }
        }
    }

    /// Packs postings of index `index` into shared records, in `txn`
    /// (decision `fulltext-shared-records`): for up to `terms` terms from
    /// `from` (a key of the postings tree; empty for the start), every
    /// document's own records of the term and its shared records are
    /// replaced by new shared records. Returns where to go on, or `None`
    /// when every term is done. Run it before compacting, in as many
    /// transactions as it takes.
    pub async fn pack(
        &self,
        txn: &Txn<F>,
        index: &FullTextHandle,
        from: &[u8],
        terms: usize,
    ) -> Result<Option<Vec<u8>>> {
        let id = post_id(index.id);
        let mut start = if from.is_empty() {
            id.clone()
        } else {
            from.to_vec()
        };
        let end = prefix_end(&id);
        let mut done = 0;
        while done < terms {
            let first = self
                .post
                .range_limit(&self.db, txn.snapshot(), &start, end.as_deref(), 1)
                .await?;
            let Some((k, _)) = first.first() else {
                return Ok(None);
            };
            let (_, rest) = read_doc(k)?;
            let (_, after) = split_term(rest)?;
            let term = k[..k.len() - after.len()].to_vec();
            let own = self.post.prefix(&self.db, txn.snapshot(), &term).await?;
            let old = self.shared.prefix(&self.db, txn.snapshot(), &term).await?;
            let mut all = Postings::new();
            Self::decode_postings(&own, &mut all)?;
            Self::decode_shared(&old, &mut all)?;
            for (k, _) in &own {
                self.post.delete(txn, k).await?;
            }
            for (k, _) in &old {
                self.shared.delete(txn, k).await?;
            }
            let all = all.finish();
            let postings: Vec<shared::Posting> = all
                .iter()
                .enumerate()
                .map(|(i, ((d, u), ps))| (d, u, all.words(i), ps.to_vec()))
                .collect();
            for (k, v) in shared::encode(&term, &postings) {
                self.shared.put(txn, &k, &v).await?;
            }
            done += 1;
            match prefix_end(&term) {
                Some(next) => start = next,
                None => return Ok(None),
            }
        }
        Ok(Some(start))
    }

    /// The postings records of `term`, not yet decoded.
    async fn postings(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        term: &str,
    ) -> Result<Term> {
        let prefix = term_key(index.id, term);
        let own = self.post.prefix(&self.db, snapshot, &prefix).await?;
        let shared = self.shared.prefix(&self.db, snapshot, &prefix).await?;
        Ok(Term::read(prefix.len(), own, shared))
    }

    /// Adds to `out` every unit containing a word that starts with
    /// `prefix`, with the positions of those words, not yet in order.
    async fn prefix_postings(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        prefix: &str,
        terms: &mut HashSet<Vec<u8>>,
        out: &mut Postings,
    ) -> Result<()> {
        let mut from = post_id(index.id);
        put_escaped(&mut from, prefix.as_bytes());
        let to = prefix_end(&from);
        let records = self
            .post
            .range(&self.db, snapshot, &from, to.as_deref())
            .await?;
        let packed = self
            .shared
            .range(&self.db, snapshot, &from, to.as_deref())
            .await?;
        for (k, _) in records.iter().chain(&packed) {
            let (term, _) = split_term(read_doc(k)?.1)?;
            terms.insert(term);
            if terms.len() > MAX_PREFIX_TERMS {
                return Err(too_many_prefix_terms(prefix).into());
            }
        }
        Self::decode_postings(&records, out)?;
        Self::decode_shared(&packed, out)
    }

    /// The terms of `index` from `from` on, in order, as far as both
    /// trees were read: a few records of each, so a walk through nearby
    /// terms reads the trees once per few terms. Empty when no term is at
    /// or after `from`.
    async fn terms_from(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        from: &str,
    ) -> Result<VecDeque<String>> {
        // A walk jumps past most terms, so a few records per seek do:
        // each one read is copied and checked against the snapshot, and a
        // term with many documents fills a batch on its own. Four made
        // two-edit fuzzy words about twice as fast as 32 at 100 MB.
        const BATCH: usize = 4;
        let id = post_id(index.id);
        let mut start = id.clone();
        put_escaped(&mut start, past_keys(from).as_bytes());
        let end = prefix_end(&id);
        let mut terms: Vec<Vec<u8>> = Vec::new();
        // The last term read from a tree that has more after it: terms
        // past it may be missing from the other tree's records.
        let mut complete: Option<Vec<u8>> = None;
        for tree in [&self.post, &self.shared] {
            let records = tree
                .range_limit(&self.db, snapshot, &start, end.as_deref(), BATCH)
                .await?;
            let mut last = None;
            for (k, _) in &records {
                let (term, _) = split_term(read_doc(k)?.1)?;
                last = Some(term.clone());
                terms.push(term);
            }
            if records.len() == BATCH {
                if let Some(l) = last {
                    if complete.as_ref().is_none_or(|c| l < *c) {
                        complete = Some(l);
                    }
                }
            }
        }
        terms.sort_unstable();
        terms.dedup();
        if let Some(c) = complete {
            terms.retain(|t| *t <= c);
        }
        terms
            .into_iter()
            .map(|t| String::from_utf8(t).map_err(|_| corrupt("full-text term is not UTF-8")))
            .collect()
    }

    /// Adds to `out` every unit containing a word that fits `pattern`,
    /// with the positions of those words, not yet in order; `terms`
    /// collects the words, at most [`MAX_PREFIX_TERMS`].
    async fn pattern_postings(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        pattern: &TermPattern,
        terms: &mut HashSet<Vec<u8>>,
        out: &mut Postings,
    ) -> Result<()> {
        let mut from = pattern.first();
        let mut ahead: VecDeque<String> = VecDeque::new();
        loop {
            while ahead.front().is_some_and(|t| *t < from) {
                ahead.pop_front();
            }
            if ahead.is_empty() {
                ahead = self.terms_from(snapshot, index, &from).await?;
            }
            let Some(term) = ahead.pop_front() else {
                break;
            };
            let step = pattern.step(&term);
            if step.fits {
                terms.insert(term.as_bytes().to_vec());
                if terms.len() > MAX_PREFIX_TERMS {
                    return Err(too_many_pattern_terms(pattern).into());
                }
                let p = self.postings(snapshot, index, &term).await?;
                let p = p.all()?;
                for (i, (u, ps)) in p.iter().enumerate() {
                    out.push(u, p.words(i), ps);
                }
            }
            match step.next {
                Some(n) => from = n,
                None => break,
            }
        }
        Ok(())
    }

    /// Looks up the postings `query` needs: those of every term of its
    /// words and phrases, and every word starting with one of its
    /// prefixes.
    async fn lookups(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        query: &FtQuery,
    ) -> Result<Lookups<Term>> {
        let needed = Needed::of(index.text(), query);
        let mut out = Lookups::default();
        for t in needed.terms {
            let p = self.postings(snapshot, index, &t).await?;
            out.terms.insert(t, p);
        }
        for (text, forms) in needed.prefixes {
            let mut found = Postings::new();
            let mut terms = HashSet::new();
            for p in forms {
                self.prefix_postings(snapshot, index, &p, &mut terms, &mut found)
                    .await?;
            }
            out.prefixes.insert(text, found.finish());
        }
        for (key, patterns) in needed.patterns {
            let mut found = Postings::new();
            let mut terms = HashSet::new();
            for p in patterns {
                self.pattern_postings(snapshot, index, &p, &mut terms, &mut found)
                    .await?;
            }
            out.patterns.insert(key, found.finish());
        }
        Ok(out)
    }

    /// The units of `index` matching `query` as `snapshot` sees them, best
    /// first by BM25 score (ties in document order), at most `limit`.
    pub async fn search(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        query: &FtQuery,
        limit: usize,
    ) -> Result<Vec<FtHit>> {
        self.search_with(snapshot, index, query, |mut ranked| {
            ranked.truncate(limit);
            ranked
        })
        .await
    }

    /// As [`search`](Self::search), the best `n` units, and after them
    /// every unit that scores the same as the last of them: a caller that
    /// breaks ties in another order, such as by document path, can still
    /// pick its own best `n`. [`search_best_by`](Self::search_best_by)
    /// does that picking itself, and reads fewer labels.
    pub async fn search_best(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        query: &FtQuery,
        n: usize,
    ) -> Result<Vec<FtHit>> {
        self.search_with(snapshot, index, query, |mut ranked| {
            let kept = match n.checked_sub(1).and_then(|i| ranked.get(i)) {
                Some(&(_, last)) => {
                    n + ranked[n..]
                        .iter()
                        .take_while(|(_, s)| s.total_cmp(&last).is_eq())
                        .count()
                }
                None => n.min(ranked.len()),
            };
            ranked.truncate(kept);
            ranked
        })
        .await
    }

    /// As [`search`](Self::search), the best `n` units for a caller that
    /// puts documents in an order of its own, such as by path: only units
    /// of the documents `rank` gives a place, ties in that order (then in
    /// document order). Only the labels of those `n` are read, however
    /// many units tie with the last of them.
    pub async fn search_best_by<K: Ord>(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        query: &FtQuery,
        n: usize,
        rank: impl Fn(u64) -> Option<K>,
    ) -> Result<Vec<FtHit>> {
        self.search_with(snapshot, index, query, |ranked| best_by(ranked, n, rank))
            .await
    }

    /// Ranks the units matching `query`, keeps those `keep` picks from
    /// them (best first), and reads only their labels.
    async fn search_with(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        query: &FtQuery,
        keep: impl FnOnce(Vec<(UnitKey, f64)>) -> Vec<(UnitKey, f64)>,
    ) -> Result<Vec<FtHit>> {
        let lookups = self.lookups(snapshot, index, query).await?;
        let mut leaves = Vec::new();
        let found = combine(index.text(), query, &lookups, &mut leaves)?;
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let (n, words) = self.totals(snapshot, index).await?;
        // The postings hold each unit's number of words, so only the
        // units kept need their labels.
        let ranked = keep(rank(found, &leaves, n, words));
        // Read each document's kept units once, in order.
        let mut keys: Vec<UnitKey> = ranked.iter().map(|(k, _)| *k).collect();
        keys.sort_unstable();
        let mut labels: HashMap<UnitKey, OrdPath> = HashMap::with_capacity(keys.len());
        for group in keys.chunk_by(|a, b| a.0 == b.0) {
            let doc = group[0].0;
            let wanted: Vec<u64> = group.iter().map(|k| k.1).collect();
            let got = self.labels_of(snapshot, index, doc, &wanted).await?;
            labels.extend(group.iter().copied().zip(got));
        }
        let mut hits = Vec::with_capacity(ranked.len());
        for (k, score) in ranked {
            let label = labels
                .remove(&k)
                .ok_or_else(|| corrupt(format!("document {} has no unit {}", k.0, k.1)))?;
            hits.push(FtHit {
                doc: k.0,
                label,
                score,
            });
        }
        Ok(hits)
    }
}

/// One term's postings records as read, decoded only as far as the query
/// needs: a phrase needs only the units its rarer words have.
struct Term {
    /// How long the key prefix of the term's records (index and term) is.
    head: usize,
    /// Documents' own records, and shared records (see `shared`).
    own: Vec<(Vec<u8>, Vec<u8>)>,
    shared: Vec<(Vec<u8>, Vec<u8>)>,
    /// How much the postings take: the bytes of the records, or for
    /// postings given decoded, their number of units. A phrase starts from
    /// its smallest word.
    size: usize,
    /// All the postings, once decoded.
    all: OnceCell<Postings>,
}

impl Term {
    fn read(head: usize, own: Vec<(Vec<u8>, Vec<u8>)>, shared: Vec<(Vec<u8>, Vec<u8>)>) -> Self {
        let size = own.iter().chain(&shared).map(|(_, v)| v.len()).sum();
        Self {
            head,
            own,
            shared,
            size,
            all: OnceCell::new(),
        }
    }

    fn decode(&self, keep: Option<&Postings>) -> Result<Postings> {
        let mut out = match keep {
            // Each position takes a byte or more, and each unit four:
            // room for all of them, so that nothing is moved.
            None => Postings::with_capacity(self.size / 4, self.size),
            Some(_) => Postings::new(),
        };
        let mut ps = Vec::new();
        let mut within = keep.map(Within::new);
        for (k, v) in &self.own {
            let (doc, _) = read_doc(k.get(self.head..).unwrap_or_default())?;
            if let Some(w) = &mut within
                && !w.any_in((doc, 0), (doc, u64::MAX))
            {
                continue;
            }
            decode_own(
                v,
                &mut ps,
                |unit| within.as_mut().is_none_or(|w| w.has((doc, unit))),
                |unit, words, ps| out.push((doc, unit), words, ps),
            )?;
        }
        // The shared records are in order of their own.
        let mut within = keep.map(Within::new);
        for (k, v) in &self.shared {
            if let Some(w) = &mut within {
                // A shared key ends with its last document and unit.
                let (last_doc, rest) = read_doc(k.get(self.head..).unwrap_or_default())?;
                let (last_unit, _) = number::read_key(rest)?;
                if !w.any_in((shared::first_doc(v)?, 0), (last_doc, last_unit)) {
                    continue;
                }
            }
            shared::decode_some(
                v,
                |doc, unit| within.as_mut().is_none_or(|w| w.has((doc, unit))),
                |doc, unit, words, ps| out.push((doc, unit), words, ps),
            )?;
        }
        Ok(out.finish())
    }
}

impl TermPostings for Term {
    type Error = IndexError;

    fn empty() -> Self {
        Self {
            head: 0,
            own: Vec::new(),
            shared: Vec::new(),
            size: 0,
            all: OnceCell::from(Postings::new()),
        }
    }

    fn size(&self) -> usize {
        self.size
    }

    /// Every unit with the term, with its positions.
    fn all(&self) -> Result<&Postings> {
        if let Some(all) = self.all.get() {
            return Ok(all);
        }
        let all = self.decode(None)?;
        Ok(self.all.get_or_init(|| all))
    }

    /// The units with the term that `keep` holds too, with their
    /// positions. Records with none of those units are not decoded.
    fn within(&self, keep: &Postings) -> Result<Postings> {
        match self.all.get() {
            Some(all) => Ok(all.within(keep)),
            None => self.decode(Some(keep)),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn terms_escape_and_split() {
        let mut k = 7u64.to_be_bytes().to_vec();
        put_escaped(&mut k, b"a\0b");
        k.extend_from_slice(&[0, 0]);
        put_doc(&mut k, 300);
        let (t, rest) = split_term(&k[8..]).unwrap();
        assert_eq!(t, b"a\0b");
        assert_eq!(read_doc(rest).unwrap(), (300, &[][..]));
        assert!(split_term(b"ab").is_err());
    }

    #[test]
    fn document_ids_order_like_numbers() {
        let enc = |d: u64| {
            let mut v = Vec::new();
            put_doc(&mut v, d);
            v
        };
        let ds = [0u64, 1, 255, 256, 65_535, 1 << 40, u64::MAX];
        for w in ds.windows(2) {
            assert!(enc(w[0]) < enc(w[1]));
            assert_eq!(read_doc(&enc(w[1])).unwrap().0, w[1]);
        }
    }

    #[test]
    fn records_split_at_the_size_limit() {
        let mut r = UnitRows::new(b"head".to_vec(), true, RECORD_BYTES);
        for i in 0..2000usize {
            r.add(&(i as u32).to_be_bytes(), number::fresh(i), 9);
        }
        assert!(r.out.len() > 1);
        for (_, v) in &r.out {
            assert!(v.len() <= RECORD_BYTES);
        }
    }
}
