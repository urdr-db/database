//! Checking that every index holds what the documents say it should
//! (work package U-09, decision `index-check`).
//!
//! The check reads each document, works out its entries in every index as
//! a rebuild would, reads every stored entry, and compares the two
//! ([`urdr_index::check`]). It changes nothing.
//!
//! It has two halves, so that a big database can be checked beside other
//! work. [`IndexCheck`] stays with the database and reads, a piece at a
//! time, always in the same snapshot, so writes made meanwhile change
//! nothing it sees. [`IndexChecker`] takes the pieces, on any thread, and
//! does what costs time: decoding the documents, working out their
//! entries on helper threads, and hashing.
//!
//! Some entries are missing or left over for a while on purpose: those of
//! a collection whose indexes a bulk import deferred, or whose value index
//! was turned off, until the next build, and the full-text and range
//! entries of a big document that was just stored. These are not compared;
//! the report names the collections instead.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::Arc;

use urdr_fulltext::{FullTextReader, FullTextTree, StoredWords};
use urdr_index::check::{Compared, Difference, Records, Tally};
use urdr_index::pipeline::{self, Pipeline};
use urdr_index::{
    DocValues, EvaluatorFactory, IndexError, PathTable, RangeKeys, StoredPaths, StoredRanges,
    StoredValues, path_tally,
};
use urdr_io::Fs;
use urdr_nodestore::{ChunkCursor, EncodedDocument, NameTable, NodeStoreError};
use urdr_txn::Snapshot;

use crate::build::{Helper, helper_failed};
use crate::{Catalog, CatalogError, DocumentKind, Result, corrupt};

/// Records of an index read between two looks at the clock.
const RECORDS: usize = 256;

/// Bytes of a document's chunks, as stored, read between two looks at the
/// clock.
const CHUNK_BYTES: usize = 32 * 1024;

/// Bytes a piece holds at most, about: it is in memory once here and once
/// where it is checked.
const PIECE_BYTES: usize = 1 << 20;

/// Documents on helper threads at once.
const IN_FLIGHT: usize = 16;

/// The trees that hold index entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tree {
    Paths,
    Values,
    Ranges,
    Summaries,
    FullText(FullTextTree),
}

const TREES: [Tree; 8] = [
    Tree::Paths,
    Tree::Values,
    Tree::Ranges,
    Tree::Summaries,
    Tree::FullText(FullTextTree::ALL[0]),
    Tree::FullText(FullTextTree::ALL[1]),
    Tree::FullText(FullTextTree::ALL[2]),
    Tree::FullText(FullTextTree::ALL[3]),
];

/// The half of a check that reads the database
/// ([`Catalog::begin_index_check`], [`Catalog::check_next`]).
#[derive(Debug)]
pub struct IndexCheck {
    snapshot: Snapshot,
    /// The collections whose documents are not listed yet: place among
    /// the checker's, and name.
    colls: VecDeque<(usize, String)>,
    /// The full-text indexes of each collection, by its place.
    texts: Vec<Vec<u64>>,
    /// The documents listed and not read yet, and the places of their
    /// collections.
    docs: VecDeque<(u64, usize)>,
    /// Where the reading of the first of `docs` is, once it has begun.
    cursor: Option<ChunkCursor>,
    /// The next tree of index entries, and where to go on in it.
    tree: usize,
    from: Vec<u8>,
}

/// Records of one tree: keys and values.
type Stored = Vec<(Vec<u8>, Vec<u8>)>;

/// A document's units records in each full-text index of its collection.
type StoredUnits = Vec<(u64, Stored)>;

/// One document of a collection, for the report.
#[derive(Debug)]
struct Listed {
    id: u64,
    coll: usize,
    name: String,
    /// It waits for its full-text and range entries.
    waiting: bool,
}

/// What was read of a document.
#[derive(Debug)]
enum Content {
    /// Its next chunks; with the last ones, what its full-text units are
    /// stored as.
    Chunks {
        chunks: EncodedDocument,
        last: Option<StoredUnits>,
    },
    /// It cannot be read.
    Bad(String),
}

/// What one call of [`Catalog::check_next`] read, for
/// [`IndexChecker::take`]. May be sent to another thread.
#[derive(Debug, Default)]
pub struct CheckPiece {
    listed: Vec<Listed>,
    documents: Vec<(u64, Content)>,
    records: Vec<(Tree, Stored)>,
    bytes: usize,
    done: bool,
}

