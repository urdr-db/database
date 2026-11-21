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
//! - `ft.units`: the label and number of words of every unit.
//! - `ft.stats`: per document, its number of units and words. The totals
//!   over all documents give the averages ranking needs; keeping them per
//!   document means two transactions loading different documents never
//!   write the same record.
//! - `ft.meta`: the fold, analyzer and layout versions the entries were
//!   built with.
//!
//! `docs/storage/fulltext.md` describes the bytes.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::ops::Range;

use urdr_collation::FOLD_VERSION;
use urdr_index::{IndexError, PathIndex, Result};
use urdr_io::Fs;
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_txn::{Database, Snapshot, Txn, VTree, prefix_end};
use urdr_xdm::{NodeKey, TreeSource};

use crate::analysis::{ANALYZER_VERSION, AnalysisConfig, Analyzer, Language};
use crate::build::FullTextBuild;
use crate::def::{FullTextDef, corrupt};
use crate::postings::{Postings, UnitKey, Within, phrases};
use crate::shared;
use crate::unit::{Langs, NameLists, Out, UnitText, Words};

/// How many units records of a document a label lookup reads first
/// (`FullTextIndex::labels_of`).
const FIRST_UNIT_RECORDS: usize = 4;

/// Most bytes of a term in the index. Longer words are cut, on a character
/// boundary, both when indexed and when searched for.
pub const MAX_TERM: usize = 100;

/// Most distinct words a prefix search may expand to.
pub const MAX_PREFIX_TERMS: usize = 10_000;

/// Bytes of postings a [`FullTextBuild`] keeps in memory, by default,
/// before it writes them out. They are kept as varints: the 100 MB
/// dictionary benchmark's take about 27 MB.
pub const BUILD_MEMORY: usize = 64 << 20;

/// Target size of one postings or units record's value.
pub(crate) const RECORD_BYTES: usize = 640;
/// Most positions written in one piece of a postings record.
const PIECE_POSITIONS: usize = 64;
/// Version of the entry layout.
const LAYOUT_VERSION: u32 = 3;
const VERSION_KEY: &[u8] = b"version";

/// BM25 term-frequency saturation.
const K1: f64 = 1.2;
/// BM25 length normalization.
const B: f64 = 0.75;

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

