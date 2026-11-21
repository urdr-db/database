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
//!   with its word positions, until the record is about 640 bytes.
//! - `ft.shared`, postings of many documents per record, made by
//!   [`FullTextIndex::pack`] before compaction and by
//!   [`FullTextIndex::build`] (see `shared`).
//! - `ft.units`: the number of words of every unit, for ranking.
//! - `ft.stats`: per document, its number of units and words. The totals
//!   over all documents give the averages ranking needs; keeping them per
//!   document means two transactions loading different documents never
//!   write the same record.
//! - `ft.meta`: the fold, analyzer and layout versions the entries were
//!   built with.
//!
//! `docs/storage/fulltext.md` describes the bytes.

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
use crate::def::{FullTextDef, corrupt};
use crate::shared;
use crate::unit::{Langs, NameLists, Out, UnitText, Words};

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
const LAYOUT_VERSION: u32 = 2;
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
fn term_key(id: u64, term: &str) -> Vec<u8> {
    let mut k = post_id(id);
    put_escaped(&mut k, cut_term(term).as_bytes());
    k.extend_from_slice(&[0, 0]);
    k
}

fn doc_key(id: u64, doc: u64) -> [u8; 16] {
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

/// Bytes of memory a term's entry in a [`FullTextBuild`] takes besides its
/// postings, roughly: the map's slot and the term's and buffer's headers.
const BUILD_TERM_BYTES: usize = 96;

/// Documents being added to a full-text index at once, from
/// [`FullTextIndex::build`].
///
/// Each document's units and stats records are written as it is added;
/// its postings are kept, per term, until the kept postings take the
/// build's memory or the build finishes. Then each term's postings are
/// written in shared records (decision `fulltext-shared-records`), terms
/// in key order. Documents must come in increasing ID order: a term's
/// shared records then hold increasing documents, as packing leaves
/// them, even when one term's postings are written in several batches.
/// Everything is written in the transaction passed to each call, so
/// aborting it leaves the index as it was.
pub struct FullTextBuild<'a, F: Fs + Clone> {
    fulltext: &'a FullTextIndex<F>,
    index: &'a FullTextHandle,
    memory: usize,
    /// Per term, its kept postings.
    terms: HashMap<String, Kept, foldhash::fast::RandomState>,
    /// About how much memory `terms` takes.
    bytes: usize,
    last_doc: Option<u64>,
}

/// One term's postings kept by a [`FullTextBuild`], as varints: for each
/// unit its document and number, then its positions, each as the gap
/// from the one before (the first plus one), so none is 0; a 0 ends the
/// unit's positions when another unit follows. Words are added one at a
/// time, so how many positions a unit has is not known when its first
/// is written.
#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    /// The document, unit and position of the last word added.
    last: Option<(u64, usize, u32)>,
}

impl Kept {
    fn add(&mut self, doc: u64, unit: usize, position: u32) {
        let gap = match self.last {
            Some((d, u, p)) if d == doc && u == unit => {
                if position <= p {
                    // Positions in a unit only grow; one cannot repeat.
                    return;
                }
                position - p
            }
            last => {
                if last.is_some() {
                    self.bytes.push(0);
                }
                put_varint(doc as usize, &mut self.bytes);
                put_varint(unit, &mut self.bytes);
                position.saturating_add(1)
            }
        };
        put_varint(gap as usize, &mut self.bytes);
        self.last = Some((doc, unit, position));
    }

    /// The postings, in the order added.
    fn postings(&self) -> Result<Vec<shared::Posting>> {
        let b = &self.bytes;
        let bad = || corrupt("bad kept full-text postings");
        let mut out: Vec<shared::Posting> = Vec::new();
        let mut at = 0;
        while at < b.len() {
            let doc = varint(b, &mut at)? as u64;
            let unit = u32::try_from(varint(b, &mut at)?).map_err(|_| bad())?;
            let mut positions = Vec::new();
            let mut next = 0u32;
            while at < b.len() {
                let gap = u32::try_from(varint(b, &mut at)?).map_err(|_| bad())?;
                if gap == 0 {
                    break;
                }
                let p = next.checked_add(gap - 1).ok_or_else(bad)?;
                positions.push(p);
                next = p.checked_add(1).ok_or_else(bad)?;
            }
            out.push((doc, unit, positions));
        }
        Ok(out)
    }
}