impl CheckPiece {
    /// Whether that was all.
    pub fn is_last(&self) -> bool {
        self.done
    }
}

/// Which index an [`IndexProblem`] is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CheckedIndex {
    /// None: the document itself cannot be read.
    Document,
    /// The path index.
    Paths,
    /// The value index.
    Values,
    /// A range index.
    Range,
    /// A full-text index.
    FullText,
}

/// A document whose entries in an index are not those it should have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexProblem {
    /// The kind of index.
    pub kind: CheckedIndex,
    /// The name of a range or full-text index, else empty.
    pub index: String,
    /// The collection of the document or, when the document is not known,
    /// of the index; empty when neither is.
    pub collection: String,
    /// The document's name; empty when the catalog has none with these
    /// entries.
    pub document: String,
    /// How many entries it should have.
    pub expected: u64,
    /// How many are stored. The same number as `expected` means that some
    /// say something else.
    pub stored: u64,
    /// What else is known: how a record or the document is damaged, or
    /// that the document or index is gone.
    pub detail: String,
}

/// What a check found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexReport {
    /// XML documents read.
    pub documents: u64,
    /// Stored index entries read.
    pub entries: u64,
    /// Where they do not match: none in a sound database.
    pub problems: Vec<IndexProblem>,
    /// Collections with indexes that wait to be built, by name. Those
    /// indexes were not checked: queries do not use them yet.
    pub waiting: Vec<String>,
}

/// What a helper thread works out a document's entries with.
struct Plan {
    names: NameTable,
    table: PathTable,
    values: bool,
    texts: Vec<FullTextReader>,
    ranges: Vec<RangeKeys>,
    evaluators: EvaluatorFactory,
}

struct Coll {
    name: String,
    plan: Arc<Plan>,
    /// Its value index waits to be built, or its old entries to be
    /// dropped.
    values_wait: bool,
    /// So do its full-text and range indexes.
    all_wait: bool,
}

/// A document on its way to a helper thread.
struct Job {
    id: u64,
    chunks: EncodedDocument,
    plan: Arc<Plan>,
    /// Whether its full-text and range entries are checked.
    indexed: bool,
    units: StoredUnits,
}

/// The entries one document should have.
struct Expected {
    id: u64,
    found: std::result::Result<Tallies, String>,
}

struct Tallies {
    paths: Tally,
    values: Option<Tally>,
    texts: Vec<(u64, std::result::Result<Tally, String>)>,
    ranges: Vec<(u64, std::result::Result<Tally, String>)>,
}

/// The half of a check that compares ([`Catalog::begin_index_check`]).
/// Needs no storage, so it may run on another thread than the database's.
pub struct IndexChecker {
    colls: Vec<Coll>,
    /// Range and full-text indexes by ID: the collection, and the name.
    ranges: HashMap<u64, (usize, String)>,
    texts: HashMap<u64, (usize, String)>,
    /// Whether any collection's indexes wait to be built. Entries of
    /// documents that are gone may then wait to be dropped too.
    any_wait: bool,
    docs: HashMap<u64, Listed>,
    /// The chunks of the document being read.
    chunks: Option<EncodedDocument>,
    jobs: Pipeline<Helper, Job, Expected>,
    paths: (StoredPaths, Compared),
    values: (StoredValues, Compared),
    range_entries: (StoredRanges, Compared),
    words: (StoredWords, Compared),
    bad: Vec<(u64, String)>,
    documents: u64,
}

impl fmt::Debug for IndexChecker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IndexChecker")
            .field("documents", &self.documents)
            .finish_non_exhaustive()
    }
}

/// A helper's work: decodes a document and counts its entries in every
/// index.
fn work_out(helper: &mut Helper, job: Job) -> Expected {
    Expected {
        id: job.id,
        found: tallies(helper, job).map_err(|e| e.to_string()),
    }
}

