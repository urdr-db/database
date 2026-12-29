//! Building a full-text index over many stored documents at once
//! ([`FullTextIndex::build`]), reading their text on several threads
//! (decision `parallel-builds`).
//!
//! The calling thread, which owns the database, reads each document as
//! stored and hands it to helper threads ([`Pipeline`]). A helper decodes
//! it, finds its units through a copy of the path summary, reads their
//! text, cuts it into words and groups them by term: all the work that
//! needs no storage. The calling thread takes the results back in
//! document order, writes each document's records, and adds its postings
//! to the kept postings exactly as reading it there would have.
//! Meanwhile it reads the next documents, so reading and analyzing
//! overlap.
//!
//! A document is merged a fixed number of documents later
//! ([`IN_FLIGHT`]), waiting for its helper if need be, never earlier.
//! The database therefore sees the same reads and writes in the same
//! order whatever the number of threads and however fast they run, so
//! the index is the same, and a simulated run replays exactly. The
//! documents in flight bound the memory the pipeline takes.

use std::collections::{HashMap, HashSet};

use urdr_index::pipeline::{self, BuildDoc, Pipeline, PipelineFailed};
use urdr_index::{PathId, PathIndex, Result};
use urdr_io::Fs;
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_txn::Txn;

use crate::index::corrupt;
use crate::index::{
    DocRecords, FullTextHandle, FullTextIndex, Terms, doc_key, put_varint, read_units, term_key,
    varint,
};
use crate::{number, shared};

/// Bytes of memory a term's entry in a [`FullTextBuild`] takes besides its
/// postings, roughly: the map's slot and the term's and buffer's headers.
const BUILD_TERM_BYTES: usize = 96;

/// Documents a [`FullTextBuild`] has taken but not yet merged, at most:
/// document `n` is merged when document `n + IN_FLIGHT` is added, or at
/// the end, whatever the number of threads.
const IN_FLIGHT: usize = 2 * pipeline::MAX_PIPELINE_THREADS;

/// Kept postings, by term.
type TermMap = HashMap<String, Kept, foldhash::fast::RandomState>;

/// One term's postings kept by a [`FullTextBuild`], as varints: for each
/// unit its document and place in it, then its positions, each as the gap
/// from the one before (the first plus one), so none is 0, then a 0 and
/// the unit's number of words. Words are added one at a time, so a unit
/// is closed, with its number of words, only once it has ended: when the
/// term's next unit starts, or the document is done.
#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    /// The document, unit and position of the last word added, while its
    /// unit is open.
    open: Option<(u64, usize, u32)>,
}

impl Kept {
    /// Adds a word at `position` of unit `unit` of `doc`. `words` holds
    /// the number of words of each of the document's units that has
    /// ended, by number.
    fn add(&mut self, doc: u64, unit: usize, position: u32, words: &[u32]) {
        let gap = match self.open {
            Some((d, u, p)) if d == doc && u == unit => {
                if position <= p {
                    // Positions in a unit only grow; one cannot repeat.
                    return;
                }
                position - p
            }
            _ => {
                self.close(words);
                put_varint(doc as usize, &mut self.bytes);
                put_varint(unit, &mut self.bytes);
                position.saturating_add(1)
            }
        };
        put_varint(gap as usize, &mut self.bytes);
        self.open = Some((doc, unit, position));
    }

    /// Closes the open unit, if there is one, with its number of words
    /// from `words`.
    fn close(&mut self, words: &[u32]) {
        if let Some((_, unit, _)) = self.open.take() {
            self.bytes.push(0);
            let n = words.get(unit).copied().unwrap_or(0);
            put_varint(n as usize, &mut self.bytes);
        }
    }

    /// The postings, in the order added. Every unit must be closed.
    fn postings(&self) -> Result<Vec<shared::Posting>> {
        kept_postings(&self.bytes)
    }
}