pub(crate) fn varint(b: &[u8], at: &mut usize) -> Result<usize> {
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
fn decode_own(
    v: &[u8],
    ps: &mut Vec<u32>,
    mut want: impl FnMut(u32) -> bool,
    mut f: impl FnMut(u32, u32, &[u32]),
) -> Result<()> {
    let mut unit = 0usize;
    let mut at = 0;
    while at < v.len() {
        // The first piece has the unit number, later ones the gap.
        unit += varint(v, &mut at)?;
        let words =
            u32::try_from(varint(v, &mut at)?).map_err(|_| corrupt("bad full-text unit length"))?;
        let n = varint(v, &mut at)?;
        let unit = u32::try_from(unit).map_err(|_| corrupt("bad unit number"))?;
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
fn read_label(b: &[u8], at: &mut usize, prev: &mut Vec<u8>) -> Result<()> {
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
fn split_term(b: &[u8]) -> Result<(Vec<u8>, &[u8])> {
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

fn read_doc(b: &[u8]) -> Result<(u64, &[u8])> {
    let n = usize::from(*b.first().ok_or_else(|| corrupt("short full-text key"))?);
    if n > 8 || b.len() < 1 + n {
        return Err(corrupt("bad document in full-text key"));
    }
    let mut d = [0u8; 8];
    d[8 - n..].copy_from_slice(&b[1..=n]);
    Ok((u64::from_be_bytes(d), &b[1 + n..]))
}

/// `term` cut to [`MAX_TERM`] bytes on a character boundary.
fn cut_term(term: &str) -> &str {
    if term.len() <= MAX_TERM {
        return term;
    }
    let mut end = MAX_TERM;
    while !term.is_char_boundary(end) {
        end -= 1;
    }
    &term[..end]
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

/// Records whose values are lists of pieces, each starting with a label
/// written against the previous one (the first in full). A new record
/// starts when the next piece would pass the size limit. The first record
/// of a list has the shortest key, the list's prefix; later ones add
/// what keeps them apart.
struct Records {
    out: Vec<(Vec<u8>, Vec<u8>)>,
    prev: Vec<u8>,
}

impl Records {
    fn new() -> Self {
        Self {
            out: Vec::new(),
            prev: Vec::new(),
        }
    }

    /// Adds a piece for `label`: `body` follows the label. `key` gives the
    /// key of a new record, told whether it is the first.
    fn add(&mut self, label: &[u8], body: &[u8], key: impl FnOnce(bool) -> Vec<u8>) {
        let mut piece = Vec::with_capacity(body.len() + 8);
        if let Some((k, v)) = self.out.last_mut() {
            put_label(&self.prev, label, &mut piece);
            piece.extend_from_slice(body);
            let limit = RECORD_BYTES.min(VTree::max_value(k.len()));
            if v.len() + piece.len() <= limit {
                v.extend_from_slice(&piece);
                self.prev.clear();
                self.prev.extend_from_slice(label);
                return;
            }
            piece.clear();
        }
        put_label(&[], label, &mut piece);
        piece.extend_from_slice(body);
        self.out.push((key(self.out.is_empty()), piece));
        self.prev.clear();
        self.prev.extend_from_slice(label);
    }
}

// ---------------------------------------------------------------------------

/// A full-text index ready for use: its ID, definition and analyzers.
#[derive(Clone)]
pub struct FullTextHandle {
    id: u64,
    def: FullTextDef,
    config: AnalysisConfig,
    lists: NameLists,
}

impl fmt::Debug for FullTextHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FullTextHandle")
            .field("id", &self.id)
            .field("def", &self.def)
            .finish_non_exhaustive()
    }
}

impl FullTextHandle {
    /// Prepares index `id` with definition `def`; fails when `def` has no
    /// unit path.
    pub fn new(id: u64, def: FullTextDef) -> Result<Self> {
        def.check()?;
        let config = def.analysis();
        let lists = NameLists::new(&def);
        Ok(Self {
            id,
            def,
            config,
            lists,
        })
    }

    /// The index ID.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The definition.
    pub fn def(&self) -> &FullTextDef {
        &self.def
    }

    /// The analyzers.
    pub fn analysis(&self) -> &AnalysisConfig {
        &self.config
    }

    /// The text and words of unit `node` of `doc`, as the index reads it.
    pub fn read(&self, doc: &StoredDocument, node: NodeKey) -> UnitText {
        self.read_tree(doc, node)
    }

    /// [`read`](Self::read) for a node of any tree.
    pub fn read_tree<T: TreeSource + ?Sized>(&self, tree: &T, node: NodeKey) -> UnitText {
        self.read_with(tree, node, &mut Langs::default())
    }

    /// [`read`](Self::read), remembering the languages of `tree` met in
    /// `langs` for the next unit of the same tree.
    fn read_with<T: TreeSource + ?Sized>(
        &self,
        tree: &T,
        node: NodeKey,
        langs: &mut Langs,
    ) -> UnitText {
        crate::unit::read(tree, node, &self.def, &self.lists, &self.config, langs)
    }

    /// [`read_with`](Self::read_with), giving the words to `out.words`.
    fn read_into<T: TreeSource + ?Sized, W: Words>(
        &self,
        tree: &T,
        node: NodeKey,
        langs: &mut Langs,
        out: &mut Out<W>,
    ) {
        crate::unit::read_into(tree, node, &self.def, &self.lists, &self.config, langs, out);
    }

    /// The term sequences `text` stands for: one per analyzer, without
    /// repeats, so a word is looked up in the search form of every
    /// language the index holds (Latin `caelum` as `celum` too).
    fn forms(&self, text: &str) -> Vec<Vec<(String, bool)>> {
        let mut out: Vec<Vec<(String, bool)>> = Vec::new();
        for l in Language::ALL {
            let a = self.config.analyzer(l);
            let seq: Vec<(String, bool)> = a
                .analyze(text)
                .into_iter()
                .map(|t| (cut_term(&t.term).to_owned(), t.stop))
                .collect();
            if !seq.is_empty() && !out.iter().any(|s| same_terms(s, &seq)) {
                out.push(seq);
            }
        }
        out
    }

    /// The search forms of prefix `text`, without repeats.
    fn prefix_forms(&self, text: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for l in Language::ALL {
            let p = self.config.analyzer(l).normalize(text.trim());
            let p = cut_term(&p).to_owned();
            if !p.is_empty() && !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }

    /// The words of `query` to highlight in a snippet.
    pub fn highlight_terms(&self, query: &FtQuery) -> HighlightTerms {
        let mut out = HighlightTerms::default();
        self.collect_terms(query, &mut out);
        out
    }

    fn collect_terms(&self, query: &FtQuery, out: &mut HighlightTerms) {
        match query {
            FtQuery::Words(text) => {
                for seq in self.forms(text) {
                    out.exact.extend(seq.into_iter().map(|(t, _)| t));
                }
            }
            FtQuery::Prefix(text) => out.prefixes.extend(self.prefix_forms(text)),
            FtQuery::And(qs) | FtQuery::Or(qs) => {
                for q in qs {
                    self.collect_terms(q, out);
                }
            }
            FtQuery::Not(_) => {}
        }
    }
}

fn same_terms(a: &[(String, bool)], b: &[(String, bool)]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0)
}

/// A full-text search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FtQuery {
    /// Words: one word, or a phrase whose words must follow each other.
    Words(String),
    /// Every word starting with this text (`neb*`).
    Prefix(String),
    /// Units matching every part; [`Not`](Self::Not) parts exclude.
    And(Vec<FtQuery>),
    /// Units matching any part.
    Or(Vec<FtQuery>),
    /// Units not matching the part; only inside [`And`](Self::And) with at
    /// least one part that is not a `Not`.
    Not(Box<FtQuery>),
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

/// The words a snippet highlights: exact search forms and prefixes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HighlightTerms {
    /// Search forms highlighted when equal.
    pub exact: BTreeSet<String>,
    /// Search forms highlighted when a word starts with them.
    pub prefixes: Vec<String>,
}

impl HighlightTerms {
    fn matches(&self, term: &str) -> bool {
        self.exact.contains(term) || self.prefixes.iter().any(|p| term.starts_with(p.as_str()))
    }
}

/// A piece of a unit's text around its first matching word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    /// The text.
    pub text: String,
    /// Byte ranges of the matching words in [`text`](Self::text).
    pub highlights: Vec<Range<usize>>,
    /// Whether text before the snippet was left out.
    pub cut_before: bool,
    /// Whether text after the snippet was left out.
    pub cut_after: bool,
}

/// A snippet of about `width` bytes of `unit`, around its first word that
/// `terms` match (the start of the text when none does), with every
/// matching word in it highlighted. Runs of whitespace in the text, such
/// as the indentation of the source, become one space.
pub fn snippet(unit: &UnitText, terms: &HighlightTerms, width: usize) -> Snippet {
    let (text, at) = collapse_whitespace(&unit.text);
    let text = text.as_str();
    let hits: Vec<Range<usize>> = unit
        .tokens
        .iter()
        .filter(|t| terms.matches(&t.term))
        .map(|t| at[t.start]..at[t.end])
        .collect();
    let mut start = hits
        .first()
        .map_or(0, |h| h.start.saturating_sub(width / 3));
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    // Start at a word: after a space, or at the start.
    if start > 0 {
        start = text[..start]
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
    }
    let mut end = (start + width).min(text.len());
    while !text.is_char_boundary(end) {
        end += 1;
    }
    if end < text.len() {
        if let Some(i) = text[start..end].rfind(char::is_whitespace) {
            if i > 0 {
                end = start + i;
            }
        }
    }
    let highlights = hits
        .into_iter()
        .filter(|h| h.start >= start && h.end <= end)
        .map(|h| h.start - start..h.end - start)
        .collect();
    Snippet {
        text: text[start..end].to_owned(),
        highlights,
        cut_before: start > 0,
        cut_after: end < text.len(),
    }
}

/// `text` with every run of whitespace made one space, and leading and
/// trailing whitespace removed; and for each byte offset of `text` (and
/// its end), the offset of the same place in the result.
fn collapse_whitespace(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut at = Vec::with_capacity(text.len() + 1);
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
        } else if space {
            out.push(' ');
            space = false;
        }
        at.extend(std::iter::repeat_n(out.len(), c.len_utf8()));
        if !c.is_whitespace() {
            out.push(c);
        }
    }
    at.push(out.len());
    (out, at)
}