fn tallies(helper: &mut Helper, job: Job) -> std::result::Result<Tallies, IndexError> {
    let plan = job.plan;
    let doc = Arc::new(job.chunks.decode(&plan.names)?);
    let postings = plan.table.postings_of(&doc)?;
    let mut texts = Vec::new();
    let mut ranges = Vec::new();
    if job.indexed {
        for t in &plan.texts {
            let words = t.read(&mut helper.buffers, &doc, &postings);
            let stored = job.units.iter().find(|(index, _)| *index == t.index());
            let stored = stored.map_or(&[][..], |(_, records)| records);
            let tally = words.and_then(|w| w.tally(stored));
            texts.push((t.index(), tally.map_err(|e| e.to_string())));
        }
        if !plan.ranges.is_empty() {
            let eval = helper.evaluator.get_or_insert_with(|| (*plan.evaluators)());
            for r in &plan.ranges {
                let entries = r.entries(&**eval, &postings, &doc);
                let tally = entries.and_then(|e| e.tally());
                ranges.push((r.index(), tally.map_err(|e| e.to_string())));
            }
        }
    }
    let paths = path_tally(&postings);
    // Last: it takes the postings.
    let values = if plan.values {
        Some(DocValues::of(&doc, postings)?.tally()?)
    } else {
        None
    };
    Ok(Tallies {
        paths,
        values,
        texts,
        ranges,
    })
}

impl IndexChecker {
    /// Takes the next piece. Pieces must come in the order they were read.
    ///
    /// # Errors
    /// A helper thread that failed.
    pub fn take(&mut self, piece: CheckPiece) -> Result<()> {
        for d in piece.listed {
            self.docs.insert(d.id, d);
        }
        for (id, content) in piece.documents {
            self.document(id, content)?;
        }
        for (tree, records) in piece.records {
            self.records(tree, &records);
        }
        Ok(())
    }

    fn document(&mut self, id: u64, content: Content) -> Result<()> {
        let (chunks, last) = match content {
            Content::Chunks { chunks, last } => (chunks, last),
            Content::Bad(why) => {
                self.chunks = None;
                self.documents += 1;
                self.bad.push((id, why));
                return Ok(());
            }
        };
        match &mut self.chunks {
            Some(c) => c.append(chunks)?,
            none => *none = Some(chunks),
        }
        let Some(units) = last else {
            return Ok(());
        };
        self.documents += 1;
        let (Some(chunks), Some(listed)) = (self.chunks.take(), self.docs.get(&id)) else {
            return Err(corrupt("a document to check was not listed"));
        };
        let coll = self
            .colls
            .get(listed.coll)
            .ok_or_else(|| corrupt("a document to check has no collection"))?;
        let job = Job {
            id,
            chunks,
            plan: Arc::clone(&coll.plan),
            indexed: !listed.waiting,
            units,
        };
        if let Some(done) = self.jobs.push(job).map_err(helper_failed)? {
            self.expect(done);
        }
        Ok(())
    }

    fn expect(&mut self, doc: Expected) {
        let id = doc.id;
        let t = match doc.found {
            Ok(t) => t,
            Err(why) => {
                self.bad.push((id, why));
                return;
            }
        };
        self.paths.1.expect(0, id, t.paths);
        if let Some(v) = t.values {
            self.values.1.expect(0, id, v);
        }
        for (all, compared) in [
            (t.texts, &mut self.words.1),
            (t.ranges, &mut self.range_entries.1),
        ] {
            for (index, tally) in all {
                match tally {
                    Ok(t) => compared.expect(index, id, t),
                    Err(why) => compared.damage(index, Some(id), why),
                }
            }
        }
    }

    fn records(&mut self, tree: Tree, records: &Records) {
        match tree {
            Tree::Paths => self.paths.0.take(records, &mut self.paths.1),
            Tree::Values => self.values.0.take(records, &mut self.values.1),
            Tree::Ranges => {
                let (stored, compared) = &mut self.range_entries;
                stored.take(records, compared);
            }
            Tree::Summaries => {
                let (stored, compared) = &mut self.range_entries;
                stored.take_summaries(records, compared);
            }
            Tree::FullText(t) => self.words.0.take(t, records, &mut self.words.1),
        }
    }

