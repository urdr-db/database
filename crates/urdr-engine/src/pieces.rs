//! The documents of collections, read as the query comes to them
//! (decision `collection-pieces`).
//!
//! A query over a collection used to have every document of it in memory
//! before it ran, for as long as it ran: 1 GB of dictionary XML took 8.5
//! GB. Most such queries look at one document at a time. So when a query
//! needs more than a little of its collections, the database's thread
//! only lists the documents ([`crate::available::read`]) and pins the
//! snapshot, as it does for documents named by a computed address
//! (decision `late-reads`), and the evaluator asks for each document when
//! it comes to it, through [`LateItems`].
//!
//! What a query must not be able to tell:
//!
//! - **Identity.** A document is one tree for the whole query, however
//!   often it is read: it is let go when nothing holds a node of it any
//!   more, and read again under the same mark ([`urdr_xdm::TreeMark`]).
//!   While anything holds a node, every asker gets the same tree.
//! - **Order.** The documents stand in the order of their addresses among
//!   the trees of the query, whichever thread reads which first
//!   ([`urdr_xdm::Place::named`]).
//! - **Moment.** All are read in the snapshot they were listed in. If it
//!   is gone, the read fails; it is never taken anew.
//!
//! Documents are fetched some at a time ([`WINDOW_BYTES`]), those the
//! asker says it will come to next, so a collection of many small
//! documents does not cost a job of the database's thread for each. Each
//! is decoded by the thread that asks for it, so the turns of a loop on
//! several threads decode side by side.
//!
//! A query that comes to a document a second time after letting it go
//! will likely come a third time (a loop over a collection inside another
//! loop). So a document that was read again is kept until the query ends,
//! as long as the query's memory limit has room: such a query costs two
//! reads of each document and not one for every turn.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use urdr_nodestore::{NameTable, OrdPath, StoredDocument};
use urdr_xdm::{LocalTree, NodeHandle, Place, TreeId, TreeMark, TreeSource};
use urdr_xq_exec::{DynamicError, LateItems};
use urdr_xq_plan::Span;

use crate::doc_cache::DocCache;
use crate::doc_reads::{Encoded, Want};
use crate::error::EngineError;
use crate::resources::storage_error;
use crate::worker::Worker;

/// Stored bytes of the documents that are fetched together.
const WINDOW_BYTES: u64 = 512 * 1024;

/// How many documents are fetched together at most.
const WINDOW_DOCS: usize = 64;

/// How many windows of fetched documents that no one has asked for yet
/// are kept: a query that turns elsewhere leaves its last window behind.
const WINDOWS_AHEAD: usize = 8;

/// How many documents the query looked at last are held, so that the next
/// node of one is found without decoding it again, and how many stored
/// bytes they may have together.
const RECENT_DOCS: usize = 8;
const RECENT_BYTES: u64 = 4 << 20;

/// A document to read as the query comes to it, as the database's thread
/// lists it.
#[derive(Debug)]
pub(crate) struct Listed {
    pub(crate) path: String,
    /// Its content ID in the node store.
    pub(crate) id: u64,
    /// Its stored size.
    pub(crate) size: u64,
    /// The nodes to read it in part for (decision `partial-reads`), or
    /// `None` to read it whole.
    pub(crate) part: Option<Vec<OrdPath>>,
}

struct Doc {
    listed: Listed,
    uri: Arc<str>,
    /// What the document's tree is known by, however often it is read.
    mark: OnceLock<TreeMark>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Its chunks, fetched ahead and not decoded yet.
    fetched: Option<(Encoded, NameTable)>,
    /// The tree last made of it, while anything holds it.
    tree: Weak<StoredDocument>,
    /// How many times it was decoded.
    reads: u32,
    /// The tree, once it was read again.
    kept: Option<Arc<StoredDocument>>,
}

