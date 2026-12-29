//! The path summary and the path index.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use urdr_bufmgr::btree::BTree;
use urdr_io::Fs;
use urdr_nodestore::record::{Body, Record};
use urdr_nodestore::{Name, OrdPath, StoredDocument};

use crate::check::{Compared, Ordered, Records, Tally};
use crate::edit::{DocEdit, HeadChanges, Paths};
use crate::lists;
use crate::sort::Sorter;
use urdr_txn::{Database, Snapshot, Txn, TxnError, VTree, prefix_end};

pub use urdr_fulltext_core::path::{NameTest, NodeTest, Step, StepAxis};

/// What went wrong in an index.
#[derive(Debug)]
pub enum IndexError {
    /// The transaction layer or storage failed.
    Txn(TxnError),
    /// Stored index data does not have the expected shape.
    Corrupt(String),
    /// An index definition or a lookup bound is not valid.
    Definition(String),
    /// A key expression failed on a node, so the document cannot be
    /// indexed.
    Evaluation(String),
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Txn(e) => write!(f, "{e}"),
            Self::Corrupt(w) => write!(f, "corrupt index: {w}"),
            Self::Definition(w) => write!(f, "invalid index definition: {w}"),
            Self::Evaluation(w) => write!(f, "index key failed: {w}"),
        }
    }
}

impl std::error::Error for IndexError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Txn(e) => Some(e),
            Self::Corrupt(_) | Self::Definition(_) | Self::Evaluation(_) => None,
        }
    }
}

impl From<urdr_fulltext_core::TextError> for IndexError {
    fn from(e: urdr_fulltext_core::TextError) -> Self {
        match e {
            urdr_fulltext_core::TextError::Definition(w) => Self::Definition(w),
            urdr_fulltext_core::TextError::Corrupt(w) => Self::Corrupt(w),
        }
    }
}

impl From<TxnError> for IndexError {
    fn from(e: TxnError) -> Self {
        Self::Txn(e)
    }
}

impl From<urdr_nodestore::NodeStoreError> for IndexError {
    fn from(e: urdr_nodestore::NodeStoreError) -> Self {
        match e {
            urdr_nodestore::NodeStoreError::Txn(e) => Self::Txn(e),
            other => Self::Corrupt(other.to_string()),
        }
    }
}

impl From<urdr_storage_api::StorageError> for IndexError {
    fn from(e: urdr_storage_api::StorageError) -> Self {
        Self::Txn(TxnError::Storage(e))
    }
}

/// Results of the index layer.
pub type Result<T> = std::result::Result<T, IndexError>;

pub(crate) fn corrupt(w: impl Into<String>) -> IndexError {
    IndexError::Corrupt(w.into())
}

/// A path ID. 0 is the document node; it has no entries.
pub type PathId = u32;

/// One step of a stored path: kind, namespace URI (empty for none) and
/// local name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PathStep {
    /// Element or attribute.
    pub kind: NodeTest,
    /// Namespace URI; empty for no namespace.
    pub uri: String,
    /// Local name.
    pub local: String,
}

/// Whether name test `t` matches stored step `s`.
fn name_matches(t: &NameTest, s: &PathStep) -> bool {
    t.uri.as_ref().is_none_or(|u| *u == s.uri) && t.local.as_ref().is_none_or(|l| *l == s.local)
}

/// One indexed node: its document and label. Postings sort in document
/// order within a document.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Posting {
    /// The document ID in the node store.
    pub doc: u64,
    /// The node's label.
    pub label: OrdPath,
}

const BY_STEP: u8 = b'p';
const BY_ID: u8 = b'i';

/// Most bytes of labels one entry of the path index holds after its key's
/// label (decision `path-index-lists`). A B+tree entry holds about 1 KB.
pub(crate) const LIST_BYTES: usize = 768;
/// Version of the entry layout. Entries of another layout are rebuilt
/// when the catalog opens (`is_current`).
const LAYOUT_VERSION: u32 = 2;
const LAYOUT_KEY: &[u8] = b"layout";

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
            .ok_or_else(|| corrupt("index list is cut short"))?;
        *at += 1;
        v |= usize::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(corrupt("index list has a bad length"))
}

/// Whether `more` may be appended to `list`, the value of the entry
/// keyed `key`: the entry must still fit in a B+tree entry. Lists are
/// also closed at [`LIST_BYTES`], but that alone let a long key, or a
/// long last node (a value index node keeps up to 200 bytes of its
/// value), pass the limit. Every document stored before this check kept
/// within it, so its lists are cut as before, and removing it finds
/// their keys.
pub(crate) fn fits(key: &[u8], list: &[u8], more: &[u8]) -> bool {
    list.len() + more.len() <= VTree::max_value(key.len())
}

/// Appends `label` as its shared prefix with `prev` and the rest.
pub(crate) fn put_label(prev: &[u8], label: &[u8], out: &mut Vec<u8>) {
    let shared = prev.iter().zip(label).take_while(|(a, b)| a == b).count();
    put_varint(shared, out);
    put_varint(label.len() - shared, out);
    out.extend_from_slice(&label[shared..]);
}

/// What the keys of document `doc`'s lists on `path` start with, before
/// the first label.
fn list_head(path: PathId, doc: u64) -> Vec<u8> {
    let mut k = Vec::with_capacity(12);
    k.extend_from_slice(&path.to_be_bytes());
    k.extend_from_slice(&doc.to_be_bytes());
    k
}