    /// Compares, once every piece was taken.
    ///
    /// # Errors
    /// A helper thread that failed.
    pub fn finish(mut self) -> Result<IndexReport> {
        while self.jobs.pending() > 0 {
            let done = self.jobs.take_next().map_err(helper_failed)?;
            self.expect(done);
        }
        let mut report = IndexReport {
            documents: self.documents,
            ..IndexReport::default()
        };
        let mut waiting: BTreeSet<&str> = self
            .docs
            .values()
            .filter(|d| d.waiting)
            .filter_map(|d| self.colls.get(d.coll))
            .map(|c| c.name.as_str())
            .collect();
        waiting.extend(
            self.colls
                .iter()
                .filter(|c| c.values_wait)
                .map(|c| c.name.as_str()),
        );
        report.waiting = waiting.into_iter().map(str::to_owned).collect();
        // Entries of a document that cannot be read are not compared:
        // what they should be is not known.
        let bad: HashSet<u64> = self.bad.iter().map(|(id, _)| *id).collect();
        for (id, why) in std::mem::take(&mut self.bad) {
            let d = Difference {
                index: 0,
                doc: Some(id),
                expected: 0,
                stored: 0,
                damage: Some(why),
            };
            report
                .problems
                .push(self.problem(CheckedIndex::Document, d));
        }
        let kinds = [
            (CheckedIndex::Paths, std::mem::take(&mut self.paths.1)),
            (CheckedIndex::Values, std::mem::take(&mut self.values.1)),
            (
                CheckedIndex::Range,
                std::mem::take(&mut self.range_entries.1),
            ),
            (CheckedIndex::FullText, std::mem::take(&mut self.words.1)),
        ];
        for (kind, compared) in kinds {
            report.entries += compared.stored();
            for d in compared.differences() {
                let unreadable = d.doc.is_some_and(|doc| bad.contains(&doc));
                if !unreadable && !self.waits(kind, &d) {
                    report.problems.push(self.problem(kind, d));
                }
            }
        }
        report.problems.sort_by(|a, b| {
            let key = |p: &IndexProblem| (p.collection.clone(), p.document.clone(), p.kind);
            key(a).cmp(&key(b)).then_with(|| a.index.cmp(&b.index))
        });
        Ok(report)
    }

    /// The document's collection.
    fn coll_of(&self, doc: Option<u64>) -> Option<&Coll> {
        self.colls.get(self.docs.get(&doc?)?.coll)
    }

    /// The range or full-text index with ID `id`.
    fn index(&self, kind: CheckedIndex, id: u64) -> Option<&(usize, String)> {
        match kind {
            CheckedIndex::Range => self.ranges.get(&id),
            CheckedIndex::FullText => self.texts.get(&id),
            _ => None,
        }
    }

    /// Whether the entries of `d` are to be built or dropped later, so
    /// that no query uses them now.
    fn waits(&self, kind: CheckedIndex, d: &Difference) -> bool {
        match kind {
            CheckedIndex::Document | CheckedIndex::Paths => false,
            CheckedIndex::Values => match self.coll_of(d.doc) {
                Some(c) => c.values_wait,
                None => self.any_wait,
            },
            CheckedIndex::Range | CheckedIndex::FullText => self
                .index(kind, d.index)
                .and_then(|(c, _)| self.colls.get(*c))
                .is_some_and(|c| c.all_wait),
        }
    }

    fn problem(&self, kind: CheckedIndex, d: Difference) -> IndexProblem {
        let index = self.index(kind, d.index);
        let named = matches!(kind, CheckedIndex::Range | CheckedIndex::FullText);
        let doc = d.doc.and_then(|id| self.docs.get(&id));
        let coll = doc.map(|d| d.coll).or(index.map(|(c, _)| *c));
        let mut detail = Vec::new();
        if named && index.is_none() {
            detail.push(format!("the index is gone (its ID was {})", d.index));
        }
        match (d.doc, doc) {
            (Some(id), None) => detail.push(format!("the document is gone (its ID was {id})")),
            // An entry that does not go with its document's collection.
            (_, Some(doc)) if index.is_some_and(|(c, _)| *c != doc.coll) => {
                detail.push("the index is another collection's".into());
            }
            _ => {}
        }
        detail.extend(d.damage);
        IndexProblem {
            kind,
            index: index.map(|(_, n)| n.clone()).unwrap_or_default(),
            collection: coll
                .and_then(|c| self.colls.get(c))
                .map(|c| c.name.clone())
                .unwrap_or_default(),
            document: doc.map(|d| d.name.clone()).unwrap_or_default(),
            expected: d.expected,
            stored: d.stored,
            detail: detail.join("; "),
        }
    }
}

