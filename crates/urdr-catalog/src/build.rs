//! Building the indexes a bulk import deferred, and rebuilding the value
//! index, in one pass over the documents (decision `bulk-import`).
//!
//! Each document is read back once, as stored, on the calling thread,
//! which owns the database, and decoded once on a helper thread
//! (decision `parallel-builds`). The helper finds, in that one decoded
//! document, its value entries, its words in every full-text index and
//! its keys in every range index. The calling thread takes each
//! document's results back in the order the documents were read, a fixed
//! number of documents later, and hands them to the builders: the value
//! entries and the range entries are sorted and written page by page at
//! the end, the full-text records are written in transactions as the
//! pass goes. The database therefore sees the same reads and writes in
//! the same order whatever the number of threads.
//!
//! The value index is swapped in last, with transactions held off. A
//! build that writes full-text or range entries commits transactions of
//! its own on the way, so it cannot hold transactions off from the start;
//! instead it refuses to start unless the database is idle
//! ([`Database::check_idle`](urdr_txn::Database::check_idle)), and before
//! the swap, once transactions are held off, it checks that the
//! collections it built still hold exactly the documents and indexes it
//! read. If not, it fails as busy and the deferred marks stay, so the
//! indexes are still not read and the next build does it all again, as
//! after a crash.

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use urdr_fulltext::{DocWords, FullTextBuild, FullTextReader, ReadBuffers};
use urdr_index::pipeline::{self, Pipeline};
use urdr_index::{
    DocValues, EvaluatorFactory, IndexError, KeyEvaluator, PathId, PathTable, REBUILD_MEMORY,
    RangeEntries, RangeKeys, RangeRebuild, ValueRebuild,
};
use urdr_io::Fs;
use urdr_nodestore::{EncodedDocument, NameTable, OrdPath, StoredDocument};
use urdr_txn::{Snapshot, Txn, TxnError};

use crate::{Catalog, CatalogError, DocumentKind, FullTextInfo, IndexInfo, Result, corrupt};

/// How many documents a build that writes in transactions reads per
/// transaction: nothing reads the indexes it fills until its marks are
/// cleared, and one transaction for all of it would hold a lock, a copy
/// of the key, for every entry, gigabytes for a large collection.
const BATCH_DOCS: usize = 16;

/// Documents a build has on helper threads at once: each document's
/// results are taken back when the one this many after it is read, or at
/// the end.
const IN_FLIGHT: usize = 16;

/// Bytes of entries and postings the builders of one build keep in
/// memory between them before they write to run files or to the index:
/// the value index's sort, the range indexes' sort and each full-text
/// index's postings get equal shares. It is what one of them had while
/// each index was built in a pass of its own: at 1 GB of dictionary, three
/// times as much built no faster and peaked 190 MB higher.
const BUILD_MEMORY: usize = REBUILD_MEMORY;

/// The least one builder gets of [`BUILD_MEMORY`], however many there
/// are.
const MIN_BUILDER_MEMORY: usize = 8 << 20;

/// What a build does with the documents of one collection.
struct Coll {
    id: u64,
    /// Its XML documents, by ID.
    docs: Vec<u64>,
    /// The version of each: an edited document keeps its ID.
    versions: Vec<u64>,
    /// Whether their value entries are built.
    values: bool,
    /// The full-text and range indexes built.
    texts: Vec<FullTextInfo>,
    ranges: Vec<IndexInfo>,
}

impl Coll {
    /// Whether the build writes entries of this collection in
    /// transactions.
    fn commits(&self) -> bool {
        !self.texts.is_empty() || !self.ranges.is_empty()
    }

    /// Whether `other` is the same collection with the same documents and
    /// indexes, built the same way.
    fn same(&self, other: &Self) -> bool {
        self.id == other.id
            && self.values == other.values
            && self.docs == other.docs
            && self.versions == other.versions
            && self
                .texts
                .iter()
                .map(|i| i.id)
                .eq(other.texts.iter().map(|i| i.id))
            && self
                .ranges
                .iter()
                .map(|i| i.id)
                .eq(other.ranges.iter().map(|i| i.id))
    }
}