/// The units one part of a query matches.
type Matches = BTreeMap<UnitKey, Matched>;

/// A unit one part of a query matches: its number of words, and how often
/// each leaf (word, phrase or prefix) occurs in it.
#[derive(Debug, Clone, Default)]
struct Matched {
    words: u32,
    leaves: Vec<(usize, u32)>,
}

/// A leaf of a query: how many units it occurs in, and whether it is a
/// stop word, which does not count when ranking.
struct Leaf {
    df: usize,
    stop: bool,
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
    /// Word `term` (already cut to [`MAX_TERM`]) at `position` of the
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
struct DocTerms {
    terms: HashMap<String, Vec<(usize, Vec<u32>)>, foldhash::fast::RandomState>,
    words: Vec<u32>,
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

/// Gives the words of one unit to [`Terms`], counting them.
struct UnitWords<'a, T> {
    terms: &'a mut T,
    unit: usize,
    count: usize,
}

impl<T: Terms> Words for UnitWords<'_, T> {
    fn word(&mut self, _: &Analyzer, term: &str, _: usize, _: usize, position: u32) {
        self.count += 1;
        self.terms.add(self.unit, cut_term(term), position);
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
    let mut units = Records::new();
    let mut total = 0u64;
    let mut unit_prefix = index.id.to_be_bytes().to_vec();
    unit_prefix.extend_from_slice(&doc.doc_id().to_be_bytes());
    let mut langs = Langs::default();
    let mut out = Out::new(UnitWords {
        terms,
        unit: 0,
        count: 0,
    });
    let mut body = Vec::new();
    for (i, label) in labels.iter().enumerate() {
        let node = doc
            .find(label)
            .ok_or_else(|| corrupt(format!("node {label} vanished")))?;
        out.words.unit = i;
        out.words.count = 0;
        index.read_into(doc, node, &mut langs, &mut out);
        let count = out.words.count;
        out.words.terms.unit_done(i, count);
        total += count as u64;
        body.clear();
        put_varint(count, &mut body);
        units.add(label.as_bytes(), &body, |first| {
            let mut k = unit_prefix.clone();
            if !first {
                k.extend_from_slice(label.as_bytes());
            }
            k
        });
    }
    let mut stats = [0u8; 12];
    stats[..4].copy_from_slice(&(labels.len() as u32).to_le_bytes());
    stats[4..].copy_from_slice(&total.to_le_bytes());
    Ok(DocRecords {
        units: units.out,
        stats,
    })
}

/// The full-text indexes of one database.
pub struct FullTextIndex<F: Fs + Clone> {
    db: Database<F>,
    post: VTree,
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
        let labels = paths.nodes_matching(doc, &index.def.units).await?;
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
            let mut recs: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
            let mut prev_unit = 0usize;
            for (i, positions) in list {
                let unit_words = words.get(i).copied().unwrap_or(0) as usize;
                for piece in positions.chunks(PIECE_POSITIONS) {
                    let mut body = Vec::new();
                    put_varint(unit_words, &mut body);
                    put_varint(piece.len(), &mut body);
                    let mut prev = 0u32;
                    for &p in piece {
                        put_varint((p - prev) as usize, &mut body);
                        prev = p;
                    }
                    // A piece starts with its unit number: the gap from the
                    // previous piece's, or the number itself in a record's
                    // first piece.
                    if let Some((k, v)) = recs.last_mut() {
                        let mut gap = Vec::with_capacity(2);
                        put_varint(i - prev_unit, &mut gap);
                        let limit = RECORD_BYTES.min(VTree::max_value(k.len()));
                        if v.len() + gap.len() + body.len() <= limit {
                            v.extend_from_slice(&gap);
                            v.extend_from_slice(&body);
                            prev_unit = i;
                            continue;
                        }
                    }
                    let mut k = prefix.clone();
                    if !recs.is_empty() {
                        // The unit and first position: unique, and in
                        // order.
                        put_doc(&mut k, i as u64);
                        put_doc(&mut k, u64::from(piece[0]));
                    }
                    let mut v = Vec::with_capacity(body.len() + 2);
                    put_varint(i, &mut v);
                    v.extend_from_slice(&body);
                    recs.push((k, v));
                    prev_unit = i;
                }
            }
            post.extend(recs);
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
    /// entries are computed again and their keys deleted.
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
        let e = self.entries_of(index, paths, doc).await?;
        let mut doc_enc = Vec::new();
        put_doc(&mut doc_enc, doc.doc_id());
        for (k, _) in &e.post {
            let gone = self.post.delete(txn, k).await?;
            // A term's first record has the shortest key. When it is not
            // there, the document's postings of the term were packed into
            // shared records.
            if !gone {
                let (_, rest) = read_doc(k)?;
                let (_, after) = split_term(rest)?;
                if after == &doc_enc[..] {
                    let term = &k[..k.len() - after.len()];
                    self.remove_shared(txn, term, doc.doc_id()).await?;
                }
            }
        }
        for (k, _) in &e.units {
            self.units.delete(txn, k).await?;
        }
        Ok(())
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
        wanted: &[u32],
    ) -> Result<Vec<OrdPath>> {
        let prefix = doc_key(index.id, doc);
        let end = prefix_end(&prefix);
        let mut from = prefix.to_vec();
        let mut batch = FIRST_UNIT_RECORDS;
        let mut out = Vec::with_capacity(wanted.len());
        let mut next = wanted.iter().copied().peekable();
        let mut unit = 0u32;
        'records: while next.peek().is_some() {
            let records = self
                .units
                .range_limit(&self.db, snapshot, &from, end.as_deref(), batch)
                .await?;
            for (_, v) in &records {
                let mut prev = Vec::new();
                let mut at = 0;
                while at < v.len() {
                    let Some(&want) = next.peek() else {
                        break 'records;
                    };
                    read_label(v, &mut at, &mut prev)?;
                    varint(v, &mut at)?;
                    if unit == want {
                        out.push(label_of(&prev)?);
                        next.next();
                    }
                    unit = unit
                        .checked_add(1)
                        .ok_or_else(|| corrupt("too many units"))?;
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
                return Err(too_many(prefix));
            }
        }
        Self::decode_postings(&records, out)?;
        Self::decode_shared(&packed, out)
    }