impl<F: Fs + Clone> Catalog<F> {
    /// Begins a check of every index of the database as it is now
    /// (decision `index-check`): the half that reads, for
    /// [`check_next`](Self::check_next), and the half that compares, on
    /// up to `threads` threads (`None`: as many as an index build uses).
    /// Writes may go on meanwhile; the check does not see them. While it
    /// runs, its snapshot keeps old versions from being collected, and
    /// the deferred indexes from being built.
    ///
    /// # Errors
    /// Storage errors, or a key evaluator that works on one thread only
    /// ([`KeyEvaluator::for_threads`](urdr_index::KeyEvaluator::for_threads)).
    pub async fn begin_index_check(
        &self,
        threads: Option<usize>,
    ) -> Result<(IndexCheck, IndexChecker)> {
        let snapshot = self.db.snapshot();
        let marks: BTreeMap<u64, bool> = self.deferred().await?;
        // Read after the snapshot, so they have every name and path its
        // documents use.
        let names = self.nodes.name_table().await?;
        let table = self.paths.table();
        let evaluators = self
            .evaluator
            .borrow()
            .for_threads()
            .ok_or_else(|| corrupt("the key evaluator works on one thread only"))?;
        let mut colls = Vec::new();
        let mut ranges = HashMap::new();
        let mut texts = HashMap::new();
        for c in self.collections(&snapshot).await? {
            let mark = marks.get(&c.id).copied();
            let at = colls.len();
            let mut plan = Plan {
                names: names.clone(),
                table: table.clone(),
                values: c.settings.path_index && mark.is_none(),
                texts: Vec::new(),
                ranges: Vec::new(),
                evaluators: Arc::clone(&evaluators),
            };
            for i in self.fulltexts_of(&snapshot, c.id).await? {
                if mark != Some(true) {
                    let h = self.fulltext_handle(&i)?;
                    plan.texts.push(FullTextReader::new(&h, &self.paths));
                }
                texts.insert(i.id, (at, i.name));
            }
            for i in self.indexes_of(&snapshot, c.id).await? {
                if mark != Some(true) {
                    let h = self.range_handle(&i)?;
                    plan.ranges.push(RangeKeys::new(&h, &self.paths));
                }
                ranges.insert(i.id, (at, i.name));
            }
            colls.push(Coll {
                name: c.name,
                plan: Arc::new(plan),
                values_wait: mark.is_some(),
                all_wait: mark == Some(true),
            });
        }
        let check = IndexCheck {
            snapshot,
            colls: colls
                .iter()
                .enumerate()
                .map(|(at, c)| (at, c.name.clone()))
                .collect(),
            texts: colls
                .iter()
                .map(|c| c.plan.texts.iter().map(FullTextReader::index).collect())
                .collect(),
            docs: VecDeque::new(),
            cursor: None,
            tree: 0,
            from: Vec::new(),
        };
        let threads = threads
            .or(self.build_threads())
            .unwrap_or_else(pipeline::default_threads);
        let checker = IndexChecker {
            colls,
            ranges,
            texts,
            any_wait: !marks.is_empty(),
            docs: HashMap::new(),
            chunks: None,
            jobs: Pipeline::new(threads, IN_FLIGHT, "urdr-index-check", work_out),
            paths: Default::default(),
            values: Default::default(),
            range_entries: Default::default(),
            words: Default::default(),
            bad: Vec::new(),
            documents: 0,
        };
        Ok((check, checker))
    }

    /// Reads on for `check` until `over` says so or a megabyte is read,
    /// for [`IndexChecker::take`].
    ///
    /// # Errors
    /// Storage errors. A document that cannot be read is not one: the
    /// report tells it.
    pub async fn check_next(
        &self,
        check: &mut IndexCheck,
        over: impl Fn() -> bool,
    ) -> Result<CheckPiece> {
        let mut piece = CheckPiece::default();
        loop {
            if !check.docs.is_empty() {
                self.check_document(check, &mut piece).await?;
            } else if let Some((at, name)) = check.colls.pop_front() {
                self.check_listing(check, at, &name, &mut piece).await?;
            } else if let Some(&tree) = TREES.get(check.tree) {
                self.check_records(check, tree, &mut piece).await?;
            } else {
                piece.done = true;
                return Ok(piece);
            }
            if piece.bytes >= PIECE_BYTES || over() {
                return Ok(piece);
            }
        }
    }