/// What a build covers, as one snapshot shows it.
struct Work {
    /// The collections it builds entries of.
    built: Vec<Coll>,
    /// The documents whose value entries it keeps as they are.
    keep: HashSet<u64>,
}

impl Work {
    fn commits(&self) -> bool {
        self.built.iter().any(Coll::commits)
    }

    /// How many builders share the build's memory.
    fn builders(&self) -> usize {
        let texts: usize = self.built.iter().map(|c| c.texts.len()).sum();
        let ranges = self.built.iter().any(|c| !c.ranges.is_empty());
        1 + texts + usize::from(ranges)
    }

    fn same(&self, other: &Self) -> bool {
        self.built.len() == other.built.len()
            && self.built.iter().zip(&other.built).all(|(a, b)| a.same(b))
    }
}

/// What a helper thread does with a document of one collection.
struct Plan {
    names: NameTable,
    table: PathTable,
    values: bool,
    texts: Vec<FullTextReader>,
    /// Where the collection's full-text builds start among the build's.
    first_text: usize,
    ranges: Vec<RangeKeys>,
    /// Makes a helper thread's key evaluator; without one the keys are
    /// computed on the database's thread.
    evaluators: Option<EvaluatorFactory>,
}

/// What a helper thread keeps between documents.
#[derive(Default)]
pub(crate) struct Helper {
    pub(crate) buffers: ReadBuffers,
    pub(crate) evaluator: Option<Box<dyn KeyEvaluator + Send>>,
}

/// One document's entries in every index the build fills.
struct Found {
    plan: Arc<Plan>,
    values: Option<DocValues>,
    /// Its words, per full-text index of the plan.
    texts: Vec<DocWords>,
    ranges: Ranges,
}

/// One document's range index entries, or what finds them.
enum Ranges {
    /// Per range index of the plan.
    Found(Vec<RangeEntries>),
    /// The evaluator does not leave the database's thread: the decoded
    /// document and its postings.
    Later(Arc<StoredDocument>, Vec<(PathId, OrdPath)>),
}

type Finds = Pipeline<Helper, (EncodedDocument, Arc<Plan>), std::result::Result<Found, IndexError>>;

/// A helper's work: decodes the document once and finds its entries in
/// every index. Needs no storage.
fn find(
    helper: &mut Helper,
    (doc, plan): (EncodedDocument, Arc<Plan>),
) -> std::result::Result<Found, IndexError> {
    let doc = Arc::new(doc.decode(&plan.names)?);
    let postings = plan.table.postings_of(&doc)?;
    let texts = plan
        .texts
        .iter()
        .map(|r| r.read(&mut helper.buffers, &doc, &postings))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let ranges = match &plan.evaluators {
        _ if plan.ranges.is_empty() => Ranges::Found(Vec::new()),
        Some(make) => {
            let eval = helper.evaluator.get_or_insert_with(|| make());
            let entries = plan
                .ranges
                .iter()
                .map(|k| k.entries(&**eval, &postings, &doc))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ranges::Found(entries)
        }
        None => Ranges::Later(Arc::clone(&doc), postings.clone()),
    };
    // Last: it takes the postings.
    let values = if plan.values {
        Some(DocValues::of(&doc, postings)?)
    } else {
        None
    };
    Ok(Found {
        plan,
        values,
        texts,
        ranges,
    })
}

pub(crate) fn helper_failed(e: pipeline::PipelineFailed) -> CatalogError {
    corrupt(e.to_string())
}

fn busy(what: &str) -> CatalogError {
    CatalogError::Txn(TxnError::Busy(what.into()))
}

/// Marks the catalog as building until dropped, however the build ends.
struct Building<'a>(&'a Cell<bool>);