/// The entries one document's nodes on one path take: each key holds the
/// first label of a list, its value the labels after it, in order.
fn lists(path: PathId, doc: u64, labels: &[OrdPath]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut w = ListWriter::new(doc);
    let mut out: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for label in labels {
        out.extend(w.push(path, label.as_bytes()));
    }
    out.extend(w.finish());
    out
}

/// Makes [`lists`] one label at a time, from labels in path order and,
/// within a path, in document order: hands back each entry once it is
/// closed.
struct ListWriter {
    doc: u64,
    path: Option<PathId>,
    open: Option<(Vec<u8>, Vec<u8>)>,
    prev: Vec<u8>,
    more: Vec<u8>,
}

impl ListWriter {
    fn new(doc: u64) -> Self {
        Self {
            doc,
            path: None,
            open: None,
            prev: Vec::new(),
            more: Vec::new(),
        }
    }

    /// Adds `label` on `path`; returns the entry it closed, if any.
    fn push(&mut self, path: PathId, label: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
        let mut closed = None;
        if self.path != Some(path) {
            closed = self.open.take();
            self.path = Some(path);
            self.prev.clear();
        }
        self.more.clear();
        put_label(&self.prev, label, &mut self.more);
        match &mut self.open {
            Some((k, list)) if list.len() < LIST_BYTES && fits(k, list, &self.more) => {
                list.extend_from_slice(&self.more);
            }
            open => {
                let mut k = Vec::with_capacity(12 + label.len());
                k.extend_from_slice(&path.to_be_bytes());
                k.extend_from_slice(&self.doc.to_be_bytes());
                k.extend_from_slice(label);
                closed = closed.or(open.replace((k, Vec::new())));
            }
        }
        self.prev.clear();
        self.prev.extend_from_slice(label);
        closed
    }

    /// The last entry.
    fn finish(self) -> Option<(Vec<u8>, Vec<u8>)> {
        self.open
    }
}

/// The labels of one entry: the one in its key, then those of its list.
fn labels_of(first: &[u8], list: &[u8]) -> Result<Vec<OrdPath>> {
    let label = |b: &[u8]| {
        OrdPath::from_bytes(b).map_err(|e| corrupt(format!("bad label in path index: {e}")))
    };
    let mut out = vec![label(first)?];
    let mut prev = first.to_vec();
    let mut at = 0;
    while at < list.len() {
        let shared = varint(list, &mut at)?;
        let len = varint(list, &mut at)?;
        let rest = list
            .get(at..at + len)
            .ok_or_else(|| corrupt("path index list is cut short"))?;
        if shared > prev.len() {
            return Err(corrupt("path index list shares more than its label"));
        }
        prev.truncate(shared);
        prev.extend_from_slice(rest);
        at += len;
        out.push(label(&prev)?);
    }
    Ok(out)
}

/// How many labels the list of one entry holds, after the one in its key:
/// [`labels_of`] without the labels.
fn list_len(list: &[u8]) -> Result<usize> {
    let mut n = 0;
    let mut at = 0;
    while at < list.len() {
        varint(list, &mut at)?;
        let len = varint(list, &mut at)?;
        at = at
            .checked_add(len)
            .filter(|end| *end <= list.len())
            .ok_or_else(|| corrupt("path index list is cut short"))?;
        n += 1;
    }
    Ok(n)
}

/// How many entries [`PathIndex::count_each`] reads at a time.
const COUNT_BATCH: usize = 1024;

fn kind_byte(k: NodeTest) -> u8 {
    match k {
        NodeTest::Element => 1,
        NodeTest::Attribute => 2,
    }
}

fn encode_step(parent: PathId, s: &PathStep) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + s.uri.len() + s.local.len());
    v.extend_from_slice(&parent.to_be_bytes());
    v.push(kind_byte(s.kind));
    v.extend_from_slice(&(s.uri.len() as u16).to_be_bytes());
    v.extend_from_slice(s.uri.as_bytes());
    v.extend_from_slice(s.local.as_bytes());
    v
}

fn decode_step(b: &[u8]) -> Result<(PathId, PathStep)> {
    if b.len() < 7 {
        return Err(corrupt("short path summary entry"));
    }
    let parent = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    let kind = match b[4] {
        1 => NodeTest::Element,
        2 => NodeTest::Attribute,
        k => return Err(corrupt(format!("unknown path step kind {k}"))),
    };
    let ulen = usize::from(u16::from_be_bytes([b[5], b[6]]));
    let uri = b
        .get(7..7 + ulen)
        .ok_or_else(|| corrupt("short path step"))?;
    let local = &b[7 + ulen..];
    let s = |x: &[u8]| String::from_utf8(x.to_vec()).map_err(|_| corrupt("name is not UTF-8"));
    Ok((
        parent,
        PathStep {
            kind,
            uri: s(uri)?,
            local: s(local)?,
        },
    ))
}

/// The path summary and path index of one database.
pub struct PathIndex<F: Fs + Clone> {
    db: Database<F>,
    summary: BTree,
    postings: VTree,
    meta: VTree,
    /// (parent, step) -> path ID.
    ids: RefCell<HashMap<(PathId, PathStep), PathId>>,
    /// path ID -> (parent, step).
    paths: RefCell<HashMap<PathId, (PathId, PathStep)>>,
    next: Cell<PathId>,
    pending: RefCell<HashSet<PathId>>,
    /// [`match_paths`](Self::match_paths) answers by path expression, so
    /// a query does not match every known path again. Paths are only
    /// added (and taken back if writing them fails), so any change to
    /// `paths` clears it.
    matched: RefCell<HashMap<Vec<Step>, Vec<PathId>>>,
}