    /// Lists the documents of a collection.
    async fn check_listing(
        &self,
        check: &mut IndexCheck,
        at: usize,
        name: &str,
        piece: &mut CheckPiece,
    ) -> Result<()> {
        let coll = self.need_collection(&check.snapshot, name).await?;
        let pending = self.pending_in(&check.snapshot, coll.id).await?;
        for d in self.documents(&check.snapshot, name).await? {
            if d.kind != DocumentKind::Xml {
                continue;
            }
            check.docs.push_back((d.id, at));
            piece.bytes += d.name.len() + 32;
            piece.listed.push(Listed {
                id: d.id,
                coll: at,
                name: d.name,
                waiting: pending.contains(&d.id),
            });
        }
        Ok(())
    }

    /// Reads the next chunks of the first document in line.
    async fn check_document(&self, check: &mut IndexCheck, piece: &mut CheckPiece) -> Result<()> {
        let Some(&(id, coll)) = check.docs.front() else {
            return Ok(());
        };
        let read = async {
            let mut cursor = match check.cursor.take() {
                Some(c) => c,
                None => match self.nodes.open_cursor(&check.snapshot, id).await? {
                    Some(c) => c,
                    None => return Err(NodeStoreError::Corrupt("it has no content".into())),
                },
            };
            let chunks = self
                .nodes
                .read_next_bytes(&check.snapshot, &mut cursor, CHUNK_BYTES)
                .await?;
            Ok((cursor, chunks))
        };
        let content = match read.await {
            Ok((cursor, chunks)) => {
                piece.bytes += chunks.stored_bytes();
                let last = if cursor.is_done() {
                    let mut units = StoredUnits::new();
                    for index in check.texts.get(coll).into_iter().flatten() {
                        let ft = &self.fulltext;
                        let records = ft.units_of(&check.snapshot, *index, id).await?;
                        piece.bytes += records.iter().map(|(_, v)| v.len()).sum::<usize>();
                        units.push((*index, records));
                    }
                    Some(units)
                } else {
                    check.cursor = Some(cursor);
                    None
                };
                Content::Chunks { chunks, last }
            }
            Err(NodeStoreError::Corrupt(why)) => Content::Bad(why),
            Err(e) => return Err(CatalogError::Store(e)),
        };
        if check.cursor.is_none() {
            check.docs.pop_front();
        }
        piece.documents.push((id, content));
        Ok(())
    }

    /// Reads the next records of an index.
    async fn check_records(
        &self,
        check: &mut IndexCheck,
        tree: Tree,
        piece: &mut CheckPiece,
    ) -> Result<()> {
        let (s, from) = (&check.snapshot, &check.from);
        let records = match tree {
            Tree::Paths => self.paths.stored(s, from, RECORDS).await?,
            Tree::Values => self.values.stored(s, from, RECORDS).await?,
            Tree::Ranges => self.ranges.stored(s, from, RECORDS).await?,
            Tree::Summaries => self.ranges.stored_summaries(s, from, RECORDS).await?,
            Tree::FullText(t) => self.fulltext.stored(s, t, from, RECORDS).await?,
        };
        match records.last() {
            Some((k, _)) if records.len() == RECORDS => {
                check.from.clone_from(k);
                check.from.push(0);
            }
            _ => {
                check.tree += 1;
                check.from.clear();
            }
        }
        piece.bytes += records
            .iter()
            .map(|(k, v)| k.len() + v.len())
            .sum::<usize>();
        if !records.is_empty() {
            piece.records.push((tree, records));
        }
        Ok(())
    }

    /// Checks every index in one go: [`begin_index_check`],
    /// [`check_next`] and [`IndexChecker`] together.
    ///
    /// # Errors
    /// As theirs.
    ///
    /// [`begin_index_check`]: Self::begin_index_check
    /// [`check_next`]: Self::check_next
    pub async fn check_indexes(&self) -> Result<IndexReport> {
        let (mut check, mut checker) = self.begin_index_check(None).await?;
        loop {
            let piece = self.check_next(&mut check, || false).await?;
            let last = piece.is_last();
            checker.take(piece)?;
            if last {
                return checker.finish();
            }
        }
    }
}