/// What the threads of the query share besides the documents.
#[derive(Default)]
struct Shared {
    /// The documents looked at last, newest last.
    recent: VecDeque<(usize, Arc<StoredDocument>)>,
    /// The documents fetched ahead, in windows, oldest first.
    ahead: VecDeque<Vec<usize>>,
}

/// The documents a query reads piece by piece from one database.
pub(crate) struct Pieces {
    worker: Arc<Worker>,
    /// The pinned snapshot they are read in.
    pin: u64,
    /// The documents in the order of their paths.
    docs: Vec<Doc>,
    /// The place the documents stand under, each by its address.
    under: Place,
    kept: Arc<DocCache>,
    /// The bytes of the documents this query found in `kept` or put
    /// there. When they fill it, the query puts no more there: a
    /// collection larger than the cache would only push its own first
    /// documents out before the next request asks for them.
    in_cache: AtomicU64,
    /// The query's memory limit, and the stored bytes of the documents it
    /// has now: the trees that something holds.
    memory: Option<u64>,
    live: Arc<AtomicU64>,
    shared: Mutex<Shared>,
    /// Held by the thread that fetches the next window.
    fetching: Mutex<()>,
}

impl std::fmt::Debug for Pieces {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pieces")
            .field("docs", &self.docs.len())
            .finish_non_exhaustive()
    }
}

impl Doc {
    fn size(&self) -> u64 {
        self.listed.size
    }
}

/// The stored bytes of a tree the query has, counted until it is dropped
/// with the tree.
struct Live(Arc<AtomicU64>, u64);

impl Live {
    fn new(all: &Arc<AtomicU64>, bytes: u64) -> Live {
        all.fetch_add(bytes, Ordering::Relaxed);
        Live(Arc::clone(all), bytes)
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.0.fetch_sub(self.1, Ordering::Relaxed);
    }
}