/// The postings [`Kept`] wrote as `b`, in the order added, each unit with
/// its number in a document indexed whole.
fn kept_postings(b: &[u8]) -> Result<Vec<shared::Posting>> {
    let bad = || corrupt("bad kept full-text postings");
    let mut out: Vec<shared::Posting> = Vec::new();
    let mut at = 0;
    while at < b.len() {
        let doc = varint(b, &mut at)? as u64;
        let unit = number::fresh(varint(b, &mut at)?);
        let mut positions = Vec::new();
        let mut next = 0u32;
        loop {
            let gap = u32::try_from(varint(b, &mut at)?).map_err(|_| bad())?;
            if gap == 0 {
                break;
            }
            let p = next.checked_add(gap - 1).ok_or_else(bad)?;
            positions.push(p);
            next = p.checked_add(1).ok_or_else(bad)?;
        }
        let words = u32::try_from(varint(b, &mut at)?).map_err(|_| bad())?;
        out.push((doc, unit, words, positions));
    }
    Ok(out)
}

/// One document's words in one full-text index, grouped by term, as
/// [`FullTextReader::read`] finds them on a helper thread, for
/// [`FullTextBuild::add_words`]: the terms end to end in one string and
/// their kept postings end to end in one buffer, so a document's result
/// is a few allocations, not a few per term.
pub struct DocWords {
    pub(crate) index: u64,
    doc: u64,
    pub(crate) records: DocRecords,
    text: String,
    bytes: Vec<u8>,
    /// Per term: where its text and its postings end.
    terms: Vec<(usize, usize)>,
}

impl DocWords {
    /// Each term with its kept postings.
    fn parts(&self) -> impl Iterator<Item = Result<(&str, &[u8])>> {
        let (mut text_at, mut bytes_at) = (0, 0);
        self.terms.iter().map(move |&(text_end, bytes_end)| {
            let part = self
                .text
                .get(text_at..text_end)
                .zip(self.bytes.get(bytes_at..bytes_end))
                .ok_or_else(|| corrupt("bad full-text build words"));
            (text_at, bytes_at) = (text_end, bytes_end);
            part
        })
    }

    /// Calls `f` with each term and its postings.
    pub(crate) fn each_term(
        &self,
        mut f: impl FnMut(&str, Vec<shared::Posting>) -> Result<()>,
    ) -> Result<()> {
        for part in self.parts() {
            let (term, bytes) = part?;
            f(term, kept_postings(bytes)?)?;
        }
        Ok(())
    }
}

/// Groups the words of one document at a time by term, keeping its
/// buffers from one document to the next.
#[derive(Default)]
struct Grouper {
    doc: u64,
    /// Each term of the document, with its place in `kept`.
    ids: HashMap<String, usize, foldhash::fast::RandomState>,
    /// Postings per term; those past `ids.len()` are empty, kept for their
    /// memory.
    kept: Vec<Kept>,
    /// The number of words of each unit read so far, by number.
    words: Vec<u32>,
}

impl Terms for Grouper {
    fn add(&mut self, unit: usize, term: &str, position: u32) {
        let i = match self.ids.get(term) {
            Some(&i) => i,
            None => {
                let i = self.ids.len();
                self.ids.insert(term.to_owned(), i);
                if self.kept.len() == i {
                    self.kept.push(Kept::default());
                }
                i
            }
        };
        if let Some(kept) = self.kept.get_mut(i) {
            kept.add(self.doc, unit, position, &self.words);
        }
    }

    fn unit_done(&mut self, unit: usize, words: usize) {
        if self.words.len() <= unit {
            self.words.resize(unit + 1, 0);
        }
        self.words[unit] = u32::try_from(words).unwrap_or(u32::MAX);
    }
}

impl Grouper {
    /// Reads units `labels` of `doc` and groups their words.
    fn read(
        &mut self,
        index: &FullTextHandle,
        doc: &StoredDocument,
        labels: &[OrdPath],
    ) -> Result<DocWords> {
        self.clear();
        self.doc = doc.doc_id();
        let records = match read_units(index, doc, labels, self) {
            Ok(r) => r,
            Err(e) => {
                self.clear();
                return Err(e);
            }
        };
        let mut out = DocWords {
            index: index.id(),
            doc: self.doc,
            records,
            text: String::new(),
            bytes: Vec::new(),
            terms: Vec::with_capacity(self.ids.len()),
        };
        for (term, &i) in &self.ids {
            let Some(kept) = self.kept.get_mut(i) else {
                continue;
            };
            kept.close(&self.words);
            if kept.bytes.is_empty() {
                continue;
            }
            out.text.push_str(term);
            out.bytes.extend_from_slice(&kept.bytes);
            out.terms.push((out.text.len(), out.bytes.len()));
        }
        self.clear();
        Ok(out)
    }