/// The most path expressions [`PathIndex::match_paths`] keeps answers
/// for; past it, they are all dropped and gathered again.
const MATCHED_CACHE: usize = 1024;

impl<F: Fs + Clone> fmt::Debug for PathIndex<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PathIndex")
            .field("paths", &self.paths.borrow().len())
            .finish_non_exhaustive()
    }
}

/// The path index entries of one document, collected while it is
/// stored a batch of records at a time ([`PathIndex::entries`]), so its
/// records never need to be in memory together. The entries are the
/// ones [`PathIndex::add`] writes for the whole document.
pub struct PathEntries<F: Fs + Clone> {
    doc: u64,
    walk: Walk,
    /// The entries to add; `None` when the document's are removed, for
    /// which its paths are enough.
    sorter: Option<Sorter<F>>,
}

impl<F: Fs + Clone> fmt::Debug for PathEntries<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PathEntries")
            .field("doc", &self.doc)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> PathEntries<F> {
    /// Adds the next records of the document, in document order;
    /// `names` names them by dictionary ID. New paths go into the
    /// summary. Returns the path of each of their elements and
    /// attributes, in document order, for [`ValueEntries::push`](crate::ValueEntries::push).
    ///
    /// # Errors
    /// Storage errors, or records that do not form a document.
    pub async fn push(
        &mut self,
        paths: &PathIndex<F>,
        records: &[Record],
        names: &HashMap<u32, Arc<Name>>,
    ) -> Result<Vec<(PathId, OrdPath)>> {
        self.walk.at = 0;
        let name_of = |id: u32| names.get(&id).map(|n| &**n);
        loop {
            let known = |parent: PathId, step: &PathStep| {
                let id = paths.ids.borrow().get(&(parent, step.clone())).copied()?;
                (!paths.pending.borrow().contains(&id)).then_some(id)
            };
            match self.walk.run_over(records, name_of, known)? {
                Some((parent, step)) => {
                    paths.intern(parent, &step).await?;
                }
                None => break,
            }
        }
        let postings = std::mem::take(&mut self.walk.out);
        if let Some(sorter) = &mut self.sorter {
            let mut key = Vec::new();
            for (path, label) in &postings {
                key.clear();
                key.extend_from_slice(&path.to_be_bytes());
                key.extend_from_slice(label.as_bytes());
                sorter.push(&key, &[]).await?;
            }
        }
        Ok(postings)
    }

    /// Writes the entries in `txn`, in key order.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn add(self, paths: &PathIndex<F>, txn: &Txn<F>) -> Result<()> {
        self.each(async |k, v| paths.postings.put(txn, k, v).await.map_err(Into::into))
            .await
    }

    /// Deletes the entries of the document in `txn`: one already stored,
    /// read again a batch of records at a time, to remove it
    /// ([`PathIndex::removal`]). Paths are never removed, so
    /// [`push`](Self::push) adds none.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn remove(self, paths: &PathIndex<F>, txn: &Txn<F>) -> Result<()> {
        let used = self.walk.seen.into_values().collect();
        paths.remove_lists(txn, self.doc, used).await
    }

    /// Hands each entry to `f`, in key order, then removes the run files.
    async fn each(self, mut f: impl AsyncFnMut(&[u8], &[u8]) -> Result<()>) -> Result<()> {
        let Some(sorter) = self.sorter else {
            return Ok(());
        };
        let mut merged = sorter.finish().await?;
        let mut w = ListWriter::new(self.doc);
        const ID: usize = std::mem::size_of::<PathId>();
        while let Some((k, _)) = merged.next().await? {
            let (Some(path), Some(label)) = (k.get(..ID), k.get(ID..)) else {
                return Err(corrupt("short sorted path entry"));
            };
            let path = PathId::from_be_bytes(
                path.try_into()
                    .map_err(|_| corrupt("short sorted path entry"))?,
            );
            if let Some((k, v)) = w.push(path, label) {
                f(&k, &v).await?;
            }
        }
        if let Some((k, v)) = w.finish() {
            f(&k, &v).await?;
        }
        merged.close().await
    }
}

/// A walk over a stored document's elements and attributes finding each
/// one's path, which can stop at a path it does not know and go on once
/// that path is added.
#[derive(Default)]
struct Walk {
    /// Each element and attribute walked, with its path.
    out: Vec<(PathId, OrdPath)>,
    /// Open elements: (label, path ID). The document node is path 0.
    stack: Vec<(OrdPath, PathId)>,
    /// The path of each name under each parent path met so far, so most
    /// nodes need no name lookup and no summary lookup.
    seen: HashMap<(PathId, NodeTest, u32), PathId>,
    /// The next record to walk.
    at: usize,
}

impl Walk {
    /// Walks on through `doc`, finding paths with `known`. Stops at the
    /// first node whose path `known` does not give, returning its parent
    /// path and step; `None` once every node is walked.
    fn run(
        &mut self,
        doc: &StoredDocument,
        known: impl Fn(PathId, &PathStep) -> Option<PathId>,
    ) -> Result<Option<(PathId, PathStep)>> {
        self.run_over(doc.records(), |id| doc.name_by_id(id), known)
    }