fn root_of(tree: &Arc<StoredDocument>) -> NodeHandle {
    let root = tree.root();
    NodeHandle::new(Arc::clone(tree) as Arc<dyn TreeSource>, root)
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing is written halfway under any of these locks.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pieces {
    /// The documents `listed`, which are in the order of their paths, of
    /// database `db`, whose thread is `worker` and has pinned the
    /// snapshot `pin` they were listed in. `under` is the place of the
    /// documents the query reads late.
    pub(crate) fn new(
        db: &str,
        worker: Arc<Worker>,
        pin: u64,
        listed: Vec<Listed>,
        under: Place,
        kept: Arc<DocCache>,
        memory: Option<usize>,
    ) -> Self {
        Self {
            in_cache: AtomicU64::new(0),
            docs: listed
                .into_iter()
                .map(|listed| Doc {
                    uri: crate::available::join(db, &listed.path).into(),
                    listed,
                    mark: OnceLock::new(),
                    state: Mutex::default(),
                })
                .collect(),
            worker,
            pin,
            under,
            kept,
            memory: memory.map(|m| u64::try_from(m).unwrap_or(u64::MAX)),
            live: Arc::default(),
            shared: Mutex::default(),
            fetching: Mutex::new(()),
        }
    }

    /// Takes over the document `path`, which was read before the query ran
    /// and stays for as long as it runs: its tree, as this query's tree of
    /// that document.
    pub(crate) fn adopt(&self, path: &str, read: StoredDocument) -> Arc<StoredDocument> {
        let Some(doc) = self.position(path).and_then(|at| self.docs.get(at)) else {
            return Arc::new(read);
        };
        let tree = Arc::new(read.at(self.mark(doc)));
        locked(&doc.state).tree = Arc::downgrade(&tree);
        tree
    }

    fn mark<'d>(&self, doc: &'d Doc) -> &'d TreeMark {
        doc.mark
            .get_or_init(|| TreeMark::at(self.under.named(&doc.uri)))
    }

    /// Which document has the path `path`.
    pub(crate) fn position(&self, path: &str) -> Option<usize> {
        self.docs
            .binary_search_by(|d| d.listed.path.as_str().cmp(path))
            .ok()
    }

    /// The document node of document `at`, if the query has its tree.
    pub(crate) fn at_hand(&self, at: usize) -> Option<NodeHandle> {
        let tree = self.docs.get(at)?.state.try_lock().ok()?.tree.upgrade()?;
        Some(root_of(&tree))
    }

    /// The document node of document `at`, read now if the query does
    /// not have it; `next` are the documents that will be asked for after
    /// it, in that order.
    pub(crate) fn root(
        &self,
        at: usize,
        next: impl Iterator<Item = usize>,
    ) -> Result<NodeHandle, DynamicError> {
        self.tree(at, next).map(|tree| root_of(&tree))
    }

    fn tree(
        &self,
        at: usize,
        next: impl Iterator<Item = usize>,
    ) -> Result<Arc<StoredDocument>, DynamicError> {
        let doc = self
            .docs
            .get(at)
            .ok_or_else(|| crate::available::unavailable("the collection has no such document"))?;
        if let Some(tree) = locked(&doc.state).tree.upgrade() {
            return Ok(tree);
        }
        // An earlier request may have read it (decision
        // `document-cache`).
        let mut read = self.cached(doc);
        let mut next = Some(next);
        let mut state = loop {
            let state = locked(&doc.state);
            // Another thread may have made the tree meanwhile. The one
            // that makes it holds the document's lock until it has:
            // whoever asks for the document waits for that and gets the
            // same tree.
            if let Some(tree) = state.tree.upgrade() {
                return Ok(tree);
            }
            if read.is_some() || state.fetched.is_some() {
                break state;
            }
            // Fetched chunks may be dropped again before this thread
            // has the lock ([`WINDOWS_AHEAD`]): then once more.
            drop(state);
            self.fetch(at, next.take().into_iter().flatten())
                .map_err(|e| crate::late::late_error(&doc.uri, &doc.uri, &e))?;
        };
        // Decoding makes a tree with a number of its own, which the mark
        // replaces: it must not count as one this thread made, since
        // which thread reads a document must not be seen.
        let made = TreeId::made_here();
        let tree = self.make(doc, &mut state, &mut read);
        TreeId::made_here_back(made);
        let tree = tree?;
        drop(state);
        self.looked_at(at, &tree);
        Ok(tree)
    }

    /// The tree of `doc` an earlier request kept, if there is one.
    fn cached(&self, doc: &Doc) -> Option<Arc<StoredDocument>> {
        // One read in part has other nodes than the whole one.
        if doc.listed.part.is_some() {
            return None;
        }
        self.kept
            .get(self.worker.incarnation, doc.listed.id, &doc.uri)
    }

    /// Whether `bytes` more fit in the cache beside what this query has
    /// there ([`Self::in_cache`]), which they are then counted in.
    fn fits_cache(&self, bytes: u64) -> bool {
        let used = self.in_cache.fetch_add(bytes, Ordering::Relaxed);
        let fits = used.saturating_add(bytes) <= self.kept.max();
        if !fits {
            self.in_cache.fetch_sub(bytes, Ordering::Relaxed);
        }
        fits
    }

    /// Makes the tree of `doc`: of `read`, which an earlier request
    /// kept, or of its chunks in `state`.
    fn make(
        &self,
        doc: &Doc,
        state: &mut State,
        read: &mut Option<Arc<StoredDocument>>,
    ) -> Result<Arc<StoredDocument>, DynamicError> {
        // Counted before it is made, and given back with the tree.
        let held = self.count(doc)?;
        let error = |e: EngineError| crate::late::late_error(&doc.uri, &doc.uri, &e);
        let of_query = match read.take() {
            Some(read) => {
                if state.reads == 0 {
                    self.fits_cache(crate::doc_cache::estimate(doc.listed.size, &read));
                }
                read.again()
            }
            None => {
                let (chunks, names) = state
                    .fetched
                    .take()
                    .ok_or_else(|| error(storage_error("the document's chunks were dropped")))?;
                let read = chunks
                    .decode(&names)
                    .map_err(error)?
                    .with_document_uri(Arc::clone(&doc.uri));
                let bytes = crate::doc_cache::estimate(doc.listed.size, &read);
                if doc.listed.part.is_none() && self.fits_cache(bytes) {
                    let read = Arc::new(read);
                    self.kept.keep(
                        self.worker.incarnation,
                        doc.listed.id,
                        &doc.uri,
                        &read,
                        bytes,
                    );
                    read.again()
                } else {
                    read
                }
            }
        };
        let tree = Arc::new(of_query.at(self.mark(doc)));
        let _ = tree.keep_until_dropped(Box::new(held));
        state.tree = Arc::downgrade(&tree);
        state.reads = state.reads.saturating_add(1);
        if state.reads > 1 {
            state.kept = Some(Arc::clone(&tree));
        }
        Ok(tree)
    }

    /// Counts the document's stored size among those the query has now,
    /// which must fit in its memory limit together. When there is no room,
    /// what is only held to save time goes first.
    fn count(&self, doc: &Doc) -> Result<Live, DynamicError> {
        let held = Live::new(&self.live, doc.size());
        let over = || {
            self.memory
                .filter(|max| self.live.load(Ordering::Relaxed) > *max)
        };
        if over().is_none() {
            return Ok(held);
        }
        let recent = std::mem::take(&mut locked(&self.shared).recent);
        drop(recent);
        for other in &self.docs {
            // A document whose lock is taken is being read: not kept.
            let kept = other.state.try_lock().ok().and_then(|mut s| s.kept.take());
            drop(kept);
        }
        match over() {
            None => Ok(held),
            Some(max) => Err(DynamicError::urdr(
                "LIMT0001",
                format!(
                    "the stored documents this query holds at the same time take more than \
                     the query memory limit of {max} bytes; narrow the query, or let it finish \
                     with one document before it goes on to the next"
                ),
                Span::default(),
            )),
        }
    }

    /// Holds the tree of document `at` for a while.
    fn looked_at(&self, at: usize, tree: &Arc<StoredDocument>) {
        let mut dropped = Vec::new();
        {
            let mut shared = locked(&self.shared);
            shared.recent.push_back((at, Arc::clone(tree)));
            let mut bytes = 0u64;
            let mut fits = 0usize;
            for (i, _) in shared.recent.iter().rev() {
                bytes = bytes.saturating_add(self.docs.get(*i).map_or(0, Doc::size));
                if bytes > RECENT_BYTES || fits == RECENT_DOCS {
                    break;
                }
                fits += 1;
            }
            while shared.recent.len() > fits {
                dropped.extend(shared.recent.pop_front());
            }
        }
        // A large tree takes time to free: not under the lock.
        drop(dropped);
    }

    /// Fetches the chunks of document `at`, unless another thread did
    /// meanwhile, and of the documents of `next` after it that fit in one
    /// window and are not at hand.
    fn fetch(&self, at: usize, next: impl Iterator<Item = usize>) -> Result<(), EngineError> {
        let _one = locked(&self.fetching);
        {
            let state = locked(&self.docs[at].state);
            if state.fetched.is_some() || state.tree.strong_count() > 0 {
                return Ok(());
            }
        }
        let mut window = vec![at];
        let mut bytes = self.docs[at].size();
        for i in next.take(WINDOW_DOCS - 1) {
            let Some(doc) = self.docs.get(i) else { break };
            if self.cached(doc).is_some() {
                continue;
            }
            bytes = bytes.saturating_add(doc.size());
            if bytes > WINDOW_BYTES {
                break;
            }
            // A document whose lock is taken is being decoded.
            let wanted = doc
                .state
                .try_lock()
                .is_ok_and(|s| s.fetched.is_none() && s.tree.strong_count() == 0);
            if wanted && !window.contains(&i) {
                window.push(i);
            }
        }
        let wants: Vec<Want> = window
            .iter()
            .map(|&i| {
                let d = &self.docs[i].listed;
                Want {
                    id: d.id,
                    name: d.path.clone(),
                    part: d.part.clone(),
                }
            })
            .collect();
        let pin = self.pin;
        let first = self.worker.call(move |ctx| {
            Box::pin(async move {
                let snapshot = ctx.pins.get(pin).ok_or_else(|| {
                    storage_error("the snapshot of the query's collections was closed")
                })?;
                crate::doc_reads::start(ctx, snapshot, crate::txns::Scope::Auto, wants).await
            })
        })?;
        let (chunks, names) = crate::doc_reads::gather(&self.worker, first)?;
        for (&i, chunks) in window.iter().zip(chunks) {
            locked(&self.docs[i].state).fetched = Some((chunks, names.clone()));
        }
        let old = {
            let mut shared = locked(&self.shared);
            shared.ahead.push_back(window);
            (shared.ahead.len() > WINDOWS_AHEAD)
                .then(|| shared.ahead.pop_front())
                .flatten()
        };
        for i in old.into_iter().flatten() {
            if let Ok(mut state) = self.docs[i].state.try_lock() {
                state.fetched = None;
            }
        }
        Ok(())
    }
}