impl Drop for Building<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// The builders one pass feeds.
struct Builders<'a, F: Fs + Clone> {
    values: ValueRebuild<F>,
    texts: Vec<FullTextBuild<'a, F>>,
    ranges: Option<RangeRebuild<'a, F>>,
    eval: Rc<dyn KeyEvaluator>,
}

impl<F: Fs + Clone> Builders<'_, F> {
    /// Hands one document's entries to the builders: those written in
    /// transactions go in `txn`.
    async fn take(&mut self, txn: Option<&Txn<F>>, found: Found) -> Result<()> {
        let Found {
            plan,
            values,
            texts,
            ranges,
        } = found;
        if let Some(v) = values {
            self.values.push(v).await?;
        }
        let entries = match ranges {
            Ranges::Found(e) => e,
            Ranges::Later(doc, postings) => plan
                .ranges
                .iter()
                .map(|k| k.entries(&*self.eval, &postings, &doc))
                .collect::<std::result::Result<Vec<_>, _>>()?,
        };
        if texts.is_empty() && entries.is_empty() {
            return Ok(());
        }
        let txn = txn.ok_or_else(|| corrupt("index entries to write outside a transaction"))?;
        for (n, words) in texts.into_iter().enumerate() {
            let build = self
                .texts
                .get_mut(plan.first_text + n)
                .ok_or_else(|| corrupt("words of a full-text index that is not being built"))?;
            build.add_words(txn, words).await?;
        }
        if let Some(build) = &mut self.ranges {
            for e in entries {
                build.push(txn, e).await?;
            }
        }
        Ok(())
    }
}

/// Bytes of disk a build takes for each stored byte of a document while it
/// runs. The new value index takes 1.8 in the dictionary benchmark
/// (`docs/guide/measurements.md`), and the runs it is sorted in are there
/// beside it.
const VALUE_SPACE: u64 = 3;
/// The same for all range indexes, 0.9 there, and for all full-text
/// indexes, 0.5 there.
const RANGE_SPACE: u64 = 1;
const TEXT_SPACE: u64 = 1;
/// The same for a document whose value entries are only copied.
const KEPT_SPACE: u64 = 2;

impl<F: Fs + Clone> Catalog<F> {
    /// [`build_space`](Self::build_space).
    pub(crate) async fn space_to_build(&self) -> Result<Option<u64>> {
        let marks = self.deferred().await?;
        if marks.is_empty() {
            return Ok(None);
        }
        let s = self.db.snapshot();
        let mut space = 0u64;
        for c in self.collections(&s).await? {
            let values = c.settings.path_index;
            let each = match marks.get(&c.id) {
                None => u64::from(values) * KEPT_SPACE,
                Some(all) => {
                    let texts = *all && !self.fulltexts_of(&s, c.id).await?.is_empty();
                    let ranges = *all && !self.indexes_of(&s, c.id).await?.is_empty();
                    u64::from(values) * VALUE_SPACE
                        + u64::from(texts) * TEXT_SPACE
                        + u64::from(ranges) * RANGE_SPACE
                }
            };
            if each > 0 {
                let docs = self.documents(&s, &c.name).await?;
                let stored: u64 = docs.iter().map(|d| d.size).sum();
                space = space.saturating_add(stored.saturating_mul(each));
            }
        }
        Ok(Some(space))
    }