    /// [`run`](Self::run) over `records`, the next part of a document,
    /// naming them with `name_of`. The open elements carry over from one
    /// part to the next; `at` counts in `records`.
    fn run_over<'n>(
        &mut self,
        records: &[Record],
        name_of: impl Fn(u32) -> Option<&'n Name>,
        known: impl Fn(PathId, &PathStep) -> Option<PathId>,
    ) -> Result<Option<(PathId, PathStep)>> {
        while let Some(r) = records.get(self.at) {
            let Some(label) = &r.label else {
                self.at += 1;
                continue;
            };
            let (kind, name) = match &r.body {
                Body::Document => {
                    self.stack.clear();
                    self.stack.push((label.clone(), 0));
                    self.at += 1;
                    continue;
                }
                Body::Element { name, .. } => (NodeTest::Element, *name),
                Body::Attribute { name, .. } => (NodeTest::Attribute, *name),
                _ => {
                    self.at += 1;
                    continue;
                }
            };
            while self.stack.len() > 1
                && !self
                    .stack
                    .last()
                    .is_some_and(|(l, _)| l.is_parent_of(label))
            {
                self.stack.pop();
            }
            let parent = self
                .stack
                .last()
                .filter(|(l, _)| l.is_parent_of(label))
                .map(|&(_, p)| p)
                .ok_or_else(|| corrupt(format!("node {label} has no parent element")))?;
            let id = match self.seen.get(&(parent, kind, name)) {
                Some(&id) => id,
                None => {
                    let n = name_of(name).ok_or_else(|| {
                        corrupt(format!("name {name} is missing from the document"))
                    })?;
                    let step = PathStep {
                        kind,
                        uri: n.uri.clone().unwrap_or_default(),
                        local: n.local.clone(),
                    };
                    let Some(id) = known(parent, &step) else {
                        return Ok(Some((parent, step)));
                    };
                    self.seen.insert((parent, kind, name), id);
                    id
                }
            };
            self.out.push((id, label.clone()));
            if kind == NodeTest::Element {
                self.stack.push((label.clone(), id));
            }
            self.at += 1;
        }
        Ok(None)
    }
}

/// The path summary as [`PathIndex::table`] took it: finds the paths of a
/// stored document's nodes without the index, so on any thread. Cloning
/// it is cheap.
#[derive(Debug, Clone, Default)]
pub struct PathTable {
    /// (parent, step) -> path ID.
    ids: Arc<HashMap<(PathId, PathStep), PathId>>,
}

impl PathTable {
    /// The path of every element and attribute of `doc`, in document
    /// order, as the index gives them.
    ///
    /// # Errors
    /// A path the table does not know (it was taken before a snapshot
    /// holding `doc`), or a damaged document.
    pub fn postings_of(&self, doc: &StoredDocument) -> Result<Vec<(PathId, OrdPath)>> {
        let mut walk = Walk::default();
        let known =
            |parent: PathId, step: &PathStep| self.ids.get(&(parent, step.clone())).copied();
        match walk.run(doc, known)? {
            None => Ok(walk.out),
            Some((parent, step)) => Err(corrupt(format!(
                "path {parent}/{step:?} of document {} is not in the path table",
                doc.doc_id()
            ))),
        }
    }

    /// How many paths the table knows.
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// Whether the table knows no path.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

/// The entries one document should have in the path index, given the path
/// of each of its nodes ([`PathTable::postings_of`]), for a check
/// ([`crate::check`]).
pub fn path_tally(postings: &[(PathId, OrdPath)]) -> Tally {
    let mut t = Tally::default();
    for (path, label) in postings {
        t.add(&[&path.to_be_bytes(), label.as_bytes()]);
    }
    t
}

/// Tallies the stored records of the path index ([`PathIndex::stored`])
/// for a check ([`crate::check`]): every record once, in key order.
#[derive(Debug, Default)]
pub struct StoredPaths(Ordered);

impl StoredPaths {
    /// Tallies the next records.
    pub fn take(&mut self, records: &Records, into: &mut Compared) {
        for (k, v) in records {
            let doc = k
                .get(4..12)
                .and_then(|b| <[u8; 8]>::try_from(b).ok())
                .map(u64::from_be_bytes);
            match (doc, k.get(..12), k.get(12..)) {
                (Some(doc), Some(list), Some(first)) => match self.record(list, first, v) {
                    Ok(t) => into.found(0, doc, t),
                    Err(e) => into.damage(0, Some(doc), e.to_string()),
                },
                _ => into.damage(0, None, "short path index key".into()),
            }
        }
    }

    fn record(&mut self, list: &[u8], first: &[u8], v: &[u8]) -> Result<Tally> {
        let mut t = Tally::default();
        for label in labels_of(first, v)? {
            if !self.0.goes_on(list, label.as_bytes()) {
                return Err(corrupt(format!("node {label} is out of order in a list")));
            }
            t.add(&[&list[..4], label.as_bytes()]);
        }
        Ok(t)
    }
}

impl<F: Fs + Clone> PathIndex<F> {
    /// The first `limit` records of the index with a key at or after
    /// `from`, as stored, for a check ([`StoredPaths`]).
    ///
    /// # Errors
    /// Storage errors.
    pub async fn stored(
        &self,
        snapshot: &Snapshot,
        from: &[u8],
        limit: usize,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .postings
            .range_limit(&self.db, snapshot, from, None, limit)
            .await?)
    }

