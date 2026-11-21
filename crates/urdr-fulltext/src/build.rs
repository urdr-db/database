//! Building a full-text index over many stored documents at once
//! ([`FullTextIndex::build`]), reading their text on several threads
//! (decision `parallel-builds`).
//!
//! The calling thread, which owns the database, finds each document's
//! units and hands the document to helper threads. A helper reads the
//! units' text, cuts it into words and groups them by term, which is
//! most of the work and needs no storage. The calling thread takes the
//! results back in document order, writes each document's records, and
//! adds its postings to the kept postings exactly as reading it there
//! would have. Meanwhile it reads the next documents, so reading and
//! analyzing overlap.
//!
//! A document is merged a fixed number of documents later
//! ([`IN_FLIGHT`]), waiting for its helper if need be, never earlier.
//! The database therefore sees the same reads and writes in the same
//! order whatever the number of threads and however fast they run, so
//! the index is the same, and a simulated run replays exactly. The
//! documents in flight bound the memory the pipeline takes.

use std::collections::{BTreeMap, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use urdr_index::{PathIndex, Result};
use urdr_io::Fs;
use urdr_nodestore::{OrdPath, StoredDocument};
use urdr_txn::Txn;

use crate::def::corrupt;
use crate::index::{
    DocRecords, FullTextHandle, FullTextIndex, Terms, doc_key, put_varint, read_units, term_key,
    varint,
};
use crate::shared;

/// Bytes of memory a term's entry in a [`FullTextBuild`] takes besides its
/// postings, roughly: the map's slot and the term's and buffer's headers.
const BUILD_TERM_BYTES: usize = 96;

/// Most threads a [`FullTextBuild`] uses by default, its own included.
const MAX_BUILD_THREADS: usize = 8;

/// Documents a [`FullTextBuild`] has taken but not yet merged, at most:
/// document `n` is merged when document `n + IN_FLIGHT` is added, or at
/// the end, whatever the number of threads.
const IN_FLIGHT: u64 = 2 * MAX_BUILD_THREADS as u64;

/// Kept postings, by term.
type TermMap = HashMap<String, Kept, foldhash::fast::RandomState>;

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

    /// Adds `bytes`, kept postings of a later document whose last word is
    /// `last`: the bytes become the same as if that document's words had
    /// been added here one by one.
    fn append(&mut self, bytes: &[u8], last: (u64, usize, u32)) {
        if self.last.is_some() {
            self.bytes.push(0);
        }
        self.bytes.extend_from_slice(bytes);
        self.last = Some(last);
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

/// One document's words grouped by term, as a helper hands them back: the
/// terms end to end in one string and their kept postings end to end in
/// one buffer, so a document's result is a few allocations, not a few per
/// term.
struct DocWords {
    doc: u64,
    records: DocRecords,
    text: String,
    bytes: Vec<u8>,
    /// Per term: where its text and its postings end, and the unit and
    /// position of its last word.
    terms: Vec<(usize, usize, usize, u32)>,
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
            kept.add(self.doc, unit, position);
        }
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
            doc: self.doc,
            records,
            text: String::new(),
            bytes: Vec::new(),
            terms: Vec::with_capacity(self.ids.len()),
        };
        for (term, &i) in &self.ids {
            let Some(kept) = self.kept.get(i) else {
                continue;
            };
            let Some((_, unit, position)) = kept.last else {
                continue;
            };
            out.text.push_str(term);
            out.bytes.extend_from_slice(&kept.bytes);
            out.terms
                .push((out.text.len(), out.bytes.len(), unit, position));
        }
        self.clear();
        Ok(out)
    }

    fn clear(&mut self) {
        for kept in self.kept.iter_mut().take(self.ids.len()) {
            kept.bytes.clear();
            kept.last = None;
        }
        self.ids.clear();
    }
}

/// A document for a helper: its place in the order of documents added,
/// the document and the labels of its units.
type Job = (u64, Arc<StoredDocument>, Vec<OrdPath>);

/// A helper's answer: the job's place and the document's words.
type Done = (u64, Result<DocWords>);

/// Helper threads of a build.
struct Helpers {
    /// Closed to stop them.
    jobs: Option<Sender<Job>>,
    done: Receiver<Done>,
    threads: Vec<JoinHandle<()>>,
}

impl Helpers {
    /// Starts up to `n` helpers; `None` if none would start.
    fn start(index: &FullTextHandle, n: usize) -> Option<Self> {
        let index = Arc::new(index.clone());
        let (jobs, job_rx) = mpsc::channel::<Job>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (done_tx, done) = mpsc::channel::<Done>();
        let threads: Vec<JoinHandle<()>> = (0..n)
            .filter_map(|_| {
                let index = Arc::clone(&index);
                let job_rx = Arc::clone(&job_rx);
                let done_tx = done_tx.clone();
                std::thread::Builder::new()
                    .name("urdr-fulltext-build".into())
                    .spawn(move || help(&index, &job_rx, &done_tx))
                    .ok()
            })
            .collect();
        if threads.is_empty() {
            return None;
        }
        Some(Self {
            jobs: Some(jobs),
            done,
            threads,
        })
    }
}