    /// What a build with the deferred marks `marks` covers in `s`: the
    /// collections whose value entries it builds (every indexed one with
    /// `all`, else the marked ones), with the full-text and range indexes
    /// of those a bulk import marked, and the documents whose value
    /// entries it keeps.
    async fn build_work(
        &self,
        s: &Snapshot,
        marks: &BTreeMap<u64, bool>,
        all: bool,
    ) -> Result<Work> {
        let mut work = Work {
            built: Vec::new(),
            keep: HashSet::new(),
        };
        for c in self.collections(s).await? {
            let mark = marks.get(&c.id).copied();
            let values = c.settings.path_index && (all || mark.is_some());
            let (texts, ranges) = if mark == Some(true) {
                (
                    self.fulltexts_of(s, c.id).await?,
                    self.indexes_of(s, c.id).await?,
                )
            } else {
                (Vec::new(), Vec::new())
            };
            let build = values || !texts.is_empty() || !ranges.is_empty();
            if !build && !c.settings.path_index {
                // Nothing to build, and no value entries to keep: those it
                // had go with the rebuild.
                continue;
            }
            // In ID order: a full-text build takes them so, and its
            // postings then go straight into packed records.
            let mut docs: Vec<(u64, u64)> = self
                .documents(s, &c.name)
                .await?
                .into_iter()
                .filter(|d| d.kind == DocumentKind::Xml)
                .map(|d| (d.id, d.version))
                .collect();
            docs.sort_unstable();
            let (docs, versions): (Vec<u64>, Vec<u64>) = docs.into_iter().unzip();
            if build {
                work.built.push(Coll {
                    id: c.id,
                    docs,
                    versions,
                    values,
                    texts,
                    ranges,
                });
            } else {
                work.keep.extend(docs);
            }
        }
        Ok(work)
    }