/// The documents of a collection, for `fn:collection`.
#[derive(Debug)]
pub(crate) struct Documents {
    pieces: Arc<Pieces>,
    /// Which documents of `pieces`, in order.
    which: Vec<usize>,
}

impl Documents {
    pub(crate) fn new(pieces: Arc<Pieces>, which: Vec<usize>) -> Self {
        Self { pieces, which }
    }
}

impl LateItems for Documents {
    fn len(&self) -> usize {
        self.which.len()
    }

    fn read(&self, at: usize, _most: usize) -> Result<Vec<NodeHandle>, DynamicError> {
        let Some((&doc, next)) = self.which.get(at..).and_then(<[usize]>::split_first) else {
            return Ok(Vec::new());
        };
        Ok(vec![self.pieces.root(doc, next.iter().copied())?])
    }
}

/// The nodes an index scan found, for a path over a collection.
#[derive(Debug)]
pub(crate) struct Found {
    pieces: Arc<Pieces>,
    /// Which document of `pieces`, and the labels of its nodes, in order.
    hits: Vec<(usize, Vec<OrdPath>)>,
    /// How many nodes there are up to the end of each entry of `hits`.
    ends: Vec<usize>,
}

impl Found {
    pub(crate) fn new(pieces: Arc<Pieces>, hits: Vec<(usize, Vec<OrdPath>)>) -> Self {
        let ends = hits
            .iter()
            .scan(0usize, |sum, (_, labels)| {
                *sum += labels.len();
                Some(*sum)
            })
            .collect();
        Self { pieces, hits, ends }
    }
}

impl LateItems for Found {
    fn len(&self) -> usize {
        self.ends.last().copied().unwrap_or(0)
    }

    fn read(&self, at: usize, most: usize) -> Result<Vec<NodeHandle>, DynamicError> {
        let entry = self.ends.partition_point(|end| *end <= at);
        let (Some((doc, labels)), Some(end)) = (self.hits.get(entry), self.ends.get(entry)) else {
            return Ok(Vec::new());
        };
        let next = self.hits[entry + 1..].iter().map(|(doc, _)| *doc);
        let tree = self.pieces.tree(*doc, next)?;
        let nodes = LocalTree::new(Arc::clone(&tree) as Arc<dyn TreeSource>);
        let from = labels.len() - (end - at);
        labels[from..]
            .iter()
            .take(most)
            .map(|label| {
                tree.find(label).map(|key| nodes.node(key)).ok_or_else(|| {
                    let uri = tree.document_uri(tree.root()).unwrap_or_default();
                    crate::late::late_error(
                        &uri,
                        &uri,
                        &storage_error("an index names a node the document does not have"),
                    )
                })
            })
            .collect()
    }
}