    /// The path index of `db`, creating its trees on first use. The whole
    /// summary is loaded into memory: it holds one entry per distinct path,
    /// which is small for real collections.
    pub async fn open(db: &Database<F>) -> Result<Self> {
        let summary = db.named_tree("idx.paths").await?;
        let mut raw = Vec::new();
        summary
            .scan(db.trees(), &[BY_ID], |k, v| {
                if k.first() != Some(&BY_ID) {
                    return false;
                }
                raw.push((k.to_vec(), v.to_vec()));
                true
            })
            .await?;
        let mut ids = HashMap::new();
        let mut paths = HashMap::new();
        let mut next = 1;
        for (k, v) in raw {
            if k.len() != 5 {
                return Err(corrupt("path ID key is not 5 bytes"));
            }
            let id = u32::from_be_bytes([k[1], k[2], k[3], k[4]]);
            let (parent, step) = decode_step(&v)?;
            ids.insert((parent, step.clone()), id);
            paths.insert(id, (parent, step));
            next = next.max(id.saturating_add(1));
        }
        Ok(Self {
            db: db.clone(),
            summary,
            postings: VTree::named(db, "idx.path").await?,
            meta: VTree::named(db, "idx.path.meta").await?,
            ids: RefCell::new(ids),
            paths: RefCell::new(paths),
            next: Cell::new(next),
            pending: RefCell::default(),
            matched: RefCell::default(),
        })
    }

    /// The ID of the path `parent` + `step`, adding it to the summary if
    /// new. Like the name dictionary, the summary is not versioned: a path
    /// added by a transaction that aborts stays, with no entries.
    pub(crate) async fn intern(&self, parent: PathId, step: &PathStep) -> Result<PathId> {
        let key = (parent, step.clone());
        loop {
            let found = self.ids.borrow().get(&key).copied();
            if let Some(id) = found {
                if self.pending.borrow().contains(&id) {
                    urdr_txn::yield_now().await;
                    continue;
                }
                return Ok(id);
            }
            let id = self.next.get();
            if id == PathId::MAX {
                return Err(corrupt("path summary is full"));
            }
            self.next.set(id + 1);
            self.ids.borrow_mut().insert(key.clone(), id);
            self.paths.borrow_mut().insert(id, key.clone());
            self.matched.borrow_mut().clear();
            self.pending.borrow_mut().insert(id);
            let enc = encode_step(parent, step);
            let mut by_id = vec![BY_ID];
            by_id.extend_from_slice(&id.to_be_bytes());
            let mut by_step = vec![BY_STEP];
            by_step.extend_from_slice(&enc);
            let trees = self.db.trees();
            let r = match self.summary.put(trees, &by_id, &enc).await {
                Ok(()) => self.summary.put(trees, &by_step, &id.to_be_bytes()).await,
                Err(e) => Err(e),
            };
            self.pending.borrow_mut().remove(&id);
            if let Err(e) = r {
                self.ids.borrow_mut().remove(&key);
                self.paths.borrow_mut().remove(&id);
                self.matched.borrow_mut().clear();
                return Err(e.into());
            }
            return Ok(id);
        }
    }

    /// The path of every element and attribute of `doc`, in document order.
    pub(crate) async fn postings_of(&self, doc: &StoredDocument) -> Result<Vec<(PathId, OrdPath)>> {
        let mut walk = Walk::default();
        // A path whose summary entry is still being written counts as
        // unknown, so `intern` waits until it is logged.
        let known = |parent: PathId, step: &PathStep| {
            let id = self.ids.borrow().get(&(parent, step.clone())).copied()?;
            (!self.pending.borrow().contains(&id)).then_some(id)
        };
        while let Some((parent, step)) = walk.run(doc, known)? {
            self.intern(parent, &step).await?;
        }
        Ok(walk.out)
    }