    fn clear(&mut self) {
        for kept in self.kept.iter_mut().take(self.ids.len()) {
            kept.bytes.clear();
            kept.open = None;
        }
        self.ids.clear();
        self.words.clear();
    }
}

impl std::fmt::Debug for DocWords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocWords")
            .field("index", &self.index)
            .field("doc", &self.doc)
            .field("terms", &self.terms.len())
            .finish_non_exhaustive()
    }
}

/// Reads the words documents have in one full-text index, without
/// storage: the index and the paths of its units. A build that reads each
/// document once for several indexes (decision `bulk-import`) hands one
/// to its helper threads for each full-text index; [`FullTextBuild`] uses
/// one itself.
#[derive(Debug, Clone)]
pub struct FullTextReader {
    index: FullTextHandle,
    units: HashSet<PathId>,
}

/// What a thread keeps from one document to the next while it reads
/// words ([`FullTextReader::read`]): buffers only, so any reader may use
/// any thread's.
#[derive(Default)]
pub struct ReadBuffers(Grouper);

impl std::fmt::Debug for ReadBuffers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadBuffers").finish_non_exhaustive()
    }
}

impl FullTextReader {
    /// For `index`, with the paths its units match in `paths` now: take
    /// it after the snapshot the documents are read from, so it knows
    /// every path they use.
    pub fn new<F: Fs + Clone>(index: &FullTextHandle, paths: &PathIndex<F>) -> Self {
        Self {
            index: index.clone(),
            units: index
                .def()
                .units
                .iter()
                .flat_map(|steps| paths.match_paths(steps))
                .collect(),
        }
    }

    /// The ID of the index.
    pub fn index(&self) -> u64 {
        self.index.id()
    }

    /// Reads the units of `doc`, given the path of each of its elements
    /// and attributes in document order
    /// ([`PathTable::postings_of`](urdr_index::PathTable::postings_of)),
    /// cuts their text into words and groups them by term.
    ///
    /// # Errors
    /// A damaged document.
    pub fn read(
        &self,
        buffers: &mut ReadBuffers,
        doc: &StoredDocument,
        postings: &[(PathId, OrdPath)],
    ) -> Result<DocWords> {
        let labels: Vec<OrdPath> = postings
            .iter()
            .filter(|(p, _)| self.units.contains(p))
            .map(|(_, l)| l.clone())
            .collect();
        buffers.0.read(&self.index, doc, &labels)
    }
}

/// Reads documents' words on helper threads.
type Words = Pipeline<ReadBuffers, BuildDoc, Result<DocWords>>;

fn helper_failed(e: PipelineFailed) -> urdr_index::IndexError {
    corrupt(e.to_string())
}

/// Documents being added to a full-text index at once, from
/// [`FullTextIndex::build`].
///
/// Each document's units and stats records are written when it is
/// merged; its postings are kept, per term, until the kept postings take the
/// build's memory or the build finishes. Then each term's postings are
/// written in shared records (decision `fulltext-shared-records`), terms
/// in key order. Documents must come in increasing ID order: a term's
/// shared records then hold increasing documents, as packing leaves
/// them, even when one term's postings are written in several batches.
/// Everything is written in the transaction passed to each call, so
/// aborting it leaves the index as it was.
///
/// The text of the documents is read on helper threads while the next
/// documents are added, and a document is merged during a later call
/// (see the [module](self) documentation); all are merged once
/// [`finish`](Self::finish) returns.
pub struct FullTextBuild<'a, F: Fs + Clone> {
    fulltext: &'a FullTextIndex<F>,
    index: &'a FullTextHandle,
    memory: usize,
    threads: usize,
    /// Per term, its kept postings.
    terms: TermMap,
    /// About how much memory `terms` takes.
    bytes: usize,
    last_doc: Option<u64>,
    /// Reads the documents' words, once the first is added.
    words: Option<Words>,
}