/// Gives the words of one document to a [`FullTextBuild`]'s terms.
struct BuildTerms<'a> {
    terms: &'a mut HashMap<String, Kept, foldhash::fast::RandomState>,
    bytes: &'a mut usize,
    doc: u64,
}

impl Terms for BuildTerms<'_> {
    fn add(&mut self, unit: usize, term: &str, position: u32) {
        let kept = match self.terms.get_mut(term) {
            Some(kept) => kept,
            None => {
                *self.bytes += term.len() + BUILD_TERM_BYTES;
                self.terms.entry(term.to_owned()).or_default()
            }
        };
        let before = kept.bytes.len();
        kept.add(self.doc, unit, position);
        *self.bytes += kept.bytes.len() - before;
    }
}

impl<F: Fs + Clone> fmt::Debug for FullTextBuild<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FullTextBuild")
            .field("terms", &self.terms.len())
            .field("bytes", &self.bytes)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> FullTextBuild<'_, F> {
    /// Adds the units of `doc`, in `txn`.
    ///
    /// # Errors
    /// A document whose ID is not above every one added before, or
    /// storage errors.
    pub async fn add(
        &mut self,
        txn: &Txn<F>,
        paths: &PathIndex<F>,
        doc: &StoredDocument,
    ) -> Result<()> {
        let id = doc.doc_id();
        if self.last_doc.is_some_and(|d| d >= id) {
            return Err(corrupt("documents added to a full-text build out of order"));
        }
        if usize::try_from(id).is_err() {
            return Err(corrupt("document ID too large"));
        }
        self.last_doc = Some(id);
        let fulltext = self.fulltext;
        let mut terms = BuildTerms {
            terms: &mut self.terms,
            bytes: &mut self.bytes,
            doc: id,
        };
        let DocRecords { units, stats } =
            fulltext.text_of(self.index, paths, doc, &mut terms).await?;
        for (k, v) in &units {
            fulltext.units.put(txn, k, v).await?;
        }
        fulltext
            .stats
            .put(txn, &doc_key(self.index.id, id), &stats)
            .await?;
        if self.bytes >= self.memory {
            self.write(txn).await?;
        }
        Ok(())
    }

    /// Writes the postings still kept, in `txn`.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn finish(mut self, txn: &Txn<F>) -> Result<()> {
        self.write(txn).await
    }

    /// Writes the kept postings in shared records, terms in key order, and
    /// forgets them.
    async fn write(&mut self, txn: &Txn<F>) -> Result<()> {
        let mut terms: Vec<(Vec<u8>, Kept)> = self
            .terms
            .drain()
            .map(|(term, kept)| (term_key(self.index.id, &term), kept))
            .collect();
        self.bytes = 0;
        terms.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (prefix, kept) in terms {
            for (k, v) in shared::encode(&prefix, &kept.postings()?) {
                self.fulltext.shared.put(txn, &k, &v).await?;
            }
        }
        Ok(())
    }
}

/// A full-text index ready for use: its ID, definition and analyzers.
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

/// A unit: document and the unit's number in it (its place in document
/// order among the document's units).
type UnitKey = (u64, u32);
/// The units one part of a query matches, each with how often each leaf
/// (word, phrase or prefix) occurs in it.
type Matches = BTreeMap<UnitKey, Vec<(usize, u32)>>;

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
trait Terms {
    /// Word `term` (already cut to [`MAX_TERM`]) at `position` of the
    /// document's unit number `unit`.
    fn add(&mut self, unit: usize, term: &str, position: u32);
}

/// Each term of one document with the units it is in, by number, each
/// with its word positions, units in document order.
#[derive(Default)]
struct DocTerms(HashMap<String, Vec<(usize, Vec<u32>)>, foldhash::fast::RandomState>);