    /// Rebuilds the value entries of every indexed collection (`all`) or
    /// of the deferred ones, builds the full-text and range indexes of
    /// the collections a bulk import deferred, all in one pass over the
    /// documents (see the [module](self) documentation), then clears the
    /// deferred marks it saw.
    ///
    /// Each full-text index is cleared first and filled in transactions
    /// of [`BATCH_DOCS`] documents; each range index's entries are sorted
    /// and written in place, page by page, as the value index's are. A
    /// build cut short is simply done again: the marks are cleared only
    /// once every index is durable.
    ///
    /// # Errors
    /// [`TxnError::Busy`] while a transaction runs, another build, a
    /// rebuild or a backup is under way, a snapshot is in use that the
    /// build would leave behind, or the documents or indexes changed while
    /// it ran;
    /// storage errors. The marks then stay.
    pub(crate) async fn rebuild_values(&self, all: bool) -> Result<()> {
        // One at a time: a second build would remove the run files of the
        // first.
        if self.building.replace(true) {
            return Err(busy("the indexes are being built"));
        }
        let _building = Building(&self.building);
        let marks = self.deferred().await?;
        if !all && marks.is_empty() {
            return Ok(());
        }
        // A first look, for whether the build commits and how many
        // builders share its memory.
        let (commits, builders) = {
            let s = self.db.snapshot();
            let work = self.build_work(&s, &marks, all).await?;
            (work.commits(), work.builders())
        };
        let memory = (BUILD_MEMORY / builders).max(MIN_BUILDER_MEMORY);
        let mut values;
        let s = if commits {
            // The transactions of the build itself cannot run with
            // transactions held off, so it asks that nothing else is under
            // way, and checks what it built before the swap.
            self.db.check_idle().await?;
            // The build gives every document its entries, so none may be
            // left to get them again.
            self.index_pending().await?;
            values = self.values.rebuild_later(memory).await?;
            self.db.snapshot()
        } else {
            // Nothing can change from here on.
            values = self.values.rebuild(memory).await?;
            values.hold().await?.clone()
        };
        let work = self.build_work(&s, &marks, all).await?;
        if work.commits() && !commits {
            return Err(busy("the indexes to build changed"));
        }
        // Read after the snapshot, so they have every name and path its
        // documents use; helper threads decode the documents with them.
        let names = self.nodes.name_table().await?;
        let table = self.paths.table();
        let eval = self.evaluator.borrow().clone();
        let evaluators = eval.for_threads();

        // What the build replaces in transactions goes first.
        let mut text_handles = Vec::new();
        let mut range_ids = Vec::new();
        let mut plans = Vec::new();
        for c in &work.built {
            let first_text = text_handles.len();
            let mut texts = Vec::new();
            for i in &c.texts {
                let txn = self.db.begin().await?;
                self.fulltext.clear(&txn, i.id).await?;
                txn.commit().await?;
                let h = self.fulltext_handle(i)?;
                texts.push(FullTextReader::new(&h, &self.paths));
                text_handles.push(h);
            }
            let mut ranges = Vec::new();
            for i in &c.ranges {
                let txn = self.db.begin().await?;
                self.ranges.clear_documents(&txn, i.id).await?;
                txn.commit().await?;
                ranges.push(RangeKeys::new(&*self.range_handle(i)?, &self.paths));
                range_ids.push(i.id);
            }
            plans.push(Arc::new(Plan {
                names: names.clone(),
                table: table.clone(),
                values: c.values,
                texts,
                first_text,
                ranges,
                evaluators: evaluators.clone(),
            }));
        }
        let mut builders = Builders {
            values,
            texts: text_handles
                .iter()
                .map(|h| self.fulltext.build(h, memory))
                .collect(),
            ranges: if range_ids.is_empty() {
                None
            } else {
                Some(self.ranges.rebuild(range_ids, memory).await?)
            },
            eval,
        };

        // The pass.
        let threads = self
            .build_threads()
            .unwrap_or_else(pipeline::default_threads);
        let mut finds: Finds = Pipeline::new(threads, IN_FLIGHT, "urdr-index-build", find);
        let mut txn = if commits {
            Some(self.db.begin().await?)
        } else {
            None
        };
        let mut in_txn = 0;
        for (c, plan) in work.built.iter().zip(&plans) {
            for &d in &c.docs {
                let Some(doc) = self.nodes.read_encoded(&s, d).await? else {
                    continue;
                };
                let done = finds.push((doc, Arc::clone(plan))).map_err(helper_failed)?;
                if let Some(found) = done {
                    builders.take(txn.as_ref(), found?).await?;
                }
                // Only documents with entries to write count.
                in_txn += usize::from(c.commits());
                if in_txn == BATCH_DOCS {
                    in_txn = 0;
                    if let Some(t) = txn.take() {
                        t.commit().await?;
                        txn = Some(self.db.begin().await?);
                    }
                }
            }
        }
        while finds.pending() > 0 {
            let found = finds.take_next().map_err(helper_failed)?;
            builders.take(txn.as_ref(), found?).await?;
        }
        drop(finds);
        let Builders {
            mut values,
            texts,
            ranges,
            ..
        } = builders;
        let committed = txn.is_some();
        if let Some(txn) = txn {
            for build in texts {
                build.finish(&txn).await?;
            }
            txn.commit().await?;
        }
        // The swaps need no snapshot older than the newest commit.
        drop(s);
        if committed {
            // The pages the transactions changed go to disk now, together:
            // the swaps fill the page cache with new pages, and would
            // otherwise push these out one at a time (at 1 GB of
            // dictionary, the range index's pages then took 12 s to
            // fill, not 3 s). Each swap checkpoints anyway.
            self.db.checkpoint().await?;
        }
        if let Some(ranges) = ranges {
            ranges.finish().await?;
        }

        // Transactions are held off from here on. What was read must be
        // what is there now: a document stored, replaced or deleted
        // meanwhile would be missing from the indexes, or be in them
        // still.
        let now = values.hold().await?.clone();
        let check = self.build_work(&now, &marks, all).await?;
        drop(now);
        if !check.same(&work) {
            return Err(busy(
                "documents or indexes changed while the deferred indexes were built",
            ));
        }
        if all {
            values.finish().await?;
        } else {
            values.finish_keeping(|d| check.keep.contains(&d)).await?;
        }
        // No document can be stored between the swap and the cleared
        // marks, and the marks' removal is logged after the swaps, so it
        // is never durable without them: a crash before leaves the marks,
        // and the next open builds again. A mark set meanwhile stays.
        let trees = self.db.trees();
        for id in marks.keys() {
            self.deferred_tree.delete(trees, &id.to_be_bytes()).await?;
        }
        trees.flush_log().await?;
        drop(values);
        Ok(())
    }
}