impl<F: Fs + Clone> std::fmt::Debug for FullTextBuild<'_, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FullTextBuild")
            .field("threads", &self.threads)
            .field("terms", &self.terms.len())
            .field("bytes", &self.bytes)
            .field("in_flight", &self.words.as_ref().map_or(0, Words::pending))
            .finish_non_exhaustive()
    }
}

impl<'a, F: Fs + Clone> FullTextBuild<'a, F> {
    pub(crate) fn new(
        fulltext: &'a FullTextIndex<F>,
        index: &'a FullTextHandle,
        memory: usize,
    ) -> Self {
        Self {
            fulltext,
            index,
            memory,
            threads: pipeline::default_threads(),
            terms: TermMap::default(),
            bytes: 0,
            last_doc: None,
            words: None,
        }
    }

    /// The same build using up to `threads` threads, its caller's
    /// included: with one, everything happens in the calling thread. By
    /// default as many as the machine runs at once, up to 8. The index is
    /// the same whatever the number.
    pub fn threads(mut self, threads: usize) -> Self {
        self.threads = threads.max(1);
        self
    }

    /// Adds the units of `doc`, in `txn`: a decoded document, or one as
    /// stored with its name table, which a helper thread decodes.
    ///
    /// The paths of the documents' nodes are found in the path summary as
    /// it was at the first call, so every document must have been stored
    /// before it, as those of a snapshot taken earlier have.
    ///
    /// # Errors
    /// A document whose ID is not above every one added before, or
    /// storage errors. Errors in reading an earlier document may come
    /// from a later call.
    pub async fn add(
        &mut self,
        txn: &Txn<F>,
        paths: &PathIndex<F>,
        doc: impl Into<BuildDoc>,
    ) -> Result<()> {
        let doc = doc.into();
        let id = doc.doc_id();
        if self.last_doc.is_some_and(|d| d >= id) {
            return Err(corrupt("documents added to a full-text build out of order"));
        }
        if usize::try_from(id).is_err() {
            return Err(corrupt("document ID too large"));
        }
        self.last_doc = Some(id);
        let words = match &mut self.words {
            Some(w) => w,
            None => self.words.insert(self.start(paths)),
        };
        let done = words.push(doc).map_err(helper_failed)?;
        if let Some(words) = done {
            self.apply(txn, words?).await?;
        }
        Ok(())
    }

    /// Adds one document's words, read already
    /// ([`FullTextReader::read`]), in `txn`: for a build that reads each
    /// document once for several indexes. Unlike [`add`](Self::add), it
    /// merges them at once, so a build uses one or the other.
    ///
    /// # Errors
    /// Words of another index, a document whose ID is not above every one
    /// added before, or storage errors.
    pub async fn add_words(&mut self, txn: &Txn<F>, words: DocWords) -> Result<()> {
        if words.index != self.index.id() {
            return Err(corrupt("words of another full-text index"));
        }
        if self.words.as_ref().is_some_and(|w| w.pending() > 0) {
            return Err(corrupt(
                "words added to a full-text build that is still reading documents",
            ));
        }
        if self.last_doc.is_some_and(|d| d >= words.doc) {
            return Err(corrupt("documents added to a full-text build out of order"));
        }
        if usize::try_from(words.doc).is_err() {
            return Err(corrupt("document ID too large"));
        }
        self.last_doc = Some(words.doc);
        self.apply(txn, words).await
    }

    /// The pipeline reading the documents' words: decoding each, finding
    /// its units and grouping their words.
    fn start(&self, paths: &PathIndex<F>) -> Words {
        let table = paths.table();
        let reader = FullTextReader::new(self.index, paths);
        Pipeline::new(
            self.threads,
            IN_FLIGHT,
            "urdr-fulltext-build",
            move |buffers: &mut ReadBuffers, doc: BuildDoc| {
                let doc = doc.decode()?;
                reader.read(buffers, &doc, &table.postings_of(&doc)?)
            },
        )
    }