impl Terms for DocTerms {
    fn add(&mut self, unit: usize, term: &str, position: u32) {
        let list = match self.0.get_mut(term) {
            Some(list) => list,
            None => self.0.entry(term.to_owned()).or_default(),
        };
        match list.last_mut() {
            Some((u, ps)) if *u == unit => ps.push(position),
            _ => list.push((unit, vec![position])),
        }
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
struct DocRecords {
    units: Vec<(Vec<u8>, Vec<u8>)>,
    stats: [u8; 12],
}

/// The full-text indexes of one database.
pub struct FullTextIndex<F: Fs + Clone> {
    db: Database<F>,
    post: VTree,
    /// Postings of many documents per record, made by
    /// [`pack`](FullTextIndex::pack) and [`build`](FullTextIndex::build).
    shared: VTree,
    units: VTree,
    stats: VTree,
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
        let id = index.id;
        let labels = paths.nodes_matching(doc, &index.def.units).await?;
        let mut units = Records::new();
        let mut total = 0u64;
        let mut unit_prefix = id.to_be_bytes().to_vec();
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
        // In term order, so the records are written in key order.
        let mut terms: Vec<_> = terms.0.into_iter().collect();
        terms.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (term, list) in terms {
            let mut prefix = term_key(id, &term);
            put_doc(&mut prefix, doc.doc_id());
            let mut recs: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
            let mut prev_unit = 0usize;
            for (i, positions) in list {
                for piece in positions.chunks(PIECE_POSITIONS) {
                    let mut body = Vec::new();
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
    /// bytes, then written out. See [`FullTextBuild`].
    pub fn build<'a>(&'a self, index: &'a FullTextHandle, memory: usize) -> FullTextBuild<'a, F> {
        FullTextBuild {
            fulltext: self,
            index,
            memory,
            terms: HashMap::default(),
            bytes: 0,
            last_doc: None,
        }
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

    /// The label and word count of units `wanted` of `doc`, numbers in
    /// increasing order, in that order. Only their labels are built, and
    /// the records after the last one are not decoded: a document with a
    /// hit in a few of its thousands of units pays for those few.
    async fn some_units_of(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        doc: u64,
        wanted: &[u32],
    ) -> Result<Vec<(OrdPath, u32)>> {
        let prefix = doc_key(index.id, doc);
        let mut out = Vec::with_capacity(wanted.len());
        let mut next = wanted.iter().copied().peekable();
        let mut unit = 0u32;
        'records: for (_, v) in self.units.prefix(&self.db, snapshot, &prefix).await? {
            let mut prev = Vec::new();
            let mut at = 0;
            while at < v.len() {
                let Some(&want) = next.peek() else {
                    break 'records;
                };
                read_label(&v, &mut at, &mut prev)?;
                let len = varint(&v, &mut at)?;
                if unit == want {
                    out.push((label_of(&prev)?, len as u32));
                    next.next();
                }
                unit = unit
                    .checked_add(1)
                    .ok_or_else(|| corrupt("too many units"))?;
            }
        }
        if let Some(missing) = next.peek() {
            return Err(corrupt(format!("document {doc} has no unit {missing}")));
        }
        Ok(out)
    }

    /// Decodes postings records into `out`: unit → positions.
    fn decode_postings(
        records: &[(Vec<u8>, Vec<u8>)],
        out: &mut BTreeMap<UnitKey, Vec<u32>>,
    ) -> Result<()> {
        for (k, v) in records {
            let (_, rest) = read_doc(k)?;
            let (_, rest) = split_term(rest)?;
            let (doc, _) = read_doc(rest)?;
            let mut unit = 0usize;
            let mut at = 0;
            while at < v.len() {
                // The first piece has the unit number, later ones the gap.
                unit += varint(v, &mut at)?;
                let n = varint(v, &mut at)?;
                let unit32 = u32::try_from(unit).map_err(|_| corrupt("bad unit number"))?;
                let ps = out.entry((doc, unit32)).or_default();
                let mut p = 0u32;
                for _ in 0..n {
                    p = p
                        .checked_add(varint(v, &mut at)? as u32)
                        .ok_or_else(|| corrupt("full-text position overflows"))?;
                    ps.push(p);
                }
            }
        }
        Ok(())
    }

    /// Decodes shared records into `out`: unit → positions.
    fn decode_shared(
        records: &[(Vec<u8>, Vec<u8>)],
        out: &mut BTreeMap<UnitKey, Vec<u32>>,
    ) -> Result<()> {
        for (_, v) in records {
            shared::decode(v, |d, u, ps| out.entry((d, u)).or_default().extend(ps))?;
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
                shared::decode(v, |d, u, ps| {
                    if d != doc {
                        kept.push((d, u, ps));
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
            let mut all: BTreeMap<UnitKey, Vec<u32>> = BTreeMap::new();
            Self::decode_postings(&own, &mut all)?;
            Self::decode_shared(&old, &mut all)?;
            for (k, _) in &own {
                self.post.delete(txn, k).await?;
            }
            for (k, _) in &old {
                self.shared.delete(txn, k).await?;
            }
            let postings: Vec<shared::Posting> =
                all.into_iter().map(|((d, u), ps)| (d, u, ps)).collect();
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

    /// Every unit containing `term`, with its positions in order.
    async fn postings(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        term: &str,
    ) -> Result<BTreeMap<UnitKey, Vec<u32>>> {
        let prefix = term_key(index.id, term);
        let records = self.post.prefix(&self.db, snapshot, &prefix).await?;
        let mut out = BTreeMap::new();
        Self::decode_postings(&records, &mut out)?;
        let records = self.shared.prefix(&self.db, snapshot, &prefix).await?;
        Self::decode_shared(&records, &mut out)?;
        Ok(out)
    }

    /// Every unit containing a word that starts with `prefix`, with how
    /// often such words occur in it.
    async fn prefix_postings(
        &self,
        snapshot: &Snapshot,
        index: &FullTextHandle,
        prefix: &str,
        terms: &mut HashSet<Vec<u8>>,
        out: &mut BTreeMap<UnitKey, Vec<u32>>,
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
            let mut found = BTreeMap::new();
            let mut terms = HashSet::new();
            for p in forms {
                let mut one = BTreeMap::new();
                self.prefix_postings(snapshot, index, &p, &mut terms, &mut one)
                    .await?;
                merge_positions(&mut found, one);
            }
            out.prefixes.insert(text, found);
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
        let lookups = self.lookups(snapshot, index, query).await?;
        let mut leaves = Vec::new();
        let found = combine(index, query, &lookups, &mut leaves)?;
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let (n, words) = self.totals(snapshot, index).await?;
        // Units come grouped by document, in order: read each document's
        // matched units once, and only those.
        let mut units: HashMap<UnitKey, (OrdPath, u32)> = HashMap::with_capacity(found.len());
        let keys: Vec<UnitKey> = found.keys().copied().collect();
        for group in keys.chunk_by(|a, b| a.0 == b.0) {
            let doc = group[0].0;
            let wanted: Vec<u32> = group.iter().map(|k| k.1).collect();
            let got = self.some_units_of(snapshot, index, doc, &wanted).await?;
            units.extend(group.iter().copied().zip(got));
        }
        let unit = |k: &UnitKey| {
            units
                .get(k)
                .ok_or_else(|| corrupt(format!("document {} has no unit {}", k.0, k.1)))
        };
        let ranked = rank(found, &leaves, n, words, |k| Ok(unit(k)?.1))?;
        let mut hits = Vec::with_capacity(ranked.len().min(limit));
        for (k, score) in ranked.into_iter().take(limit) {
            hits.push(FtHit {
                doc: k.0,
                label: unit(&k)?.0.clone(),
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
        let mut needed = Needed::default();
        needed.collect(self, query);
        let mut lookups = Lookups::default();
        for t in needed.terms {
            let p = all.get(&t).cloned().unwrap_or_default();
            lookups.terms.insert(t, p);
        }
        for (text, forms) in needed.prefixes {
            let mut found = BTreeMap::new();
            let mut terms = HashSet::new();
            for p in forms {
                let mut one: BTreeMap<UnitKey, Vec<u32>> = BTreeMap::new();
                for (t, ps) in all
                    .range(p.clone()..)
                    .take_while(|(t, _)| t.starts_with(&p))
                {
                    terms.insert(t.as_bytes().to_vec());
                    if terms.len() > MAX_PREFIX_TERMS {
                        return Err(too_many(&p));
                    }
                    for (u, positions) in ps {
                        one.entry(*u).or_default().extend(positions);
                    }
                }
                for ps in one.values_mut() {
                    ps.sort_unstable();
                }
                merge_positions(&mut found, one);
            }
            lookups.prefixes.insert(text, found);
        }
        let mut leaves = Vec::new();
        let found = combine(self, query, &lookups, &mut leaves)?;
        let ranked = rank(found, &leaves, units.len() as u64, words, |&(_, i)| {
            Ok(units.get(i as usize).map_or(0, |u| u.tokens.len() as u32))
        })?;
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
    terms: HashMap<String, BTreeMap<UnitKey, Vec<u32>>>,
    prefixes: HashMap<String, BTreeMap<UnitKey, Vec<u32>>>,
}

/// Adds the positions of `one` to `found`, each position once: two
/// search forms of a prefix can share words (`ca` and `cae`).
fn merge_positions(found: &mut BTreeMap<UnitKey, Vec<u32>>, one: BTreeMap<UnitKey, Vec<u32>>) {
    for (u, ps) in one {
        let all = found.entry(u).or_default();
        all.extend(ps);
        all.sort_unstable();
        all.dedup();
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
    let none = BTreeMap::new();
    match query {
        FtQuery::Words(text) => {
            let mut units: BTreeMap<UnitKey, u32> = BTreeMap::new();
            let mut stop = true;
            for seq in index.forms(text) {
                stop &= seq.len() == 1 && seq[0].1;
                let lists: Vec<&BTreeMap<UnitKey, Vec<u32>>> = seq
                    .iter()
                    .map(|(t, _)| lookups.terms.get(t).unwrap_or(&none))
                    .collect();
                for (unit, first) in lists[0] {
                    let tf = if lists.len() == 1 {
                        first.len() as u32
                    } else {
                        phrase_count(first, unit, &lists[1..])
                    };
                    if tf > 0 {
                        *units.entry(*unit).or_default() += tf;
                    }
                }
            }
            Ok(leaf(leaves, units, stop))
        }
        FtQuery::Prefix(text) => {
            let units = lookups
                .prefixes
                .get(text)
                .unwrap_or(&none)
                .iter()
                .map(|(u, ps)| (*u, ps.len() as u32))
                .collect();
            Ok(leaf(leaves, units, false))
        }
        FtQuery::Or(parts) => {
            let mut out = Matches::new();
            for p in parts {
                if matches!(p, FtQuery::Not(_)) {
                    return Err(not_alone());
                }
                for (u, ls) in combine(index, p, lookups, leaves)? {
                    out.entry(u).or_default().extend(ls);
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
                        for (u, ls) in m {
                            if let Some(a) = acc.get_mut(&u) {
                                a.extend(ls);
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
/// all, `len` giving each unit's number of words: best first, ties in
/// unit order.
fn rank(
    found: Matches,
    leaves: &[Leaf],
    n: u64,
    words: u64,
    mut len: impl FnMut(&UnitKey) -> Result<u32>,
) -> Result<Vec<(UnitKey, f64)>> {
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
    for (unit, ls) in found {
        let dl = f64::from(len(&unit)?);
        let mut score = 0.0;
        for (leaf, tf) in ls {
            if leaves[leaf].stop {
                continue;
            }
            let tf = f64::from(tf);
            score += idf[leaf] * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * dl / avgdl));
        }
        out.push((unit, score));
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(out)
}

fn not_alone() -> IndexError {
    IndexError::Definition("NOT needs a part to subtract from, joined with AND".into())
}

/// Registers a leaf matching `units` and returns its matches.
fn leaf(leaves: &mut Vec<Leaf>, units: BTreeMap<UnitKey, u32>, stop: bool) -> Matches {
    let i = leaves.len();
    leaves.push(Leaf {
        df: units.len(),
        stop,
    });
    units
        .into_iter()
        .map(|(u, tf)| (u, vec![(i, tf)]))
        .collect()
}

/// How often the phrase whose first word occurs at `first` in `unit`, and
/// whose following words have postings `rest`, occurs there.
fn phrase_count(first: &[u32], unit: &UnitKey, rest: &[&BTreeMap<UnitKey, Vec<u32>>]) -> u32 {
    let mut lists = Vec::with_capacity(rest.len());
    for r in rest {
        match r.get(unit) {
            Some(ps) => lists.push(ps),
            None => return 0,
        }
    }
    let mut count = 0;
    'start: for &p in first {
        for (i, ps) in lists.iter().enumerate() {
            let want = p + 1 + i as u32;
            if ps.binary_search(&want).is_err() {
                continue 'start;
            }
        }
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn kept_postings_come_back_as_added() {
        let words = [
            (3, 0, 0),
            (3, 0, 5),
            (3, 0, 5),
            (3, 0, 300),
            (3, 2, 1),
            (9, 0, 0),
            (1 << 40, 7, u32::MAX - 1),
        ];
        let mut kept = Kept::default();
        for (doc, unit, position) in words {
            kept.add(doc, unit, position);
        }
        assert_eq!(
            kept.postings().unwrap(),
            [
                (3, 0, vec![0, 5, 300]),
                (3, 2, vec![1]),
                (9, 0, vec![0]),
                (1 << 40, 7, vec![u32::MAX - 1]),
            ]
        );
        assert!(Kept::default().postings().unwrap().is_empty());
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