    /// Looks up the postings `query` needs: those of every term of its
    /// words and phrases, and every word starting with one of its
    /// prefixes.
    async fn lookups(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        query: &FtQuery,
    ) -> Result<Lookups> {
        let mut needed = Needed::default();
        needed.collect(index, query);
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
        let found = combine(index, query, &lookups, &mut leaves)?;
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
            let wanted: Vec<u32> = group.iter().map(|k| k.1).collect();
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

impl FullTextHandle {
    /// Analyzers for searching nodes directly, without an index
    /// ([`search_units`](Self::search_units)): units are read and
    /// analyzed as `def` says, and its unit paths are not used.
    pub fn unindexed(def: FullTextDef) -> Self {
        let config = def.analysis();
        let lists = NameLists::new(&def);
        Self {
            id: 0,
            def,
            config,
            lists,
        }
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
        let mut all: BTreeMap<String, BTreeMap<UnitKey, Vec<u32>>> = BTreeMap::new();
        let mut words = 0u64;
        for (i, u) in units.iter().enumerate() {
            let key = (0, u32::try_from(i).unwrap_or(u32::MAX));
            words += u.tokens.len() as u64;
            for t in &u.tokens {
                all.entry(cut_term(&t.term).to_owned())
                    .or_default()
                    .entry(key)
                    .or_default()
                    .push(t.position);
            }
        }
        let unit_words = |u: &UnitKey| {
            units
                .get(u.1 as usize)
                .map_or(0, |u| u32::try_from(u.tokens.len()).unwrap_or(u32::MAX))
        };
        let mut needed = Needed::default();
        needed.collect(self, query);
        let mut lookups = Lookups::default();
        for t in needed.terms {
            let mut p = Postings::new();
            for (u, ps) in all.get(&t).into_iter().flatten() {
                p.push(*u, unit_words(u), ps);
            }
            lookups.terms.insert(t, Term::decoded(p));
        }
        for (text, forms) in needed.prefixes {
            let mut found = Postings::new();
            let mut terms = HashSet::new();
            for p in forms {
                for (t, ps) in all
                    .range(p.clone()..)
                    .take_while(|(t, _)| t.starts_with(&p))
                {
                    terms.insert(t.as_bytes().to_vec());
                    if terms.len() > MAX_PREFIX_TERMS {
                        return Err(too_many(&p));
                    }
                    for (u, positions) in ps {
                        found.push(*u, unit_words(u), positions);
                    }
                }
            }
            lookups.prefixes.insert(text, found.finish());
        }
        let mut leaves = Vec::new();
        let found = combine(self, query, &lookups, &mut leaves)?;
        let ranked = rank(found, &leaves, units.len() as u64, words);
        Ok(ranked
            .into_iter()
            .map(|((_, i), s)| (i as usize, s))
            .collect())
    }
}

/// What a query looks up: the terms of its words and phrases, and the
/// search forms of each prefix, by the prefix's text.
#[derive(Default)]
struct Needed {
    terms: BTreeSet<String>,
    prefixes: BTreeMap<String, Vec<String>>,
}

impl Needed {
    fn collect(&mut self, index: &FullTextHandle, query: &FtQuery) {
        match query {
            FtQuery::Words(text) => {
                for seq in index.forms(text) {
                    self.terms.extend(seq.into_iter().map(|(t, _)| t));
                }
            }
            FtQuery::Prefix(text) => {
                self.prefixes
                    .entry(text.clone())
                    .or_insert_with(|| index.prefix_forms(text));
            }
            FtQuery::And(parts) | FtQuery::Or(parts) => {
                for p in parts {
                    self.collect(index, p);
                }
            }
            FtQuery::Not(inner) => self.collect(index, inner),
        }
    }
}

/// The postings of one query: each term's, and for each prefix (by its
/// text) every unit with a word starting with it, with those words'
/// positions.
#[derive(Default)]
struct Lookups {
    terms: HashMap<String, Term>,
    prefixes: HashMap<String, Postings>,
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

    fn decoded(postings: Postings) -> Self {
        Self {
            head: 0,
            own: Vec::new(),
            shared: Vec::new(),
            size: postings.len(),
            all: OnceCell::from(postings),
        }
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
                && !w.any_in((doc, 0), (doc, u32::MAX))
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
                let (last_unit, _) = read_doc(rest)?;
                let last_unit = u32::try_from(last_unit).map_err(|_| corrupt("bad unit number"))?;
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

fn too_many(prefix: &str) -> IndexError {
    IndexError::Definition(format!(
        "`{prefix}*` matches more than {MAX_PREFIX_TERMS} words"
    ))
}

/// Evaluates `query` on looked-up postings, adding its leaves to
/// `leaves`.
fn combine(
    index: &FullTextHandle,
    query: &FtQuery,
    lookups: &Lookups,
    leaves: &mut Vec<Leaf>,
) -> Result<Matches> {
    let none = Postings::new();
    let no_term = Term::decoded(Postings::new());
    match query {
        FtQuery::Words(text) => {
            // Per unit: how often the words occur, and its number of words.
            let mut units: BTreeMap<UnitKey, (u32, u32)> = BTreeMap::new();
            let mut stop = true;
            for seq in index.forms(text) {
                stop &= seq.len() == 1 && seq[0].1;
                let terms: Vec<&Term> = seq
                    .iter()
                    .map(|(t, _)| lookups.terms.get(t).unwrap_or(&no_term))
                    .collect();
                let mut add = |unit, words, tf| units.entry(unit).or_insert((0, words)).0 += tf;
                match terms.as_slice() {
                    [word] => {
                        let word = word.all()?;
                        for (i, (unit, ps)) in word.iter().enumerate() {
                            if !ps.is_empty() {
                                add(unit, word.words(i), ps.len() as u32);
                            }
                        }
                    }
                    _ => {
                        // From the smallest word on, each word's postings
                        // only in the units of the one before.
                        let mut order: Vec<usize> = (0..terms.len()).collect();
                        order.sort_by_key(|&w| terms[w].size);
                        // A word the phrase has twice is decoded once.
                        let smallest = terms[order[0]].all()?;
                        let mut narrowed: Vec<Option<Postings>> = Vec::with_capacity(order.len());
                        for &w in &order[1..] {
                            if std::ptr::eq(terms[w], terms[order[0]]) {
                                narrowed.push(None);
                                continue;
                            }
                            let keep = narrowed.iter().rev().flatten().next().unwrap_or(smallest);
                            let p = terms[w].within(keep)?;
                            narrowed.push(Some(p));
                        }
                        let mut place = vec![0; terms.len()];
                        for (i, &w) in order.iter().enumerate() {
                            place[w] = i;
                        }
                        let lists: Vec<&Postings> = place
                            .iter()
                            .map(
                                |&i| match i.checked_sub(1).and_then(|i| narrowed[i].as_ref()) {
                                    Some(p) => p,
                                    None => smallest,
                                },
                            )
                            .collect();
                        phrases(&lists, add);
                    }
                }
            }
            Ok(leaf(leaves, units, stop))
        }
        FtQuery::Prefix(text) => {
            let found = lookups.prefixes.get(text).unwrap_or(&none);
            let units = found
                .iter()
                .enumerate()
                .map(|(i, (u, ps))| (u, (ps.len() as u32, found.words(i))))
                .collect();
            Ok(leaf(leaves, units, false))
        }
        FtQuery::Or(parts) => {
            let mut out = Matches::new();
            for p in parts {
                if matches!(p, FtQuery::Not(_)) {
                    return Err(not_alone());
                }
                for (u, m) in combine(index, p, lookups, leaves)? {
                    let words = m.words;
                    out.entry(u)
                        .or_insert_with(|| Matched {
                            words,
                            leaves: Vec::new(),
                        })
                        .leaves
                        .extend(m.leaves);
                }
            }
            Ok(out)
        }
        FtQuery::And(parts) => {
            let mut out: Option<Matches> = None;
            let mut excluded: BTreeSet<UnitKey> = BTreeSet::new();
            for p in parts {
                if let FtQuery::Not(inner) = p {
                    let m = combine(index, inner, lookups, leaves)?;
                    excluded.extend(m.into_keys());
                    continue;
                }
                let m = combine(index, p, lookups, leaves)?;
                out = Some(match out {
                    None => m,
                    Some(mut acc) => {
                        acc.retain(|u, _| m.contains_key(u));
                        for (u, m) in m {
                            if let Some(a) = acc.get_mut(&u) {
                                a.leaves.extend(m.leaves);
                            }
                        }
                        acc
                    }
                });
            }
            let mut out = out.ok_or_else(not_alone)?;
            out.retain(|u, _| !excluded.contains(u));
            Ok(out)
        }
        FtQuery::Not(_) => Err(not_alone()),
    }
}

/// Scores the units `found` by BM25 among `n` units of `words` words in
/// all: best first, ties in unit order.
fn rank(found: Matches, leaves: &[Leaf], n: u64, words: u64) -> Vec<(UnitKey, f64)> {
    let n = n.max(1) as f64;
    let avgdl = (words as f64 / n).max(1.0);
    let idf: Vec<f64> = leaves
        .iter()
        .map(|l| {
            let df = l.df as f64;
            (1.0 + (n - df + 0.5) / (df + 0.5)).ln()
        })
        .collect();
    let mut out = Vec::with_capacity(found.len());
    for (unit, m) in found {
        let dl = f64::from(m.words);
        let mut score = 0.0;
        for (leaf, tf) in m.leaves {
            if leaves[leaf].stop {
                continue;
            }
            let tf = f64::from(tf);
            score += idf[leaf] * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * dl / avgdl));
        }
        out.push((unit, score));
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// The best `n` of the units `ranked` (best first, ties in unit order) in
/// documents that `rank` gives a place, ties in the order of those places
/// and then in unit order: the ones that sorting every such unit so and
/// taking the first `n` would give, found by looking only at the units
/// down to the `n`th one's score.
fn best_by<K: Ord>(
    ranked: Vec<(UnitKey, f64)>,
    n: usize,
    rank: impl Fn(u64) -> Option<K>,
) -> Vec<(UnitKey, f64)> {
    let mut out: Vec<(K, UnitKey, f64)> = Vec::new();
    if n == 0 {
        return Vec::new();
    }
    let mut last: Option<f64> = None;
    for (unit, score) in ranked {
        if last.is_some_and(|l| score.total_cmp(&l).is_ne()) {
            break;
        }
        let Some(place) = rank(unit.0) else {
            continue;
        };
        out.push((place, unit, score));
        if out.len() == n {
            last = Some(score);
        }
    }
    out.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    out.truncate(n);
    out.into_iter()
        .map(|(_, unit, score)| (unit, score))
        .collect()
}

fn not_alone() -> IndexError {
    IndexError::Definition("NOT needs a part to subtract from, joined with AND".into())
}

/// Registers a leaf matching `units` (each with how often the leaf occurs
/// in it and its number of words) and returns its matches.
fn leaf(leaves: &mut Vec<Leaf>, units: BTreeMap<UnitKey, (u32, u32)>, stop: bool) -> Matches {
    let i = leaves.len();
    leaves.push(Leaf {
        df: units.len(),
        stop,
    });
    units
        .into_iter()
        .map(|(u, (tf, words))| {
            let m = Matched {
                words,
                leaves: vec![(i, tf)],
            };
            (u, m)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    proptest::proptest! {
        /// The best units by another document order are those sorting
        /// every unit of a known document in that order would put first.
        #[test]
        fn best_by_another_order_matches_sorting_everything(
            units in proptest::collection::btree_map((0u64..12, 0u32..5), 0u8..4, 0..40),
            n in 0usize..12,
        ) {
            // Documents 3, 6 and 9 are unknown; the others sort backwards.
            let rank = |doc: u64| (doc % 3 != 0 || doc == 0).then_some(u64::MAX - doc);
            let mut ranked: Vec<(UnitKey, f64)> =
                units.iter().map(|(&u, &s)| (u, f64::from(s))).collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            let mut want: Vec<(UnitKey, f64)> =
                ranked.iter().copied().filter(|(u, _)| rank(u.0).is_some()).collect();
            want.sort_by(|a, b| {
                b.1.total_cmp(&a.1)
                    .then_with(|| rank(a.0.0).cmp(&rank(b.0.0)))
                    .then_with(|| a.0.cmp(&b.0))
            });
            want.truncate(n);
            proptest::prop_assert_eq!(best_by(ranked, n, rank), want);
        }
    }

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
    fn long_terms_are_cut_on_a_character_boundary() {
        let t = "č".repeat(80);
        let c = cut_term(&t);
        assert!(c.len() <= MAX_TERM && c.len() >= MAX_TERM - 1);
        assert!(t.starts_with(c));
    }

    #[test]
    fn records_split_at_the_size_limit() {
        let mut r = Records::new();
        for i in 0..200u32 {
            let label = [1, (i / 256) as u8, i as u8];
            r.add(&label, &[0; 20], |_| label.to_vec());
        }
        assert!(r.out.len() > 1);
        for (_, v) in &r.out {
            assert!(v.len() <= RECORD_BYTES);
        }
    }

    #[test]
    fn snippets_start_at_a_word_and_highlight_matches() {
        let a = crate::Analyzer::new(Language::English);
        let text = "one two three four five six seven eight nine ten eleven twelve";
        let unit = UnitText {
            text: text.into(),
            tokens: a.analyze(text),
        };
        let mut terms = HighlightTerms::default();
        terms.exact.insert("nine".into());
        let s = snippet(&unit, &terms, 24);
        assert!(s.cut_before && s.cut_after);
        assert_eq!(s.highlights.len(), 1);
        assert_eq!(&s.text[s.highlights[0].clone()], "nine");
        assert!(!s.text.starts_with(' '));
    }

    #[test]
    fn snippets_collapse_whitespace() {
        let a = crate::Analyzer::new(Language::Czech);
        let text = "\n\t\t (měsíc,\n\t\t\t hvězda) \n\t vychází\n";
        let unit = UnitText {
            text: text.into(),
            tokens: a.analyze(text),
        };
        let mut terms = HighlightTerms::default();
        terms.exact.insert("hvezda".into());
        let s = snippet(&unit, &terms, 100);
        assert_eq!(s.text, "(měsíc, hvězda) vychází");
        assert_eq!(&s.text[s.highlights[0].clone()], "hvězda");
        assert_eq!(s.highlights.len(), 1);
        assert!(!s.cut_before && !s.cut_after);
    }

    proptest::proptest! {
        #[test]
        fn snippets_never_split_a_character(
            words in proptest::collection::vec("[a-zčřžě\u{3000}\u{a0} ]{0,8}", 0..30),
            pick in 0usize..30,
            width in 0usize..60,
        ) {
            let text = words.join(" ");
            let a = crate::Analyzer::new(Language::Czech);
            let unit = UnitText { tokens: a.analyze(&text), text };
            let mut terms = HighlightTerms::default();
            if let Some(t) = unit.tokens.get(pick) {
                terms.exact.insert(t.term.clone());
            }
            let s = snippet(&unit, &terms, width);
            let collapsed = unit.text.split_whitespace().collect::<Vec<_>>().join(" ");
            proptest::prop_assert!(collapsed.contains(&s.text));
            for h in &s.highlights {
                let word = s.text.get(h.clone());
                proptest::prop_assert!(word.is_some_and(|w| !w.is_empty() && !w.contains(char::is_whitespace)));
            }
        }
    }
}