    /// Starts collecting the entries of document `doc` as its records
    /// arrive a batch at a time ([`PathEntries`]), sorting what does not
    /// fit in `memory` bytes in run files in the database directory.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn entries(&self, doc: u64, memory: usize) -> Result<PathEntries<F>> {
        Ok(PathEntries {
            doc,
            walk: Walk::default(),
            sorter: Some(
                Sorter::named(self.db.fs().clone(), self.db.dir(), "paths", memory).await?,
            ),
        })
    }

    /// Starts removing the entries of document `doc` as its records arrive
    /// a batch at a time ([`PathEntries::remove`]).
    pub fn removal(&self, doc: u64) -> PathEntries<F> {
        PathEntries {
            doc,
            walk: Walk::default(),
            sorter: None,
        }
    }

    /// The summary as it is now, for [`PathTable::postings_of`] on any
    /// thread. Paths are never removed, and a document's paths are in the
    /// summary before it commits, so a table taken after a snapshot knows
    /// every path of the documents that snapshot sees.
    pub fn table(&self) -> PathTable {
        PathTable {
            ids: Arc::new(self.ids.borrow().clone()),
        }
    }

    /// The entries of `doc`, in key order: for each path, its nodes'
    /// labels in lists of at most [`LIST_BYTES`].
    async fn entries_of(&self, doc: &StoredDocument) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut postings = self.postings_of(doc).await?;
        postings.sort();
        let mut out = Vec::new();
        let mut at = 0;
        while at < postings.len() {
            let path = postings[at].0;
            let end = postings[at..]
                .iter()
                .position(|(p, _)| *p != path)
                .map_or(postings.len(), |n| at + n);
            let labels: Vec<OrdPath> = postings[at..end].iter().map(|(_, l)| l.clone()).collect();
            out.extend(lists(path, doc.doc_id(), &labels));
            at = end;
        }
        Ok(out)
    }

    /// Indexes every element and attribute of `doc` in `txn`.
    pub async fn add(&self, txn: &Txn<F>, doc: &StoredDocument) -> Result<()> {
        // Key order: writes land in order, leaf after leaf.
        for (k, v) in self.entries_of(doc).await? {
            self.postings.put(txn, &k, &v).await?;
        }
        Ok(())
    }

    /// Removes the entries of `doc` in `txn`: every list under one of its
    /// paths, wherever edits have cut them.
    pub async fn remove(&self, txn: &Txn<F>, doc: &StoredDocument) -> Result<()> {
        let postings = self.postings_of(doc).await?;
        let used = postings.into_iter().map(|(p, _)| p).collect();
        self.remove_lists(txn, doc.doc_id(), used).await
    }

    /// Removes the lists of document `doc` under `paths`.
    async fn remove_lists(&self, txn: &Txn<F>, doc: u64, paths: BTreeSet<PathId>) -> Result<()> {
        for p in paths {
            lists::remove(&self.postings, txn, &list_head(p, doc)).await?;
        }
        Ok(())
    }

    /// Changes the entries of a document in `txn` to those of its new
    /// version: only the lists of nodes that are new, gone or have another
    /// path are written.
    ///
    /// # Errors
    /// Storage errors, or damaged entries.
    pub async fn edit(&self, txn: &Txn<F>, edit: &DocEdit) -> Result<()> {
        let mut old = Paths::new(self, &edit.old);
        let mut new = Paths::new(self, &edit.new);
        let doc = edit.new.doc_id();
        let mut heads = HeadChanges::new();
        for label in &edit.moved {
            let (was, is) = (old.of(label).await?, new.of(label).await?);
            if was == is {
                continue;
            }
            for (path, entry) in [(was, None), (is, Some(Vec::new()))] {
                if let Some(p) = path {
                    heads
                        .entry(list_head(p, doc))
                        .or_default()
                        .insert(label.clone(), entry);
                }
            }
        }
        for (head, changes) in &heads {
            lists::edit(&self.postings, txn, head, changes, lists::labels_only).await?;
        }
        Ok(())
    }

    /// Whether the entries visible in `snapshot` have the current layout.
    /// When not, the caller rebuilds: [`clear`](Self::clear),
    /// [`add`](Self::add) every indexed document, then
    /// [`mark_current`](Self::mark_current), all in one transaction.
    pub async fn is_current(&self, snapshot: &Snapshot) -> Result<bool> {
        let v = self.meta.get(&self.db, snapshot, LAYOUT_KEY).await?;
        Ok(v.as_deref() == Some(&LAYOUT_VERSION.to_le_bytes()[..]))
    }

    /// Records in `txn` that the entries have the current layout.
    pub async fn mark_current(&self, txn: &Txn<F>) -> Result<()> {
        self.meta
            .put(txn, LAYOUT_KEY, &LAYOUT_VERSION.to_le_bytes())
            .await?;
        Ok(())
    }

    /// Deletes every entry in `txn`; the summary stays.
    pub async fn clear(&self, txn: &Txn<F>) -> Result<()> {
        for (k, _) in self
            .postings
            .range(&self.db, txn.snapshot(), &[], None)
            .await?
        {
            self.postings.delete(txn, &k).await?;
        }
        Ok(())
    }

    /// The path with ID `id`, from the document node down.
    pub fn path(&self, id: PathId) -> Option<Vec<PathStep>> {
        let paths = self.paths.borrow();
        let mut out = Vec::new();
        let mut at = id;
        while at != 0 {
            let (parent, step) = paths.get(&at)?;
            out.push(step.clone());
            at = *parent;
        }
        out.reverse();
        Some(out)
    }

    /// Every path ID in the summary.
    pub fn path_ids(&self) -> Vec<PathId> {
        let mut v: Vec<PathId> = self.paths.borrow().keys().copied().collect();
        v.sort_unstable();
        v
    }

    /// The path IDs whose paths match `steps`, a path expression of child
    /// (`/`) and descendant (`//`) steps from the document node.
    pub fn match_paths(&self, steps: &[Step]) -> Vec<PathId> {
        if let Some(ids) = self.matched.borrow().get(steps) {
            return ids.clone();
        }
        let out = self.match_paths_now(steps);
        let mut matched = self.matched.borrow_mut();
        if matched.len() >= MATCHED_CACHE {
            matched.clear();
        }
        matched.insert(steps.to_vec(), out.clone());
        out
    }

    /// [`match_paths`](Self::match_paths), worked out from every path.
    fn match_paths_now(&self, steps: &[Step]) -> Vec<PathId> {
        let paths = self.paths.borrow();
        let mut out = Vec::new();
        for &id in paths.keys() {
            if let Some(p) = self.path(id) {
                if matches(steps, &p) {
                    out.push(id);
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// The entries of `paths` as `snapshot` sees them, optionally only of
    /// document `doc`, sorted by document then document order.
    pub async fn lookup(
        &self,
        snapshot: &Snapshot,
        paths: &[PathId],
        doc: Option<u64>,
    ) -> Result<Vec<Posting>> {
        let mut out = BTreeSet::new();
        for &p in paths {
            let mut prefix = p.to_be_bytes().to_vec();
            if let Some(d) = doc {
                prefix.extend_from_slice(&d.to_be_bytes());
            }
            let end = prefix_end(&prefix);
            for (k, v) in self
                .postings
                .range(&self.db, snapshot, &prefix, end.as_deref())
                .await?
            {
                if k.len() < 12 {
                    return Err(corrupt("short path index key"));
                }
                let mut d = [0u8; 8];
                d.copy_from_slice(&k[4..12]);
                let doc = u64::from_be_bytes(d);
                for label in labels_of(&k[12..], &v)? {
                    out.insert(Posting { doc, label });
                }
            }
        }
        Ok(out.into_iter().collect())
    }

    /// The labels of the nodes of `doc` whose paths match any of
    /// `targets`, in document order. Used by indexes that pick nodes by
    /// path, such as the full-text index's units.
    pub async fn nodes_matching(
        &self,
        doc: &StoredDocument,
        targets: &[Vec<Step>],
    ) -> Result<Vec<OrdPath>> {
        let postings = self.postings_of(doc).await?;
        let mut ids: HashSet<PathId> = HashSet::new();
        for t in targets {
            ids.extend(self.match_paths(t));
        }
        Ok(postings
            .into_iter()
            .filter(|(p, _)| ids.contains(p))
            .map(|(_, l)| l)
            .collect())
    }

    /// How many nodes match `steps` in each document, as `snapshot` sees
    /// them, optionally only in document `doc`: hands `f` a document and a
    /// number of its matching nodes, once or more per document, in no
    /// order of documents. The numbers of one document add up to the
    /// number of nodes [`find`](Self::find) gives for it. `f` returns
    /// whether to go on, so a caller that only asks whether there is any
    /// node can stop at the first.
    ///
    /// The labels are counted in the entries, not decoded, and the entries
    /// are read a batch at a time, so this holds little in memory however
    /// many nodes match.
    ///
    /// # Errors
    /// Storage errors, or a damaged entry.
    pub async fn count_each(
        &self,
        snapshot: &Snapshot,
        steps: &[Step],
        doc: Option<u64>,
        mut f: impl FnMut(u64, usize) -> bool,
    ) -> Result<()> {
        for p in self.match_paths(steps) {
            let mut from = p.to_be_bytes().to_vec();
            if let Some(d) = doc {
                from.extend_from_slice(&d.to_be_bytes());
            }
            let end = prefix_end(&from);
            loop {
                let batch = self
                    .postings
                    .range_limit(&self.db, snapshot, &from, end.as_deref(), COUNT_BATCH)
                    .await?;
                for (k, v) in &batch {
                    let d: [u8; 8] = k
                        .get(4..12)
                        .and_then(|d| d.try_into().ok())
                        .ok_or_else(|| corrupt("short path index key"))?;
                    if !f(u64::from_be_bytes(d), 1 + list_len(v)?) {
                        return Ok(());
                    }
                }
                match batch.last() {
                    // The next batch starts right after the last key read.
                    Some((k, _)) if batch.len() == COUNT_BATCH => {
                        from.clear();
                        from.extend_from_slice(k);
                        from.push(0);
                    }
                    _ => break,
                }
            }
        }
        Ok(())
    }

    /// The nodes matching `steps`, as `snapshot` sees them.
    pub async fn find(
        &self,
        snapshot: &Snapshot,
        steps: &[Step],
        doc: Option<u64>,
    ) -> Result<Vec<Posting>> {
        let ids = self.match_paths(steps);
        self.lookup(snapshot, &ids, doc).await
    }
}

/// Whether the stored path `path` matches the query `steps`.
fn matches(steps: &[Step], path: &[PathStep]) -> bool {
    match (steps.split_first(), path.split_first()) {
        (None, None) => true,
        (None, Some(_)) | (Some(_), None) => false,
        (Some((s, rest_s)), Some((p, rest_p))) => {
            let here = s.kind == p.kind && name_matches(&s.name, p) && matches(rest_s, rest_p);
            if here {
                return true;
            }
            // `//` may skip an element and try again below it.
            s.axis == StepAxis::Descendant && p.kind == NodeTest::Element && matches(steps, rest_p)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../testdata/fixtures")
                .join(name),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// A document stored a batch at a time ([`NodeStore::write_doc`],
    /// [`PathEntries`]) gets the same records and the same path entries
    /// as one stored whole, whatever the batch size, also when the
    /// entries spill to run files.
    #[test]
    #[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    fn a_document_stored_in_batches_gets_the_same_entries() {
        use urdr_nodestore::{NodeStore, StreamParser};
        let docs = [
            fixture("haller1_0001-0017.xml"),
            fixture("Sermo_de_die_iudicii.xml"),
            br#"<?xml version="1.0"?><!--a--><r xmlns="urn:a" xmlns:b="urn:b" b:x="1"><b:s y="2">t<!--c--><?p q?><u/></b:s><s/>tail</r><!--z-->"#
                .to_vec(),
            b"<e/>".to_vec(),
        ];
        let sim = urdr_sim::Sim::new(11);
        let fs = sim.fs();
        let config = urdr_txn::DbConfig {
            buffer: urdr_bufmgr::BufferConfig {
                capacity: 256,
                max_pages: 1 << 16,
            },
            wal: urdr_wal::WalConfig {
                segment_size: 4 * 1024 * 1024,
            },
        };
        sim.handle()
            .block_on(async {
                let db = Database::create(
                    &fs,
                    std::path::Path::new("/db"),
                    *b"path-in-batches!",
                    config,
                )
                .await
                .unwrap();
                let store = NodeStore::open(&db).await.unwrap();
                let paths = PathIndex::open(&db).await.unwrap();
                let mut next = 1u64;
                for xml in &docs {
                    let txn = db.begin().await.unwrap();
                    let whole = next;
                    next += 1;
                    let (want_stats, doc) = store.store_xml_doc(&txn, whole, xml).await.unwrap();
                    let want = paths.entries_of(&doc).await.unwrap();
                    for batch in [1, 7, 500, 1 << 20] {
                        let id = next;
                        next += 1;
                        let mut parser = StreamParser::new(xml).unwrap();
                        let mut w = store.write_doc(&txn, id).await.unwrap();
                        // A small budget, so most documents spill.
                        let mut entries = paths.entries(whole, 4096).await.unwrap();
                        while let Some(b) = parser.next_batch(batch).unwrap() {
                            let records = w.write(b).await.unwrap();
                            entries.push(&paths, &records, w.names()).await.unwrap();
                        }
                        let stats = w.finish().await.unwrap();
                        assert_eq!(stats, want_stats, "batches of {batch}");
                        let mut got = Vec::new();
                        entries
                            .each(async |k, v| {
                                got.push((k.to_vec(), v.to_vec()));
                                Ok(())
                            })
                            .await
                            .unwrap();
                        assert_eq!(got, want, "batches of {batch}");
                        let read = store.read(txn.snapshot(), id).await.unwrap().unwrap();
                        assert_eq!(read.records(), doc.records(), "batches of {batch}");
                    }
                    txn.commit().await.unwrap();
                }
            })
            .unwrap();
    }

    #[test]
    #[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    fn label_lists_round_trip_and_split() {
        // Siblings, a deep subtree and big ordinals, as a document has
        // them, enough to need several lists.
        let mut labels: Vec<OrdPath> = Vec::new();
        for i in 0..3000i64 {
            labels.push(OrdPath::from_ordinals(&[1, 2 * i + 1]));
            if i % 7 == 0 {
                labels.push(OrdPath::from_ordinals(&[1, 2 * i + 1, 3, 5, 100_001]));
            }
        }
        labels.sort();
        let entries = lists(7, 42, &labels);
        assert!(entries.len() > 3, "{} lists", entries.len());
        let mut back = Vec::new();
        for (k, v) in &entries {
            assert_eq!(&k[..4], &7u32.to_be_bytes());
            assert_eq!(&k[4..12], &42u64.to_be_bytes());
            assert!(v.len() < LIST_BYTES + 64);
            back.extend(labels_of(&k[12..], v).unwrap());
        }
        assert_eq!(back, labels);
        // Each node costs a few bytes, not a key of its own.
        let total: usize = entries.iter().map(|(k, v)| k.len() + v.len()).sum();
        assert!(total < labels.len() * 5, "{total} bytes");
        // Damage is reported, not a panic.
        let (k, v) = &entries[0];
        assert!(labels_of(&k[12..], &v[..v.len() - 1]).is_err());
        assert!(labels_of(&k[12..], &[0xFF; 12]).is_err());
    }

    #[test]
    #[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    fn lists_of_long_labels_fit_in_an_entry() {
        // Siblings 80 levels down, with big ordinals: each label takes
        // about 300 bytes, so a list of 768 bytes would not fit beside
        // its key.
        let deep: Vec<i64> = (0..80).map(|i| 100_001 + 2 * i).collect();
        let labels: Vec<OrdPath> = (0..1000i64)
            .map(|i| {
                let mut o = deep.clone();
                o.push(2 * i + 1);
                OrdPath::from_ordinals(&o)
            })
            .collect();
        let entries = lists(7, 42, &labels);
        let mut back = Vec::new();
        for (k, v) in &entries {
            assert!(k.len() > 300);
            assert!(v.len() <= VTree::max_value(k.len()));
            back.extend(labels_of(&k[12..], v).unwrap());
        }
        assert_eq!(back, labels);
    }

    fn el(l: &str) -> PathStep {
        PathStep {
            kind: NodeTest::Element,
            uri: String::new(),
            local: l.into(),
        }
    }

    fn step(axis: StepAxis, kind: NodeTest, l: Option<&str>) -> Step {
        Step {
            axis,
            kind,
            name: NameTest {
                uri: None,
                local: l.map(str::to_owned),
            },
        }
    }

    #[test]
    fn path_matching() {
        let p = vec![el("TEI"), el("text"), el("entry"), el("lemma")];
        let d = StepAxis::Descendant;
        let c = StepAxis::Child;
        let e = NodeTest::Element;
        assert!(matches(&[step(d, e, Some("lemma"))], &p));
        assert!(matches(
            &[step(d, e, Some("entry")), step(c, e, Some("lemma"))],
            &p
        ));
        assert!(!matches(
            &[step(d, e, Some("text")), step(c, e, Some("lemma"))],
            &p
        ));
        assert!(matches(
            &[step(d, e, Some("text")), step(d, e, Some("lemma"))],
            &p
        ));
        assert!(matches(
            &[
                step(c, e, Some("TEI")),
                step(c, e, None),
                step(c, e, None),
                step(c, e, Some("lemma"))
            ],
            &p
        ));
        assert!(!matches(&[step(c, e, Some("lemma"))], &p));
        let mut a = p.clone();
        a.push(PathStep {
            kind: NodeTest::Attribute,
            uri: String::new(),
            local: "num".into(),
        });
        assert!(matches(
            &[
                step(d, e, Some("lemma")),
                step(c, NodeTest::Attribute, Some("num"))
            ],
            &a
        ));
        assert!(!matches(&[step(d, NodeTest::Attribute, Some("lemma"))], &a));
    }
}