    /// Writes one document's records and merges its words into the kept
    /// postings, writing those out once they take the build's memory.
    async fn apply(&mut self, txn: &Txn<F>, words: DocWords) -> Result<()> {
        let fulltext = self.fulltext;
        for (k, v) in &words.records.units {
            fulltext.units.put(txn, k, v).await?;
        }
        fulltext
            .stats
            .put(
                txn,
                &doc_key(self.index.id(), words.doc),
                &words.records.stats,
            )
            .await?;
        for part in words.parts() {
            let (term, bytes) = part?;
            // The document's units are closed: its postings follow the
            // term's earlier ones as they are.
            match self.terms.get_mut(term) {
                Some(kept) => {
                    kept.bytes.extend_from_slice(bytes);
                    self.bytes += bytes.len();
                }
                None => {
                    self.bytes += term.len() + BUILD_TERM_BYTES + bytes.len();
                    let kept = Kept {
                        bytes: bytes.to_vec(),
                        open: None,
                    };
                    self.terms.insert(term.to_owned(), kept);
                }
            }
        }
        if self.bytes >= self.memory {
            self.write(txn).await?;
        }
        Ok(())
    }

    /// Waits for the documents still being read and writes everything
    /// still kept, in `txn`.
    ///
    /// # Errors
    /// Storage errors, or an error in reading a document.
    pub async fn finish(mut self, txn: &Txn<F>) -> Result<()> {
        if let Some(mut words) = self.words.take() {
            while words.pending() > 0 {
                let done = words.take_next().map_err(helper_failed)?;
                self.apply(txn, done?).await?;
            }
        }
        self.write(txn).await
    }

    /// Writes the kept postings in shared records, terms in key order, and
    /// forgets them.
    async fn write(&mut self, txn: &Txn<F>) -> Result<()> {
        let mut terms: Vec<(Vec<u8>, Kept)> = self
            .terms
            .drain()
            .map(|(term, kept)| (term_key(self.index.id(), &term), kept))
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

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
        // The number of words of each unit, by number.
        let lens = [10, 0, 20, 0, 0, 0, 0, u32::MAX];
        let mut kept = Kept::default();
        for (doc, unit, position) in words {
            kept.add(doc, unit, position, &lens);
        }
        kept.close(&lens);
        assert_eq!(
            kept.postings().unwrap(),
            [
                (3, number::fresh(0), 10, vec![0, 5, 300]),
                (3, number::fresh(2), 20, vec![1]),
                (9, number::fresh(0), 10, vec![0]),
                (1 << 40, number::fresh(7), u32::MAX, vec![u32::MAX - 1]),
            ]
        );
        assert!(Kept::default().postings().unwrap().is_empty());
    }

    /// A later document's closed postings, appended, give the bytes that
    /// adding its words one by one gives.
    #[test]
    fn appended_postings_match_added_ones() {
        let first = [(3, 0, 1), (3, 1, 4)];
        let later = [(7, 0, 2), (7, 0, 9), (7, 5, 0)];
        let lens = [4, 6, 0, 0, 0, 2];
        let mut one_by_one = Kept::default();
        for (d, u, p) in first.iter().chain(&later) {
            one_by_one.add(*d, *u, *p, &lens);
        }
        one_by_one.close(&lens);
        let mut appended = Kept::default();
        for (d, u, p) in first {
            appended.add(d, u, p, &lens);
        }
        appended.close(&lens);
        let mut alone = Kept::default();
        for (d, u, p) in later {
            alone.add(d, u, p, &lens);
        }
        alone.close(&lens);
        appended.bytes.extend_from_slice(&alone.bytes);
        assert_eq!(appended.bytes, one_by_one.bytes);
        assert_eq!(
            appended.postings().unwrap(),
            [
                (3, number::fresh(0), 4, vec![1]),
                (3, number::fresh(1), 6, vec![4]),
                (7, number::fresh(0), 4, vec![2, 9]),
                (7, number::fresh(5), 2, vec![0]),
            ]
        );
    }
}