impl Drop for Helpers {
    fn drop(&mut self) {
        // Closing the channel ends each helper after its current document.
        self.jobs = None;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// A helper thread: reads the documents it is given until the build
/// closes the channel or stops listening.
fn help(index: &FullTextHandle, jobs: &Mutex<Receiver<Job>>, done: &Sender<Done>) {
    let mut grouper = Grouper::default();
    loop {
        let job = match jobs.lock() {
            Ok(rx) => rx.recv(),
            Err(_) => return,
        };
        let Ok((n, doc, labels)) = job else {
            return;
        };
        // A bug that panics fails the build instead of leaving it waiting
        // for this document forever.
        let words = catch_unwind(AssertUnwindSafe(|| grouper.read(index, &doc, &labels)))
            .unwrap_or_else(|_| {
                grouper = Grouper::default();
                Err(corrupt("a full-text build thread failed"))
            });
        drop(doc);
        if done.send((n, words)).is_err() {
            return;
        }
    }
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
    /// The helpers, once started.
    helpers: Option<Helpers>,
    /// Documents taken, and how many of them are merged.
    sent: u64,
    merged: u64,
    /// Documents read but not merged yet, by their place among those
    /// taken.
    waiting: BTreeMap<u64, Result<DocWords>>,
    /// Groups words when no helper runs: documents are then read as they
    /// come, and merged as late as with helpers.
    grouper: Grouper,
}

impl<F: Fs + Clone> std::fmt::Debug for FullTextBuild<'_, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FullTextBuild")
            .field("threads", &self.threads)
            .field("terms", &self.terms.len())
            .field("bytes", &self.bytes)
            .field("in_flight", &(self.sent - self.merged))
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
            threads: std::thread::available_parallelism()
                .map_or(1, |n| n.get())
                .min(MAX_BUILD_THREADS),
            terms: TermMap::default(),
            bytes: 0,
            last_doc: None,
            helpers: None,
            sent: 0,
            merged: 0,
            waiting: BTreeMap::new(),
            grouper: Grouper::default(),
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

    /// Adds the units of `doc`, in `txn`.
    ///
    /// # Errors
    /// A document whose ID is not above every one added before, or
    /// storage errors. Errors in reading an earlier document may come
    /// from a later call.
    pub async fn add(
        &mut self,
        txn: &Txn<F>,
        paths: &PathIndex<F>,
        doc: Arc<StoredDocument>,
    ) -> Result<()> {
        let id = doc.doc_id();
        if self.last_doc.is_some_and(|d| d >= id) {
            return Err(corrupt("documents added to a full-text build out of order"));
        }
        if usize::try_from(id).is_err() {
            return Err(corrupt("document ID too large"));
        }
        self.last_doc = Some(id);
        let labels = paths.nodes_matching(&doc, &self.index.def().units).await?;
        if self.helpers.is_none() && self.threads > 1 {
            self.helpers = Helpers::start(self.index, self.threads - 1);
        }
        let n = self.sent;
        match &self.helpers {
            Some(helpers) => {
                let sent = helpers
                    .jobs
                    .as_ref()
                    .is_some_and(|jobs| jobs.send((n, doc, labels)).is_ok());
                if !sent {
                    return Err(corrupt("the full-text build threads stopped"));
                }
            }
            None => {
                let words = self.grouper.read(self.index, &doc, &labels);
                self.waiting.insert(n, words);
            }
        }
        self.sent += 1;
        while self.sent - self.merged > IN_FLIGHT {
            self.merge_next(txn).await?;
        }
        Ok(())
    }

    /// Merges the earliest document not merged yet, waiting for the
    /// helpers to read it if need be.
    async fn merge_next(&mut self, txn: &Txn<F>) -> Result<()> {
        let n = self.merged;
        let words = loop {
            if let Some(words) = self.waiting.remove(&n) {
                break words;
            }
            let stopped = || corrupt("the full-text build threads stopped");
            let helpers = self.helpers.as_ref().ok_or_else(stopped)?;
            let (k, words) = helpers.done.recv().map_err(|_| stopped())?;
            self.waiting.insert(k, words);
        };
        self.merged += 1;
        self.apply(txn, words?).await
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
        let (mut text_at, mut bytes_at) = (0, 0);
        for &(text_end, bytes_end, unit, position) in &words.terms {
            let (Some(term), Some(bytes)) = (
                words.text.get(text_at..text_end),
                words.bytes.get(bytes_at..bytes_end),
            ) else {
                return Err(corrupt("bad full-text build words"));
            };
            (text_at, bytes_at) = (text_end, bytes_end);
            let last = (words.doc, unit, position);
            match self.terms.get_mut(term) {
                Some(kept) => {
                    let before = kept.bytes.len();
                    kept.append(bytes, last);
                    self.bytes += kept.bytes.len() - before;
                }
                None => {
                    self.bytes += term.len() + BUILD_TERM_BYTES + bytes.len();
                    let kept = Kept {
                        bytes: bytes.to_vec(),
                        last: Some(last),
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
        while self.merged < self.sent {
            self.merge_next(txn).await?;
        }
        self.helpers = None;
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

    /// Appending a document's postings gives the bytes adding its words
    /// one by one gives.
    #[test]
    fn appended_postings_match_added_ones() {
        let first = [(3, 0, 1), (3, 1, 4)];
        let later = [(7, 0, 2), (7, 0, 9), (7, 5, 0)];
        let mut one_by_one = Kept::default();
        for (d, u, p) in first.iter().chain(&later) {
            one_by_one.add(*d, *u, *p);
        }
        let mut appended = Kept::default();
        for (d, u, p) in first {
            appended.add(d, u, p);
        }
        let mut alone = Kept::default();
        for (d, u, p) in later {
            alone.add(d, u, p);
        }
        appended.append(&alone.bytes, alone.last.unwrap());
        assert_eq!(appended.bytes, one_by_one.bytes);
        assert_eq!(appended.last, one_by_one.last);
        let mut fresh = Kept::default();
        fresh.append(&alone.bytes, alone.last.unwrap());
        assert_eq!(fresh.bytes, alone.bytes);
    }
}
