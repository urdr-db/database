//! Catalog of databases, collections, documents, binary resources and index definitions.
//!
//! Layer: 4. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! The catalog of one database: its collections and the XML documents and
//! binary resources in them, as transactional metadata (P1-13). Every
//! change happens inside a [`Txn`], so an aborted or crashed transaction
//! leaves no half-made collection or document. XML content lives in the
//! node store; binary content is stored here in parts.
//!
//! A database itself is a directory with its own log (Martin's choice), so
//! the list of databases belongs to the server instance, not to this
//! catalog. Declared range indexes (P1-14c) are defined per collection and
//! maintained here in the same transaction as the documents; their key
//! expressions run through a [`KeyEvaluator`] that the engine supplies
//! with [`Catalog::set_key_evaluator`]. Full-text indexes (FT-02) are
//! declared per collection the same way and kept up to date in the same
//! transaction.
#![forbid(unsafe_code)]

mod build;
mod check;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use urdr_bufmgr::btree::BTree;
use urdr_fulltext::{BUILD_MEMORY, FullTextDef, FullTextHandle, FullTextIndex, FullTextParts};
use urdr_index::pipeline::BuildDoc;
use urdr_index::{
    DocEdit, IndexError, KeyEvaluator, NodeTest, PathIndex, REBUILD_MEMORY, RangeIndex,
    RangeIndexDef, RangeIndexHandle, Reach, SimpleKeyEvaluator, ValueIndex,
};
use urdr_io::Fs;
use urdr_nodestore::{
    ChunkCursor, NewVersion, NodeStore, NodeStoreError, OrdPath, ParsedDocument, StoredDocument,
    StreamParser,
};
use urdr_txn::{Database, Snapshot, Txn, TxnError, VTree, WallClock};
use urdr_xml_parse::Event;

pub use check::{CheckPiece, CheckedIndex, IndexCheck, IndexChecker, IndexProblem, IndexReport};

/// What went wrong in the catalog.
#[derive(Debug)]
pub enum CatalogError {
    /// The transaction layer or storage failed.
    Txn(TxnError),
    /// The node store failed, or the XML is not well-formed.
    Store(NodeStoreError),
    /// No such collection or document.
    NotFound(String),
    /// A collection or document with that name exists.
    Exists(String),
    /// An index failed.
    Index(IndexError),
    /// A name that is empty, too long, or holds forbidden characters.
    InvalidName(String),
    /// Stored metadata does not have the expected shape.
    Corrupt(String),
    /// The document is no longer the version an update read.
    Changed(String),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Txn(e) => write!(f, "{e}"),
            Self::Store(e) => write!(f, "{e}"),
            Self::Index(e) => write!(f, "{e}"),
            Self::NotFound(what) => write!(f, "{what} not found"),
            Self::Exists(what) => write!(f, "{what} already exists"),
            Self::InvalidName(n) => write!(f, "invalid name {n:?}"),
            Self::Corrupt(what) => write!(f, "corrupt catalog: {what}"),
            Self::Changed(what) => write!(f, "{what} changed since it was read"),
        }
    }
}

impl std::error::Error for CatalogError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Txn(e) => Some(e),
            Self::Store(e) => Some(e),
            Self::Index(e) => Some(e),
            _ => None,
        }
    }
}

impl From<TxnError> for CatalogError {
    fn from(e: TxnError) -> Self {
        Self::Txn(e)
    }
}

impl From<IndexError> for CatalogError {
    /// Transaction errors stay transaction errors, so that callers find
    /// [`TxnError::Busy`] in one place.
    fn from(e: IndexError) -> Self {
        match e {
            IndexError::Txn(e) => Self::Txn(e),
            e => Self::Index(e),
        }
    }
}

/// An XML document to store: its text, or the parser's events for it.
enum Xml<'a> {
    Text(&'a [u8]),
    Events(&'a [Event]),
    Parsed(ParsedDocument),
}

impl From<NodeStoreError> for CatalogError {
    fn from(e: NodeStoreError) -> Self {
        Self::Store(e)
    }
}

impl From<urdr_storage_api::StorageError> for CatalogError {
    fn from(e: urdr_storage_api::StorageError) -> Self {
        Self::Txn(TxnError::Storage(e))
    }
}

/// Results of the catalog.
pub type Result<T> = std::result::Result<T, CatalogError>;

fn corrupt(what: impl Into<String>) -> CatalogError {
    CatalogError::Corrupt(what.into())
}

/// Whether `edit` leaves the units of full-text index `h`, and their
/// words, as they are for certain.
fn keeps_units(h: &FullTextHandle, edit: &DocEdit) -> bool {
    let mut units = h.def().units.iter();
    edit.same_text() && units.all(|u| u.last().is_some_and(|s| s.kind == NodeTest::Element))
}

/// Longest collection or document name, in bytes.
pub const MAX_NAME: usize = 255;

/// Per-collection settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionSettings {
    /// Index every element and attribute value automatically (decisions 24
    /// and 42). The path index itself is always on.
    pub path_index: bool,
    /// Default collation URI for the collection's indexes, if not codepoint.
    pub collation: Option<String>,
}

impl Default for CollectionSettings {
    fn default() -> Self {
        Self {
            path_index: true,
            collation: None,
        }
    }
}

/// The value of a deferred-index mark that defers the value index alone,
/// as [`Catalog::set_value_index`] sets it. Marks written before full-text
/// and range indexes could be deferred are all of this kind.
const DEFER_VALUES: &[u8] = &[];

/// The value of a deferred-index mark that defers every index of the
/// collection, as [`Catalog::defer_value_index`] sets it for a bulk import.
const DEFER_ALL: &[u8] = &[1];

/// A collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionInfo {
    /// Its name.
    pub name: String,
    /// Its ID, which survives renames.
    pub id: u64,
    /// Creation time, microseconds since the Unix epoch.
    pub created: i64,
    /// Last change of the collection's own metadata.
    pub changed: i64,
    /// Settings.
    pub settings: CollectionSettings,
    /// The value index is off for a bulk import until
    /// [`Catalog::build_value_indexes`] builds it (decision `bulk-import`):
    /// documents are stored without value entries, and lookups in the
    /// collection must not use the index.
    pub values_deferred: bool,
    /// The full-text and range indexes are off for a bulk import too, until
    /// the same build, or while a large document stored in batches waits
    /// for its entries ([`Catalog::index_pending`]): documents are stored
    /// without their entries, and searches and lookups in the collection
    /// must not use them. They then read the text instead, with the same
    /// answers.
    pub indexes_deferred: bool,
}

impl CollectionInfo {
    /// Whether lookups in the collection may use the value index: its
    /// `path_index` setting is on and the index is not deferred.
    pub fn has_value_index(&self) -> bool {
        self.settings.path_index && !self.values_deferred
    }
}

/// What a document holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    /// An XML document in the node store.
    Xml,
    /// An opaque binary resource (invariant 7).
    Binary,
}

/// A document or binary resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentInfo {
    /// The collection's ID.
    pub collection: u64,
    /// Its name within the collection.
    pub name: String,
    /// Its ID, never given to another document: the document ID in the
    /// node store for XML. An update query keeps it
    /// ([`Catalog::update_xml`]); storing the document whole gives it a
    /// new one.
    pub id: u64,
    /// The number of its content (decision `document-versions`): another
    /// one whenever the content changes, never given to any content of
    /// the database before. A rename or a move keeps it.
    pub version: u64,
    /// XML or binary.
    pub kind: DocumentKind,
    /// Size in bytes: the stored encoding for XML, the content for binary.
    pub size: u64,
    /// Creation time, microseconds since the Unix epoch.
    pub created: i64,
    /// Last change of the content or name.
    pub changed: i64,
}

const COLL: u8 = b'C';
const DOC: u8 = b'D';
const INDEX: u8 = b'X';
const FULLTEXT: u8 = b'T';
/// A document stored in batches whose full-text and range entries are
/// still to come: `P`, collection ID, document ID.
const PENDING: u8 = b'P';

/// Documents with more bytes of XML than this are stored a batch of
/// records at a time ([`Catalog::store_xml`]), so their size does not
/// set the memory a store takes (decision `streaming-store`).
pub const STREAM_MIN_BYTES: usize = 16 << 20;

/// Records parsed and written at a time when a document is stored in
/// batches.
const STREAM_BATCH: usize = 64 * 1024;

/// Bytes each of a streamed document's sorts keeps in memory before it
/// writes runs to files.
const STREAM_SORT_MEMORY: usize = 64 << 20;

/// Chunks of a big document read at a time when its entries are removed.
const STREAM_CHUNKS: usize = 1024;

/// Full-text units, or range index targets, of a big document read at a
/// time, with their subtrees and ancestors.
const UNITS_PER_PART: usize = 4096;
const BLOB_PART: usize = 960;
const ID_STEP: u64 = 1024;

fn check_name(name: &str, slash_ok: bool) -> Result<()> {
    let bad = name.is_empty()
        || name.len() > MAX_NAME
        || name.chars().any(char::is_control)
        || (!slash_ok && name.contains('/'))
        || name.starts_with('/')
        || name.ends_with('/');
    if bad {
        return Err(CatalogError::InvalidName(name.to_owned()));
    }
    Ok(())
}

fn pending_key(coll: u64, doc: u64) -> Vec<u8> {
    let mut k = vec![PENDING];
    k.extend_from_slice(&coll.to_be_bytes());
    k.extend_from_slice(&doc.to_be_bytes());
    k
}

fn coll_key(name: &str) -> Vec<u8> {
    let mut k = vec![COLL];
    k.extend_from_slice(name.as_bytes());
    k
}

fn index_prefix(coll: u64) -> Vec<u8> {
    let mut k = vec![INDEX];
    k.extend_from_slice(&coll.to_be_bytes());
    k
}

fn index_key(coll: u64, name: &str) -> Vec<u8> {
    let mut k = index_prefix(coll);
    k.extend_from_slice(name.as_bytes());
    k
}

fn fulltext_prefix(coll: u64) -> Vec<u8> {
    let mut k = vec![FULLTEXT];
    k.extend_from_slice(&coll.to_be_bytes());
    k
}

fn fulltext_key(coll: u64, name: &str) -> Vec<u8> {
    let mut k = fulltext_prefix(coll);
    k.extend_from_slice(name.as_bytes());
    k
}

/// A full-text index of a collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullTextInfo {
    /// The collection's ID.
    pub collection: u64,
    /// Its name within the collection.
    pub name: String,
    /// Its ID, which keys its entries.
    pub id: u64,
    /// What it indexes.
    pub def: FullTextDef,
}

impl FullTextInfo {
    fn encode(&self) -> Vec<u8> {
        let mut v = self.id.to_le_bytes().to_vec();
        v.extend_from_slice(&self.def.encode());
        v
    }

    fn decode(collection: u64, name: String, v: &[u8]) -> Result<Self> {
        if v.len() < 8 {
            return Err(corrupt("short full-text index entry"));
        }
        let mut id = [0u8; 8];
        id.copy_from_slice(&v[..8]);
        Ok(Self {
            collection,
            name,
            id: u64::from_le_bytes(id),
            def: FullTextDef::decode(&v[8..]).map_err(urdr_index::IndexError::from)?,
        })
    }
}

/// A declared range index of a collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexInfo {
    /// The collection's ID.
    pub collection: u64,
    /// Its name within the collection.
    pub name: String,
    /// Its ID, which keys its entries.
    pub id: u64,
    /// What it indexes.
    pub def: RangeIndexDef,
}

impl IndexInfo {
    fn encode(&self) -> Vec<u8> {
        let mut v = self.id.to_le_bytes().to_vec();
        v.extend_from_slice(&self.def.encode());
        v
    }

    fn decode(collection: u64, name: String, v: &[u8]) -> Result<Self> {
        if v.len() < 8 {
            return Err(corrupt("short index entry"));
        }
        let mut id = [0u8; 8];
        id.copy_from_slice(&v[..8]);
        Ok(Self {
            collection,
            name,
            id: u64::from_le_bytes(id),
            def: RangeIndexDef::decode(&v[8..])?,
        })
    }
}

fn doc_prefix(coll: u64) -> Vec<u8> {
    let mut k = vec![DOC];
    k.extend_from_slice(&coll.to_be_bytes());
    k
}

fn doc_key(coll: u64, name: &str) -> Vec<u8> {
    let mut k = doc_prefix(coll);
    k.extend_from_slice(name.as_bytes());
    k
}

struct Bytes<'a> {
    b: &'a [u8],
    at: usize,
}

impl Bytes<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let s = self
            .b
            .get(self.at..self.at + n)
            .ok_or_else(|| corrupt("record ends early"))?;
        self.at += n;
        Ok(s)
    }
    fn u64(&mut self) -> Result<u64> {
        let mut a = [0u8; 8];
        a.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(a))
    }
    fn i64(&mut self) -> Result<i64> {
        Ok(self.u64()? as i64)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
}

impl CollectionInfo {
    fn encode(&self) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&self.id.to_le_bytes());
        v.extend_from_slice(&self.created.to_le_bytes());
        v.extend_from_slice(&self.changed.to_le_bytes());
        v.push(u8::from(self.settings.path_index));
        if let Some(c) = &self.settings.collation {
            v.extend_from_slice(c.as_bytes());
        }
        v
    }

    fn decode(name: String, b: &[u8]) -> Result<Self> {
        let mut r = Bytes { b, at: 0 };
        let id = r.u64()?;
        let created = r.i64()?;
        let changed = r.i64()?;
        let path_index = r.u8()? != 0;
        let rest = &b[r.at..];
        let collation = if rest.is_empty() {
            None
        } else {
            Some(String::from_utf8(rest.to_vec()).map_err(|_| corrupt("collation is not UTF-8"))?)
        };
        Ok(Self {
            name,
            id,
            created,
            changed,
            settings: CollectionSettings {
                path_index,
                collation,
            },
            values_deferred: false,
            indexes_deferred: false,
        })
    }
}

impl DocumentInfo {
    fn encode(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(41);
        v.extend_from_slice(&self.id.to_le_bytes());
        v.push(match self.kind {
            DocumentKind::Xml => 0,
            DocumentKind::Binary => 1,
        });
        v.extend_from_slice(&self.size.to_le_bytes());
        v.extend_from_slice(&self.created.to_le_bytes());
        v.extend_from_slice(&self.changed.to_le_bytes());
        v.extend_from_slice(&self.version.to_le_bytes());
        v
    }

    fn decode(collection: u64, name: String, b: &[u8]) -> Result<Self> {
        let mut r = Bytes { b, at: 0 };
        let id = r.u64()?;
        Ok(Self {
            collection,
            name,
            id,
            kind: match r.u8()? {
                0 => DocumentKind::Xml,
                1 => DocumentKind::Binary,
                k => return Err(corrupt(format!("unknown document kind {k}"))),
            },
            size: r.u64()?,
            created: r.i64()?,
            changed: r.i64()?,
            version: r.u64()?,
        })
    }
}

/// The catalog of one database.
pub struct Catalog<F: Fs + Clone> {
    db: Database<F>,
    meta: VTree,
    blobs: VTree,
    nodes: NodeStore<F>,
    paths: PathIndex<F>,
    values: ValueIndex<F>,
    ranges: RangeIndex<F>,
    evaluator: RefCell<Rc<dyn KeyEvaluator>>,
    /// Prepared range indexes by ID (definitions never change under an ID).
    handles: RefCell<HashMap<u64, Rc<RangeIndexHandle>>>,
    fulltext: FullTextIndex<F>,
    /// Prepared full-text indexes by ID.
    ft_handles: RefCell<HashMap<u64, Rc<FullTextHandle>>>,
    clock: Rc<dyn WallClock>,
    ids: BTree,
    /// Collections whose value index is deferred, by ID: a plain tree, so
    /// that a rebuild can clear a mark while transactions are held off.
    deferred_tree: BTree,
    next_id: Cell<u64>,
    id_bound: Cell<u64>,
    id_extending: Cell<bool>,
    /// Threads an index build uses, the caller's included; 0 for the
    /// default (see [`Catalog::open_with_threads`]).
    build_threads: usize,
    /// Whether a build of deferred indexes or a value index rebuild is
    /// under way: one runs at a time.
    building: Cell<bool>,
    /// Whether documents may wait for their full-text and range entries
    /// ([`Catalog::index_pending`]); cleared once none do.
    maybe_pending: Cell<bool>,
    /// Documents with more bytes of XML are stored in batches.
    stream_min: Cell<usize>,
}

/// How far [`Catalog::pack_fulltext_part`] came: the full-text index and
/// the term to go on with.
#[derive(Debug, Clone, Default)]
pub struct PackedTo {
    index: u64,
    key: Vec<u8>,
}

impl<F: Fs + Clone> fmt::Debug for Catalog<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Catalog").finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> Catalog<F> {
    /// The catalog of `db`, creating its trees on first use. `clock` gives
    /// creation and change times.
    pub async fn open(db: &Database<F>, clock: Rc<dyn WallClock>) -> Result<Self> {
        Self::open_with_threads(db, clock, 0).await
    }

    /// [`open`](Self::open), with full-text and range index builds and
    /// value index rebuilds on up to `build_threads` threads, the caller's included,
    /// from the start: with one, everything runs on the calling thread;
    /// with 0, as many as the machine runs at once, up to
    /// [`urdr_index::pipeline::MAX_PIPELINE_THREADS`]. The indexes are the
    /// same whatever the number; only the time and the CPU share differ.
    pub async fn open_with_threads(
        db: &Database<F>,
        clock: Rc<dyn WallClock>,
        build_threads: usize,
    ) -> Result<Self> {
        Self::open_if_room(db, clock, build_threads, |_| true).await
    }

    /// [`open_with_threads`](Self::open_with_threads), but indexes that
    /// are deferred are built only if `room` says that the disk has room
    /// for [`build_space`](Self::build_space) bytes. Otherwise they stay
    /// deferred, and the documents are found without them.
    ///
    /// # Errors
    /// As for [`open_with_threads`](Self::open_with_threads).
    pub async fn open_if_room(
        db: &Database<F>,
        clock: Rc<dyn WallClock>,
        build_threads: usize,
        room: impl Fn(u64) -> bool,
    ) -> Result<Self> {
        let cat = Self::open_unbuilt(db, clock, build_threads).await?;
        if cat.build_space().await?.is_some_and(room) {
            cat.build_value_indexes().await?;
        }
        Ok(cat)
    }

    /// [`open_with_threads`](Self::open_with_threads) without building the
    /// value indexes that are deferred ([`defer_value_index`]): they stay
    /// deferred until [`build_value_indexes`] is called. For a database
    /// that is closed and opened again while requests wait, as after a
    /// compaction: a build reads every document of a collection.
    ///
    /// [`defer_value_index`]: Self::defer_value_index
    /// [`build_value_indexes`]: Self::build_value_indexes
    pub async fn open_unbuilt(
        db: &Database<F>,
        clock: Rc<dyn WallClock>,
        build_threads: usize,
    ) -> Result<Self> {
        let ids = db.named_tree("catalog.ids").await?;
        let bound = match ids.get(db.trees(), b"next").await? {
            Some(v) => u64::from_le_bytes(
                v.try_into()
                    .map_err(|_| corrupt("ID bound is not 8 bytes"))?,
            ),
            None => 1,
        };
        let cat = Self {
            db: db.clone(),
            meta: VTree::named(db, "catalog").await?,
            blobs: VTree::named(db, "catalog.blobs").await?,
            nodes: NodeStore::open(db).await?,
            paths: PathIndex::open(db).await?,
            values: ValueIndex::open(db).await?,
            ranges: RangeIndex::open(db).await?,
            evaluator: RefCell::new(Rc::new(SimpleKeyEvaluator)),
            handles: RefCell::new(HashMap::new()),
            fulltext: FullTextIndex::open(db).await?,
            ft_handles: RefCell::new(HashMap::new()),
            clock,
            ids,
            deferred_tree: db.named_tree("catalog.values-deferred").await?,
            // IDs below the logged bound may have been used before a crash.
            next_id: Cell::new(bound),
            id_bound: Cell::new(bound),
            id_extending: Cell::new(false),
            build_threads,
            building: Cell::new(false),
            maybe_pending: Cell::new(true),
            stream_min: Cell::new(STREAM_MIN_BYTES),
        };
        cat.refresh_paths().await?;
        cat.refresh_values().await?;
        cat.refresh_ranges().await?;
        cat.refresh_fulltext().await?;
        Ok(cat)
    }

    /// Rebuilds every full-text index in one transaction when its entries
    /// were built with another fold, analyzer or layout version. A new
    /// database only records the versions.
    async fn refresh_fulltext(&self) -> Result<()> {
        if self.fulltext.is_current(&self.db.snapshot()).await? {
            return Ok(());
        }
        let txn = self.db.begin().await?;
        let s = txn.snapshot().clone();
        for c in self.collections(&s).await? {
            for i in self.fulltexts_of(&s, c.id).await? {
                self.fulltext.clear(&txn, i.id).await?;
                self.build_fulltext(&txn, &c, &i).await?;
            }
        }
        self.fulltext.mark_current(&txn).await?;
        txn.commit().await?;
        Ok(())
    }

    /// The full-text indexes.
    pub fn fulltext(&self) -> &FullTextIndex<F> {
        &self.fulltext
    }

    /// The prepared form of full-text index `index`, for
    /// [`FullTextIndex::search`].
    pub fn fulltext_handle(&self, index: &FullTextInfo) -> Result<Rc<FullTextHandle>> {
        if let Some(h) = self.ft_handles.borrow().get(&index.id) {
            return Ok(h.clone());
        }
        let h = Rc::new(FullTextHandle::new(index.id, index.def.clone())?);
        self.ft_handles.borrow_mut().insert(index.id, h.clone());
        Ok(h)
    }

    async fn build_fulltext(
        &self,
        txn: &Txn<F>,
        coll: &CollectionInfo,
        index: &FullTextInfo,
    ) -> Result<()> {
        let h = self.fulltext_handle(index)?;
        let s = txn.snapshot().clone();
        // In ID order, as a build takes them, so the postings go straight
        // into packed records.
        let mut docs = self.documents(&s, &coll.name).await?;
        // A document that waits for its entries gets them, in this index
        // too, when its turn comes ([`index_pending`](Self::index_pending)).
        let waiting = self.pending_in(&s, coll.id).await?;
        docs.retain(|d| d.kind == DocumentKind::Xml && !waiting.contains(&d.id));
        docs.sort_unstable_by_key(|d| d.id);
        // Read after the snapshot, so it has every name its documents use;
        // the build's helper threads decode the documents with it.
        let names = self.nodes.name_table().await?;
        let mut build = self.fulltext.build(&h, BUILD_MEMORY);
        if let Some(n) = self.build_threads() {
            build = build.threads(n);
        }
        for d in docs {
            if let Some(doc) = self.nodes.read_encoded(&s, d.id).await? {
                let doc = BuildDoc::Encoded(doc, names.clone());
                build.add(txn, &self.paths, doc).await?;
            }
        }
        build.finish(txn).await?;
        Ok(())
    }

    /// Packs the postings of every full-text index into shared records
    /// (decision `fulltext-shared-records`), a batch of terms per
    /// transaction, so the index takes far less room once the database is
    /// compacted. The server runs it before compacting. Run it while no
    /// other transaction drops a full-text index; edits of documents may
    /// go on meanwhile, though one sharing words with a batch may fail
    /// with a write conflict and need a retry.
    pub async fn pack_fulltext(&self) -> Result<()> {
        let mut at = Some(PackedTo::default());
        while let Some(from) = at {
            at = self.pack_fulltext_part(from, 2000, || true).await?;
        }
        Ok(())
    }

    /// Does part of [`pack_fulltext`](Self::pack_fulltext), from `from`
    /// ([`PackedTo::default`] for the start): packs `terms` terms at a
    /// time until `enough` says so, in one transaction. Returns where to
    /// go on, or `None` when everything is packed. Indexes may come and go
    /// between two parts.
    ///
    /// # Errors
    /// As for [`pack_fulltext`](Self::pack_fulltext); nothing of the part
    /// is kept then.
    pub async fn pack_fulltext_part(
        &self,
        from: PackedTo,
        terms: usize,
        mut enough: impl FnMut() -> bool,
    ) -> Result<Option<PackedTo>> {
        let s = self.db.snapshot();
        let mut next: Option<FullTextInfo> = None;
        for c in self.collections(&s).await? {
            for i in self.fulltexts_of(&s, c.id).await? {
                if i.id >= from.index && next.as_ref().is_none_or(|n| i.id < n.id) {
                    next = Some(i);
                }
            }
        }
        let Some(info) = next else {
            return Ok(None);
        };
        let h = self.fulltext_handle(&info)?;
        let mut key = if info.id == from.index {
            from.key
        } else {
            Vec::new()
        };
        let txn = self.db.begin().await?;
        loop {
            match self.fulltext.pack(&txn, &h, &key, terms).await {
                Ok(Some(k)) => key = k,
                Ok(None) => {
                    txn.commit().await?;
                    // IDs are handed out in order, so new indexes come
                    // after every one there is.
                    return Ok(Some(PackedTo {
                        index: info.id + 1,
                        key: Vec::new(),
                    }));
                }
                Err(e) => {
                    txn.abort().await?;
                    return Err(e.into());
                }
            }
            if enough() {
                txn.commit().await?;
                return Ok(Some(PackedTo {
                    index: info.id,
                    key,
                }));
            }
        }
    }

    /// Declares full-text index `name` on `collection` and builds it for
    /// the documents already there, in `txn`. Fails when the definition
    /// has no unit path or the name is taken.
    pub async fn create_fulltext_index(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
        def: FullTextDef,
    ) -> Result<FullTextInfo> {
        check_name(name, false)?;
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let key = fulltext_key(coll.id, name);
        if self
            .meta
            .get(&self.db, txn.snapshot(), &key)
            .await?
            .is_some()
        {
            return Err(CatalogError::Exists(format!("full-text index {name}")));
        }
        def.check().map_err(urdr_index::IndexError::from)?;
        let info = FullTextInfo {
            collection: coll.id,
            name: name.to_owned(),
            id: self.new_id().await?,
            def,
        };
        self.build_fulltext(txn, &coll, &info).await?;
        self.meta.put(txn, &key, &info.encode()).await?;
        Ok(info)
    }

    /// Removes full-text index `name` of `collection` and its entries.
    pub async fn drop_fulltext_index(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
    ) -> Result<()> {
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let info = self
            .fulltext_index(txn.snapshot(), collection, name)
            .await?
            .ok_or_else(|| CatalogError::NotFound(format!("full-text index {name}")))?;
        self.fulltext.clear(txn, info.id).await?;
        self.meta.delete(txn, &fulltext_key(coll.id, name)).await?;
        Ok(())
    }

    /// Full-text index `name` of `collection`.
    pub async fn fulltext_index(
        &self,
        snapshot: &Snapshot,
        collection: &str,
        name: &str,
    ) -> Result<Option<FullTextInfo>> {
        let Some(c) = self.collection(snapshot, collection).await? else {
            return Ok(None);
        };
        match self
            .meta
            .get(&self.db, snapshot, &fulltext_key(c.id, name))
            .await?
        {
            Some(v) => Ok(Some(FullTextInfo::decode(c.id, name.to_owned(), &v)?)),
            None => Ok(None),
        }
    }

    /// Every full-text index of `collection`, by name.
    pub async fn fulltext_indexes(
        &self,
        snapshot: &Snapshot,
        collection: &str,
    ) -> Result<Vec<FullTextInfo>> {
        let c = self.need_collection(snapshot, collection).await?;
        self.fulltexts_of(snapshot, c.id).await
    }

    async fn fulltexts_of(&self, snapshot: &Snapshot, coll: u64) -> Result<Vec<FullTextInfo>> {
        let prefix = fulltext_prefix(coll);
        let mut out = Vec::new();
        for (k, v) in self.meta.prefix(&self.db, snapshot, &prefix).await? {
            let name = String::from_utf8(k[prefix.len()..].to_vec())
                .map_err(|_| corrupt("name is not UTF-8"))?;
            out.push(FullTextInfo::decode(coll, name, &v)?);
        }
        Ok(out)
    }

    /// Rebuilds every declared index in one transaction when collated keys
    /// were built with another sort-key version. A new database only
    /// records the version.
    async fn refresh_ranges(&self) -> Result<()> {
        if self.ranges.is_current(&self.db.snapshot()).await? {
            return Ok(());
        }
        let txn = self.db.begin().await?;
        let s = txn.snapshot().clone();
        for c in self.collections(&s).await? {
            for i in self.indexes(&s, &c.name).await? {
                self.ranges.clear(&txn, i.id).await?;
                self.build_index(&txn, &c, &i).await?;
            }
        }
        self.ranges.mark_current(&txn).await?;
        txn.commit().await?;
        Ok(())
    }

    /// Sets how key expressions of declared indexes are evaluated. The
    /// default, [`SimpleKeyEvaluator`], handles plain relative paths; the
    /// engine replaces it with the XQuery evaluator. Set it before storing
    /// documents: keys are computed when a document is stored.
    pub fn set_key_evaluator(&self, evaluator: Rc<dyn KeyEvaluator>) {
        *self.evaluator.borrow_mut() = evaluator;
    }

    /// The declared range indexes.
    pub fn ranges(&self) -> &RangeIndex<F> {
        &self.ranges
    }

    /// The prepared form of `index`, for [`RangeIndex::range`].
    pub fn range_handle(&self, index: &IndexInfo) -> Result<Rc<RangeIndexHandle>> {
        if let Some(h) = self.handles.borrow().get(&index.id) {
            return Ok(h.clone());
        }
        let h = Rc::new(RangeIndexHandle::new(index.id, index.def.clone())?);
        self.handles.borrow_mut().insert(index.id, h.clone());
        Ok(h)
    }

    async fn build_index(
        &self,
        txn: &Txn<F>,
        coll: &CollectionInfo,
        index: &IndexInfo,
    ) -> Result<()> {
        let h = self.range_handle(index)?;
        let eval = self.evaluator.borrow().clone();
        let s = txn.snapshot().clone();
        // In ID order, as a build takes them; the build writes the entries
        // in key order at the end.
        let mut docs = self.documents(&s, &coll.name).await?;
        // As in `build_fulltext`.
        let waiting = self.pending_in(&s, coll.id).await?;
        docs.retain(|d| d.kind == DocumentKind::Xml && !waiting.contains(&d.id));
        docs.sort_unstable_by_key(|d| d.id);
        let mut build = self.ranges.build(&h, REBUILD_MEMORY).await?;
        for d in docs {
            if let Some(doc) = self.nodes.read(&s, d.id).await? {
                let doc = Arc::new(doc);
                build.add(txn, &*eval, &self.paths, &doc).await?;
            }
        }
        build.finish(txn).await?;
        Ok(())
    }

    /// Declares range index `name` on `collection` and builds it for the
    /// documents already there, in `txn`. Fails when the definition is
    /// invalid, a key expression does not compile or fails on a stored
    /// node, or the name is taken.
    pub async fn create_index(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
        def: RangeIndexDef,
    ) -> Result<IndexInfo> {
        check_name(name, false)?;
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let key = index_key(coll.id, name);
        if self
            .meta
            .get(&self.db, txn.snapshot(), &key)
            .await?
            .is_some()
        {
            return Err(CatalogError::Exists(format!("index {name}")));
        }
        RangeIndex::<F>::check(&def, &**self.evaluator.borrow())?;
        let info = IndexInfo {
            collection: coll.id,
            name: name.to_owned(),
            id: self.new_id().await?,
            def,
        };
        self.build_index(txn, &coll, &info).await?;
        self.meta.put(txn, &key, &info.encode()).await?;
        Ok(info)
    }

    /// Removes range index `name` of `collection` and its entries.
    pub async fn drop_index(&self, txn: &Txn<F>, collection: &str, name: &str) -> Result<()> {
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let info = self
            .index(txn.snapshot(), collection, name)
            .await?
            .ok_or_else(|| CatalogError::NotFound(format!("index {name}")))?;
        self.ranges.clear(txn, info.id).await?;
        self.meta.delete(txn, &index_key(coll.id, name)).await?;
        Ok(())
    }

    /// Range index `name` of `collection`.
    pub async fn index(
        &self,
        snapshot: &Snapshot,
        collection: &str,
        name: &str,
    ) -> Result<Option<IndexInfo>> {
        let Some(c) = self.collection(snapshot, collection).await? else {
            return Ok(None);
        };
        match self
            .meta
            .get(&self.db, snapshot, &index_key(c.id, name))
            .await?
        {
            Some(v) => Ok(Some(IndexInfo::decode(c.id, name.to_owned(), &v)?)),
            None => Ok(None),
        }
    }

    /// Every range index of `collection`, by name.
    pub async fn indexes(&self, snapshot: &Snapshot, collection: &str) -> Result<Vec<IndexInfo>> {
        let c = self.need_collection(snapshot, collection).await?;
        self.indexes_of(snapshot, c.id).await
    }

    async fn indexes_of(&self, snapshot: &Snapshot, coll: u64) -> Result<Vec<IndexInfo>> {
        let prefix = index_prefix(coll);
        let mut out = Vec::new();
        for (k, v) in self.meta.prefix(&self.db, snapshot, &prefix).await? {
            let name = String::from_utf8(k[prefix.len()..].to_vec())
                .map_err(|_| corrupt("name is not UTF-8"))?;
            out.push(IndexInfo::decode(coll, name, &v)?);
        }
        Ok(out)
    }

    /// Rebuilds the path index in one transaction when it was built with
    /// another entry layout. A new database only records the version.
    async fn refresh_paths(&self) -> Result<()> {
        if self.paths.is_current(&self.db.snapshot()).await? {
            return Ok(());
        }
        let txn = self.db.begin().await?;
        let s = txn.snapshot().clone();
        self.paths.clear(&txn).await?;
        for c in self.collections(&s).await? {
            for d in self.documents(&s, &c.name).await? {
                if d.kind != DocumentKind::Xml {
                    continue;
                }
                if let Some(doc) = self.nodes.read(&s, d.id).await? {
                    self.paths.add(&txn, &doc).await?;
                }
            }
        }
        self.paths.mark_current(&txn).await?;
        txn.commit().await?;
        Ok(())
    }

    /// Rebuilds the value index from the documents when it was built with
    /// another fold version or entry layout (or before folded keys
    /// existed), then records the version. A crash before the record
    /// means another rebuild at the next open.
    async fn refresh_values(&self) -> Result<()> {
        if self.values.is_current(&self.db.snapshot()).await? {
            return Ok(());
        }
        self.rebuild_values(true).await?;
        let txn = self.db.begin().await?;
        self.values.mark_current(&txn).await?;
        txn.commit().await?;
        Ok(())
    }

    /// Turns the value index of `collection` off for a bulk import
    /// (decision `bulk-import`) until
    /// [`build_value_indexes`](Self::build_value_indexes): documents stored
    /// from now on get no value entries, which makes storing them much
    /// cheaper, and lookups in the collection use the path index instead.
    /// Each document is still visible as soon as its transaction commits.
    /// Returns whether the index was on; a collection with `path_index`
    /// off has none to defer.
    ///
    /// The mark is not transactional: it stays even if the import's
    /// transactions abort, and a crash leaves it for the next open, which
    /// builds the index.
    ///
    /// # Errors
    /// [`CatalogError::NotFound`] for an unknown collection; storage
    /// errors.
    pub async fn defer_value_index(&self, collection: &str) -> Result<bool> {
        let c = self
            .need_collection(&self.db.snapshot(), collection)
            .await?;
        if !c.has_value_index() {
            return Ok(false);
        }
        self.deferred_tree
            .put(self.db.trees(), &c.id.to_be_bytes(), DEFER_ALL)
            .await?;
        Ok(true)
    }

    /// Turns the value index of `collection` on or off (its `path_index`
    /// setting) in `txn`. Returns whether the setting changed.
    ///
    /// Either way the collection is marked as for a bulk import, before
    /// the setting is written: turned on, the index stays unused until
    /// [`build_value_indexes`](Self::build_value_indexes) has built it from
    /// the documents; turned off, that build drops its old entries, so
    /// their space comes back then. Until then lookups in the collection
    /// use the path index. Like [`defer_value_index`](Self::defer_value_index),
    /// the mark is not transactional: if `txn` aborts, the mark only makes
    /// the next build rebuild the collection's entries as they are.
    ///
    /// # Errors
    /// [`CatalogError::NotFound`] for an unknown collection; storage
    /// errors.
    pub async fn set_value_index(&self, txn: &Txn<F>, collection: &str, on: bool) -> Result<bool> {
        let mut c = self.need_collection(txn.snapshot(), collection).await?;
        if c.settings.path_index == on {
            return Ok(false);
        }
        // A bulk import's mark, deferring every index, stays as it is.
        if self.deferral(c.id).await?.is_none() {
            self.deferred_tree
                .put(self.db.trees(), &c.id.to_be_bytes(), DEFER_VALUES)
                .await?;
        }
        c.settings.path_index = on;
        c.changed = self.clock.now_micros();
        self.meta
            .put(txn, &coll_key(collection), &c.encode())
            .await?;
        Ok(true)
    }

    /// The threads index builds use, or `None` for the default.
    fn build_threads(&self) -> Option<usize> {
        Some(self.build_threads).filter(|&n| n > 0)
    }

    /// Builds the value index of every collection whose index is deferred,
    /// from its documents, page by page, keeping the entries of the other
    /// collections, and turns it on again. The database's open does this
    /// for imports a crash cut short.
    ///
    /// # Errors
    /// [`TxnError::Busy`] while a transaction runs, another rebuild or a
    /// backup is under way, or a snapshot older than the newest commit is
    /// in use; storage errors.
    pub async fn build_value_indexes(&self) -> Result<()> {
        self.rebuild_values(false).await
    }

    /// About how many bytes of disk
    /// [`build_value_indexes`](Self::build_value_indexes) may take while it
    /// runs, before it gives some of them back; `None` if nothing is
    /// deferred.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn build_space(&self) -> Result<Option<u64>> {
        self.space_to_build().await
    }

    /// The IDs of the collections whose value index is deferred, each with
    /// whether their full-text and range indexes are deferred too.
    async fn deferred(&self) -> Result<BTreeMap<u64, bool>> {
        let mut out = BTreeMap::new();
        let mut bad = false;
        self.deferred_tree
            .scan(self.db.trees(), &[], |k, v| {
                match <[u8; 8]>::try_from(k) {
                    Ok(b) => {
                        out.insert(u64::from_be_bytes(b), v == DEFER_ALL);
                    }
                    Err(_) => bad = true,
                }
                true
            })
            .await?;
        if bad {
            return Err(corrupt("deferred value index mark is not 8 bytes"));
        }
        Ok(out)
    }

    /// Whether the value index of collection `coll` is deferred: `None`
    /// when not, otherwise whether its full-text and range indexes are
    /// deferred too.
    async fn deferral(&self, coll: u64) -> Result<Option<bool>> {
        Ok(self
            .deferred_tree
            .get(self.db.trees(), &coll.to_be_bytes())
            .await?
            .map(|v| v == DEFER_ALL))
    }

    /// The node store holding the XML documents.
    pub fn nodes(&self) -> &NodeStore<F> {
        &self.nodes
    }

    /// The path summary and path index, kept up to date in the same
    /// transaction as every document change (invariant 9).
    pub fn paths(&self) -> &PathIndex<F> {
        &self.paths
    }

    /// The automatic path-value index, kept for collections whose
    /// `path_index` setting is on.
    pub fn values(&self) -> &ValueIndex<F> {
        &self.values
    }

    /// A new collection or document ID, never handed out before, even
    /// across crashes and aborted transactions.
    async fn new_id(&self) -> Result<u64> {
        loop {
            let id = self.next_id.get();
            if id < self.id_bound.get() {
                self.next_id.set(id + 1);
                return Ok(id);
            }
            if self.id_extending.replace(true) {
                urdr_txn::yield_now().await;
                continue;
            }
            let bound = self.id_bound.get() + ID_STEP;
            let r = self
                .ids
                .put(self.db.trees(), b"next", &bound.to_le_bytes())
                .await;
            self.id_extending.set(false);
            r?;
            self.id_bound.set(bound);
        }
    }

    /// Creates a collection.
    pub async fn create_collection(
        &self,
        txn: &Txn<F>,
        name: &str,
        settings: CollectionSettings,
    ) -> Result<CollectionInfo> {
        check_name(name, true)?;
        if self.collection(txn.snapshot(), name).await?.is_some() {
            return Err(CatalogError::Exists(format!("collection {name}")));
        }
        let now = self.clock.now_micros();
        let info = CollectionInfo {
            name: name.to_owned(),
            id: self.new_id().await?,
            created: now,
            changed: now,
            settings,
            values_deferred: false,
            indexes_deferred: false,
        };
        self.meta.put(txn, &coll_key(name), &info.encode()).await?;
        Ok(info)
    }

    /// The collection called `name`.
    pub async fn collection(
        &self,
        snapshot: &Snapshot,
        name: &str,
    ) -> Result<Option<CollectionInfo>> {
        match self.meta.get(&self.db, snapshot, &coll_key(name)).await? {
            Some(v) => {
                let mut c = CollectionInfo::decode(name.to_owned(), &v)?;
                let mark = self.deferral(c.id).await?;
                c.values_deferred = mark.is_some();
                c.indexes_deferred = mark == Some(true) || self.has_pending(snapshot, c.id).await?;
                Ok(Some(c))
            }
            None => Ok(None),
        }
    }

    async fn need_collection(&self, snapshot: &Snapshot, name: &str) -> Result<CollectionInfo> {
        self.collection(snapshot, name)
            .await?
            .ok_or_else(|| CatalogError::NotFound(format!("collection {name}")))
    }

    /// Every collection, by name.
    pub async fn collections(&self, snapshot: &Snapshot) -> Result<Vec<CollectionInfo>> {
        let deferred = self.deferred().await?;
        let mut out = Vec::new();
        for (k, v) in self.meta.prefix(&self.db, snapshot, &[COLL]).await? {
            let name =
                String::from_utf8(k[1..].to_vec()).map_err(|_| corrupt("name is not UTF-8"))?;
            let mut c = CollectionInfo::decode(name, &v)?;
            let mark = deferred.get(&c.id).copied();
            c.values_deferred = mark.is_some();
            c.indexes_deferred = mark == Some(true) || self.has_pending(snapshot, c.id).await?;
            out.push(c);
        }
        Ok(out)
    }

    /// Renames a collection; its documents stay in it.
    pub async fn rename_collection(&self, txn: &Txn<F>, from: &str, to: &str) -> Result<()> {
        check_name(to, true)?;
        let mut info = self.need_collection(txn.snapshot(), from).await?;
        if self.collection(txn.snapshot(), to).await?.is_some() {
            return Err(CatalogError::Exists(format!("collection {to}")));
        }
        self.meta.delete(txn, &coll_key(from)).await?;
        info.name = to.to_owned();
        info.changed = self.clock.now_micros();
        self.meta.put(txn, &coll_key(to), &info.encode()).await?;
        Ok(())
    }

    /// Drops a collection and every document in it.
    pub async fn drop_collection(&self, txn: &Txn<F>, name: &str) -> Result<()> {
        let info = self.need_collection(txn.snapshot(), name).await?;
        for d in self.documents(txn.snapshot(), name).await? {
            self.remove_content(txn, &d).await?;
            self.meta.delete(txn, &doc_key(info.id, &d.name)).await?;
        }
        for i in self.indexes_of(txn.snapshot(), info.id).await? {
            self.ranges.clear(txn, i.id).await?;
            self.meta.delete(txn, &index_key(info.id, &i.name)).await?;
        }
        for i in self.fulltexts_of(txn.snapshot(), info.id).await? {
            self.fulltext.clear(txn, i.id).await?;
            self.meta
                .delete(txn, &fulltext_key(info.id, &i.name))
                .await?;
        }
        self.meta.delete(txn, &coll_key(name)).await?;
        Ok(())
    }

    /// The document `name` in collection `collection`.
    pub async fn document(
        &self,
        snapshot: &Snapshot,
        collection: &str,
        name: &str,
    ) -> Result<Option<DocumentInfo>> {
        let Some(c) = self.collection(snapshot, collection).await? else {
            return Ok(None);
        };
        match self
            .meta
            .get(&self.db, snapshot, &doc_key(c.id, name))
            .await?
        {
            Some(v) => Ok(Some(DocumentInfo::decode(c.id, name.to_owned(), &v)?)),
            None => Ok(None),
        }
    }

    /// Every document in `collection`, by name.
    pub async fn documents(
        &self,
        snapshot: &Snapshot,
        collection: &str,
    ) -> Result<Vec<DocumentInfo>> {
        let c = self.need_collection(snapshot, collection).await?;
        let prefix = doc_prefix(c.id);
        let mut out = Vec::new();
        for (k, v) in self.meta.prefix(&self.db, snapshot, &prefix).await? {
            let name = String::from_utf8(k[prefix.len()..].to_vec())
                .map_err(|_| corrupt("name is not UTF-8"))?;
            out.push(DocumentInfo::decode(c.id, name, &v)?);
        }
        Ok(out)
    }

    async fn remove_content(&self, txn: &Txn<F>, d: &DocumentInfo) -> Result<()> {
        match d.kind {
            DocumentKind::Xml => {
                self.remove_entries(txn, d).await?;
                self.nodes.delete(txn, d.id).await?;
            }
            DocumentKind::Binary => {
                let prefix = d.id.to_be_bytes();
                for (k, _) in self.blobs.prefix(&self.db, txn.snapshot(), &prefix).await? {
                    self.blobs.delete(txn, &k).await?;
                }
            }
        }
        Ok(())
    }

    /// Removes the index entries of the XML document `d`, keeping its
    /// nodes. A document of more than the stream threshold
    /// ([`set_stream_min_bytes`](Self::set_stream_min_bytes)) is read a
    /// part at a time.
    async fn remove_entries(&self, txn: &Txn<F>, d: &DocumentInfo) -> Result<()> {
        if d.size >= self.stream_min.get() as u64 {
            return self.remove_entries_in_parts(txn, d).await;
        }
        if let Some(doc) = self.nodes.read(txn.snapshot(), d.id).await? {
            let doc = Arc::new(doc);
            let mark = self.deferral(d.collection).await?;
            // A document stored in batches may still wait for its
            // full-text and range entries; then it has none to remove.
            let waiting = self.stop_waiting(txn, d.collection, d.id).await?;
            // Deferred indexes are cleared and built from the documents
            // still there, so they need no removals now.
            let all_deferred = mark == Some(true) || waiting;
            let indexes = if all_deferred {
                Vec::new()
            } else {
                self.indexes_of(txn.snapshot(), d.collection).await?
            };
            if !indexes.is_empty() {
                let eval = self.evaluator.borrow().clone();
                for i in &indexes {
                    let h = self.range_handle(i)?;
                    self.ranges
                        .remove(txn, &h, &*eval, &self.paths, &doc)
                        .await?;
                }
            }
            if !all_deferred {
                for i in &self.fulltexts_of(txn.snapshot(), d.collection).await? {
                    let h = self.fulltext_handle(i)?;
                    self.fulltext.remove(txn, &h, &self.paths, &doc).await?;
                }
            }
            // A deferred index drops the entries of documents
            // that are gone when it is built.
            if mark.is_none() {
                self.values.remove(txn, &self.paths, &doc).await?;
            }
            self.paths.remove(txn, &doc).await?;
        }
        Ok(())
    }

    /// [`remove_entries`](Self::remove_entries) of a big document: its
    /// full-text entries from its units read a batch at a time, its path
    /// and value entries from its records read a few chunks at a time.
    /// Only range entries still need the document whole.
    async fn remove_entries_in_parts(&self, txn: &Txn<F>, d: &DocumentInfo) -> Result<()> {
        let snapshot = txn.snapshot();
        let Some(mut cursor) = self.nodes.open_cursor(snapshot, d.id).await? else {
            return Ok(());
        };
        let mark = self.deferral(d.collection).await?;
        let waiting = self.stop_waiting(txn, d.collection, d.id).await?;
        // Full-text and range entries first: they find the document's
        // nodes in the path index.
        if mark != Some(true) && !waiting {
            for i in &self.fulltexts_of(snapshot, d.collection).await? {
                let h = self.fulltext_handle(i)?;
                if self.fulltext.indexed(snapshot, &h, d.id).await? {
                    let parts = self.fulltext_parts(snapshot, &h, &cursor).await?;
                    parts.remove(&self.fulltext, txn).await?;
                }
            }
            self.range_entries_in_parts(txn, d.collection, &cursor, false)
                .await?;
        }
        let names = self.nodes.name_table().await?;
        let mut paths = self.paths.removal(d.id);
        // A deferred value index drops the entries of documents that are
        // gone when it is built.
        let mut values = if mark.is_none() {
            Some(self.values.entries(d.id, STREAM_SORT_MEMORY).await?)
        } else {
            None
        };
        while !cursor.is_done() {
            let records = self
                .nodes
                .read_next(snapshot, &mut cursor, STREAM_CHUNKS)
                .await?
                .into_records()?;
            let postings = paths.push(&self.paths, &records, names.map()).await?;
            if let Some(v) = &mut values {
                v.push(&records, postings).await?;
            }
        }
        if let Some(v) = values {
            v.remove_from(&self.values, txn).await?;
        }
        paths.remove(&self.paths, txn).await?;
        Ok(())
    }

    /// Adds (or removes) the entries of the document `cursor` reads in
    /// the range indexes of collection `coll`. For an index whose keys
    /// read only their node's subtree, the target's nodes are read
    /// [`UNITS_PER_PART`] at a time; the other indexes read the document
    /// whole, once.
    async fn range_entries_in_parts(
        &self,
        txn: &Txn<F>,
        coll: u64,
        cursor: &ChunkCursor,
        add: bool,
    ) -> Result<()> {
        let snapshot = txn.snapshot();
        let doc = cursor.doc_id();
        let indexes = self.indexes_of(snapshot, coll).await?;
        if indexes.is_empty() {
            return Ok(());
        }
        let eval = self.evaluator.borrow().clone();
        let mut whole: Option<Arc<StoredDocument>> = None;
        for i in &indexes {
            let h = self.range_handle(i)?;
            let in_parts = h
                .def()
                .fields
                .iter()
                .all(|f| eval.reads_subtree_only(&f.expr));
            if !in_parts {
                if whole.is_none() {
                    whole = self.nodes.read(snapshot, doc).await?.map(Arc::new);
                }
                if let Some(stored) = &whole {
                    if add {
                        self.ranges
                            .add(txn, &h, &*eval, &self.paths, stored)
                            .await?;
                    } else {
                        self.ranges
                            .remove(txn, &h, &*eval, &self.paths, stored)
                            .await?;
                    }
                }
                continue;
            }
            let mut parts = if add {
                self.ranges.add_parts(&h, doc)
            } else {
                match self.ranges.remove_parts(txn, &h, doc).await? {
                    Some(p) => p,
                    None => continue,
                }
            };
            let ids = self.paths.match_paths(&h.def().target);
            let targets: Vec<OrdPath> = self
                .paths
                .lookup(snapshot, &ids, Some(doc))
                .await?
                .into_iter()
                .map(|p| p.label)
                .collect();
            for batch in targets.chunks(UNITS_PER_PART) {
                let part = self
                    .nodes
                    .read_partial_at(snapshot, cursor, batch)
                    .await?
                    .ok_or_else(|| corrupt(format!("nodes of document {doc} are missing")))?;
                parts.push(txn, &*eval, &Arc::new(part), batch).await?;
            }
            parts.finish(txn).await?;
        }
        Ok(())
    }

    /// The full-text entries of the document `cursor` reads in index
    /// `h`, collected from its units read [`UNITS_PER_PART`] at a time.
    async fn fulltext_parts(
        &self,
        snapshot: &Snapshot,
        h: &FullTextHandle,
        cursor: &ChunkCursor,
    ) -> Result<FullTextParts<F>> {
        let doc = cursor.doc_id();
        let mut ids = Vec::new();
        for t in &h.def().units {
            ids.extend(self.paths.match_paths(t));
        }
        ids.sort_unstable();
        ids.dedup();
        let units: Vec<OrdPath> = self
            .paths
            .lookup(snapshot, &ids, Some(doc))
            .await?
            .into_iter()
            .map(|p| p.label)
            .collect();
        let mut parts = self.fulltext.parts(h, doc, STREAM_SORT_MEMORY).await?;
        for batch in units.chunks(UNITS_PER_PART) {
            let part = self
                .nodes
                .read_partial_at(snapshot, cursor, batch)
                .await?
                .ok_or_else(|| corrupt(format!("units of document {doc} are missing")))?;
            parts.push(h, &part, batch).await?;
        }
        Ok(parts)
    }

    /// Writes the entry for a new or replaced document; returns it.
    async fn put_entry(
        &self,
        txn: &Txn<F>,
        coll: &CollectionInfo,
        name: &str,
        kind: DocumentKind,
    ) -> Result<DocumentInfo> {
        check_name(name, false)?;
        let now = self.clock.now_micros();
        let old = self.document(txn.snapshot(), &coll.name, name).await?;
        let created = match &old {
            Some(d) => {
                self.remove_content(txn, d).await?;
                d.created
            }
            None => now,
        };
        let id = self.new_id().await?;
        Ok(DocumentInfo {
            collection: coll.id,
            name: name.to_owned(),
            id,
            version: id,
            kind,
            size: 0,
            created,
            changed: now,
        })
    }

    /// Stores an XML document, replacing any document of that name.
    ///
    /// A document of more than [`STREAM_MIN_BYTES`] (see
    /// [`set_stream_min_bytes`](Self::set_stream_min_bytes)) is stored a batch of
    /// records at a time, with its path and value entries sorted in a
    /// bounded amount of memory, so its size does not set the memory the
    /// store takes. Its full-text and range entries are left to
    /// [`index_pending`](Self::index_pending); until then searches and
    /// lookups in its collection read the text (`indexes_deferred`).
    pub async fn store_xml(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
        xml: &[u8],
    ) -> Result<DocumentInfo> {
        if xml.len() > self.stream_min.get() {
            return self.store_in_batches(txn, collection, name, xml).await;
        }
        self.store_document(txn, collection, name, Xml::Text(xml))
            .await
    }

    /// Sets the size above which [`store_xml`](Self::store_xml) stores a
    /// document in batches ([`STREAM_MIN_BYTES`] by default).
    pub fn set_stream_min_bytes(&self, bytes: usize) {
        self.stream_min.set(bytes);
    }

    /// [`store_xml`](Self::store_xml) a batch of records at a time.
    async fn store_in_batches(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
        xml: &[u8],
    ) -> Result<DocumentInfo> {
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let mut info = self.put_entry(txn, &coll, name, DocumentKind::Xml).await?;
        let mut parser = StreamParser::new(xml)?;
        let mut writer = self.nodes.write_doc(txn, info.id).await?;
        let mut paths = self.paths.entries(info.id, STREAM_SORT_MEMORY).await?;
        let mut values = if coll.has_value_index() {
            Some(self.values.entries(info.id, STREAM_SORT_MEMORY).await?)
        } else {
            None
        };
        while let Some(batch) = parser.next_batch(STREAM_BATCH)? {
            let records = writer.write(batch).await?;
            let postings = paths.push(&self.paths, &records, writer.names()).await?;
            if let Some(v) = &mut values {
                v.push(&records, postings).await?;
            }
        }
        let stats = writer.finish().await?;
        paths.add(&self.paths, txn).await?;
        if let Some(v) = values {
            v.add_to(&self.values, txn).await?;
        }
        // A bulk import's build adds every document's entries anyway.
        if self.deferral(coll.id).await? != Some(true)
            && self
                .has_text_or_range_indexes(txn.snapshot(), coll.id)
                .await?
        {
            self.meta
                .put(txn, &pending_key(coll.id, info.id), &[])
                .await?;
            self.maybe_pending.set(true);
        }
        info.size = stats.bytes as u64;
        self.meta
            .put(txn, &doc_key(coll.id, name), &info.encode())
            .await?;
        Ok(info)
    }

    async fn has_text_or_range_indexes(&self, snapshot: &Snapshot, coll: u64) -> Result<bool> {
        Ok(!self.fulltexts_of(snapshot, coll).await?.is_empty()
            || !self.indexes_of(snapshot, coll).await?.is_empty())
    }

    /// Whether a document of collection `coll` waits for its full-text and
    /// range entries in `snapshot`.
    async fn has_pending(&self, snapshot: &Snapshot, coll: u64) -> Result<bool> {
        if !self.maybe_pending.get() {
            return Ok(false);
        }
        let mut prefix = vec![PENDING];
        prefix.extend_from_slice(&coll.to_be_bytes());
        Ok(!self
            .meta
            .prefix(&self.db, snapshot, &prefix)
            .await?
            .is_empty())
    }

    /// The documents of collection `coll` that wait for their full-text
    /// and range entries.
    pub(crate) async fn pending_in(&self, snapshot: &Snapshot, coll: u64) -> Result<HashSet<u64>> {
        let mut prefix = vec![PENDING];
        prefix.extend_from_slice(&coll.to_be_bytes());
        let marks = self.meta.prefix(&self.db, snapshot, &prefix).await?;
        marks
            .iter()
            .map(|(k, _)| {
                k.get(9..17)
                    .and_then(|b| <[u8; 8]>::try_from(b).ok())
                    .map(u64::from_be_bytes)
                    .ok_or_else(|| corrupt("pending mark is not 17 bytes"))
            })
            .collect()
    }

    /// Adds the full-text and range entries of the documents stored in
    /// batches that wait for them, each in a transaction of its own, and
    /// returns how many it indexed. The database thread calls it after
    /// each job while no transaction is open; a document whose
    /// transaction has not committed is left for the next call.
    ///
    /// # Errors
    /// Storage errors, or a range key expression that fails.
    pub async fn index_pending(&self) -> Result<usize> {
        if !self.maybe_pending.get() {
            return Ok(0);
        }
        let waiting = self
            .meta
            .prefix(&self.db, &self.db.snapshot(), &[PENDING])
            .await?;
        let mut done = 0;
        for (k, _) in waiting {
            let (Some(coll), Some(doc)) = (k.get(1..9), k.get(9..17)) else {
                return Err(corrupt("pending mark is not 17 bytes"));
            };
            let coll = u64::from_be_bytes(coll.try_into().map_err(|_| corrupt("pending mark"))?);
            let doc = u64::from_be_bytes(doc.try_into().map_err(|_| corrupt("pending mark"))?);
            let txn = self.db.begin().await?;
            let snapshot = txn.snapshot();
            // Gone, or replaced, since: its mark went with it.
            if self.meta.get(&self.db, snapshot, &k).await?.is_none() {
                txn.abort().await?;
                continue;
            }
            if let Some(cursor) = self.nodes.open_cursor(snapshot, doc).await? {
                for i in &self.fulltexts_of(snapshot, coll).await? {
                    let h = self.fulltext_handle(i)?;
                    let parts = self.fulltext_parts(snapshot, &h, &cursor).await?;
                    parts.add(&self.fulltext, &txn).await?;
                }
                self.range_entries_in_parts(&txn, coll, &cursor, true)
                    .await?;
            }
            self.meta.delete(&txn, &k).await?;
            txn.commit().await?;
            done += 1;
        }
        let left = self
            .meta
            .prefix(&self.db, &self.db.snapshot(), &[PENDING])
            .await?;
        self.maybe_pending.set(!left.is_empty());
        Ok(done)
    }

    /// Like [`store_xml`](Self::store_xml), for a document the caller has
    /// parsed already, so the parse can run on another thread.
    pub async fn store_events(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
        events: &[Event],
    ) -> Result<DocumentInfo> {
        self.store_document(txn, collection, name, Xml::Events(events))
            .await
    }

    /// Like [`store_xml`](Self::store_xml), for a document the caller has
    /// parsed already with [`ParsedDocument::parse`], so the parse can run
    /// on another thread and the text can be freed before storing.
    pub async fn store_parsed(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
        parsed: ParsedDocument,
    ) -> Result<DocumentInfo> {
        self.store_document(txn, collection, name, Xml::Parsed(parsed))
            .await
    }

    async fn store_document(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
        xml: Xml<'_>,
    ) -> Result<DocumentInfo> {
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let mut info = self.put_entry(txn, &coll, name, DocumentKind::Xml).await?;
        let (stats, doc) = match xml {
            Xml::Text(text) => self.nodes.store_xml_doc(txn, info.id, text).await?,
            Xml::Events(events) => self.nodes.store_events_doc(txn, info.id, events).await?,
            Xml::Parsed(parsed) => self.nodes.store_parsed_doc(txn, info.id, parsed).await?,
        };
        self.add_content(txn, &coll, doc).await?;
        info.size = stats.bytes as u64;
        self.meta
            .put(txn, &doc_key(coll.id, name), &info.encode())
            .await?;
        Ok(info)
    }

    /// Stores a new version of the XML document `collection/name`, which
    /// must still be `old` (U-04): `events` are its content, and `kept`
    /// gives for each node the label it keeps from `old`, or `None` for a
    /// new node, as [`NodeStore::store_version`] takes them. The document
    /// keeps its ID and gets a new version (decision `document-versions`).
    /// Only the parts of it with a change are written, in `txn`, and only
    /// the index entries of nodes the change touches (decision
    /// `partial-writes`).
    ///
    /// `old` may have been read around the nodes the update changes
    /// ([`NodeStore::read_around`], decision `edit-reads`). Where an index
    /// needs more of the document than that, it is read here.
    ///
    /// # Errors
    /// [`CatalogError::Changed`] if the document is not `old` any more,
    /// [`CatalogError::NotFound`] if it is gone, or what storing fails
    /// with.
    pub async fn update_xml(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
        old: &StoredDocument,
        events: &[Event],
        kept: &[Option<OrdPath>],
    ) -> Result<DocumentInfo> {
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let d = self
            .document(txn.snapshot(), collection, name)
            .await?
            .ok_or_else(|| CatalogError::NotFound(format!("document {collection}/{name}")))?;
        if d.kind != DocumentKind::Xml || (d.id, d.version) != (old.doc_id(), old.version()) {
            return Err(CatalogError::Changed(format!(
                "document {collection}/{name}"
            )));
        }
        let mut info = DocumentInfo {
            version: self.new_id().await?,
            changed: self.clock.now_micros(),
            ..d
        };
        let new = self
            .nodes
            .prepare_version(old, info.version, events, kept)
            .await?;
        let edit = self.edit_of(txn, &coll, old, &new).await?;
        let stats = self.nodes.write_version(txn, old, &new).await?;
        self.edit_entries(txn, &coll, &edit).await?;
        info.size = stats.bytes as u64;
        self.meta
            .put(txn, &doc_key(coll.id, name), &info.encode())
            .await?;
        Ok(info)
    }

    /// The edit that makes `old` into `new`, with as much of both versions
    /// as the indexes of collection `coll` need. The document must still
    /// be stored as `old`.
    async fn edit_of(
        &self,
        txn: &Txn<F>,
        coll: &CollectionInfo,
        old: &StoredDocument,
        new: &NewVersion,
    ) -> Result<DocEdit> {
        let edit = |old: StoredDocument, doc: StoredDocument| {
            DocEdit::new(Arc::new(old), Arc::new(doc), &new.changes)
        };
        let first = edit(old.again(), new.doc.again());
        if !old.is_partial() {
            return Ok(first);
        }
        let snapshot = txn.snapshot();
        let doc = old.doc_id();
        let before = match self.reach(snapshot, coll, &first).await? {
            Reach::Enough => return Ok(first),
            Reach::Parts(parts) => self.nodes.read_around(snapshot, doc, &parts).await?,
            Reach::Whole => None,
        };
        let before = match before {
            Some(d) => d,
            None => self
                .nodes
                .read(snapshot, doc)
                .await?
                .ok_or_else(|| corrupt(format!("document {doc} has no content")))?,
        };
        let after = self.nodes.with_changes(&before, new)?;
        Ok(edit(before, after))
    }

    /// How much of the document the indexes of `coll` need for `edit`.
    async fn reach(
        &self,
        snapshot: &Snapshot,
        coll: &CollectionInfo,
        edit: &DocEdit,
    ) -> Result<Reach> {
        let mark = self.deferral(coll.id).await?;
        let mut ranges = Vec::new();
        let mut units = Vec::new();
        // Deferred indexes are built from the documents later.
        if mark != Some(true) {
            let waiting = self
                .waits(snapshot, coll.id, edit.old().doc_id())
                .await?
                .is_some();
            for i in &self.fulltexts_of(snapshot, coll.id).await? {
                let h = self.fulltext_handle(i)?;
                if waiting {
                    return Ok(Reach::Whole);
                }
                if keeps_units(&h, edit) {
                    continue;
                }
                if !self
                    .fulltext
                    .can_edit(snapshot, &h, &self.paths, edit)
                    .await?
                {
                    return Ok(Reach::Whole);
                }
                units.extend(h.def().units.iter().cloned());
            }
            for i in &self.indexes_of(snapshot, coll.id).await? {
                if waiting {
                    return Ok(Reach::Whole);
                }
                ranges.push(self.range_handle(i)?);
            }
        }
        let values = (coll.has_value_index() && mark.is_none()).then_some(&self.values);
        let eval = self.evaluator.borrow().clone();
        let reach = edit
            .reach(snapshot, &self.paths, values, &ranges, &units, &*eval)
            .await?;
        Ok(reach)
    }

    /// Changes the index entries of a document of collection `coll` to
    /// those of its new version, which must be stored already.
    async fn edit_entries(
        &self,
        txn: &Txn<F>,
        coll: &CollectionInfo,
        edit: &DocEdit,
    ) -> Result<()> {
        // The path index first: the others need the new version's paths.
        self.paths.edit(txn, edit).await?;
        let mark = self.deferral(coll.id).await?;
        if coll.has_value_index() && mark.is_none() {
            self.values.edit(txn, &self.paths, edit).await?;
        }
        let (old, new) = (edit.old(), edit.new_version());
        // A document stored in batches may still wait for its full-text
        // and range entries. Then it has none, and gets them now.
        let waiting = self.stop_waiting(txn, coll.id, new.doc_id()).await?;
        // Deferred indexes are built from the documents later.
        if mark == Some(true) {
            return Ok(());
        }
        for i in &self.fulltexts_of(txn.snapshot(), coll.id).await? {
            let h = self.fulltext_handle(i)?;
            if waiting {
                self.fulltext.add(txn, &h, &self.paths, new).await?;
                continue;
            }
            if keeps_units(&h, edit) || self.fulltext.edit(txn, &h, &self.paths, edit).await? {
                continue;
            }
            // `edit_of` read the whole document for this.
            if old.is_partial() {
                return Err(corrupt("a full-text index needs the whole document"));
            }
            self.fulltext.remove(txn, &h, &self.paths, old).await?;
            self.fulltext.add(txn, &h, &self.paths, new).await?;
        }
        let indexes = self.indexes_of(txn.snapshot(), coll.id).await?;
        let eval = self.evaluator.borrow().clone();
        for i in &indexes {
            let h = self.range_handle(i)?;
            if waiting {
                self.ranges.add(txn, &h, &*eval, &self.paths, new).await?;
                continue;
            }
            if self.ranges.edit(txn, &h, &*eval, &self.paths, edit).await? {
                continue;
            }
            let doc = new.doc_id();
            let all = self.nodes.read(txn.snapshot(), doc).await?;
            let all = all.ok_or_else(|| corrupt(format!("document {doc} has no content")))?;
            self.ranges
                .redo(txn, &h, &*eval, &self.paths, &Arc::new(all))
                .await?;
        }
        Ok(())
    }

    /// Whether document `doc` of collection `coll`, stored in batches,
    /// still waits for its full-text and range entries; it waits no more.
    async fn stop_waiting(&self, txn: &Txn<F>, coll: u64, doc: u64) -> Result<bool> {
        let pending = self.waits(txn.snapshot(), coll, doc).await?;
        if let Some(key) = &pending {
            self.meta.delete(txn, key).await?;
        }
        Ok(pending.is_some())
    }

    /// The key of the record that says so, when document `doc` of
    /// collection `coll`, stored in batches, still waits for its full-text
    /// and range entries.
    async fn waits(&self, snapshot: &Snapshot, coll: u64, doc: u64) -> Result<Option<Vec<u8>>> {
        if !self.maybe_pending.get() {
            return Ok(None);
        }
        let key = pending_key(coll, doc);
        let found = self.meta.get(&self.db, snapshot, &key).await?;
        Ok(found.map(|_| key))
    }

    /// Adds the index entries of a stored document.
    async fn add_content(
        &self,
        txn: &Txn<F>,
        coll: &CollectionInfo,
        doc: StoredDocument,
    ) -> Result<()> {
        self.paths.add(txn, &doc).await?;
        if coll.has_value_index() {
            self.values.add(txn, &self.paths, &doc).await?;
        }
        // A bulk import's documents get these entries when the deferred
        // indexes are built. (`indexes_deferred` is also set while a
        // document stored in batches waits for its entries; the others
        // still get theirs now.)
        if self.deferral(coll.id).await? == Some(true) {
            return Ok(());
        }
        for i in &self.fulltexts_of(txn.snapshot(), coll.id).await? {
            let h = self.fulltext_handle(i)?;
            self.fulltext.add(txn, &h, &self.paths, &doc).await?;
        }
        let indexes = self.indexes_of(txn.snapshot(), coll.id).await?;
        if !indexes.is_empty() {
            let doc = Arc::new(doc);
            let eval = self.evaluator.borrow().clone();
            for i in &indexes {
                let h = self.range_handle(i)?;
                self.ranges.add(txn, &h, &*eval, &self.paths, &doc).await?;
            }
        }
        Ok(())
    }

    /// Stores a binary resource, replacing any document of that name.
    pub async fn store_binary(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
        bytes: &[u8],
    ) -> Result<DocumentInfo> {
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let mut info = self
            .put_entry(txn, &coll, name, DocumentKind::Binary)
            .await?;
        for (i, part) in bytes.chunks(BLOB_PART).enumerate() {
            let mut k = info.id.to_be_bytes().to_vec();
            k.extend_from_slice(&(i as u64).to_be_bytes());
            self.blobs.put(txn, &k, part).await?;
        }
        info.size = bytes.len() as u64;
        self.meta
            .put(txn, &doc_key(coll.id, name), &info.encode())
            .await?;
        Ok(info)
    }

    /// Reads an XML document for queries. Its document URI is
    /// `/collection/name`.
    pub async fn read_xml(
        &self,
        snapshot: &Snapshot,
        collection: &str,
        name: &str,
    ) -> Result<Option<Arc<StoredDocument>>> {
        let Some(d) = self.document(snapshot, collection, name).await? else {
            return Ok(None);
        };
        if d.kind != DocumentKind::Xml {
            return Ok(None);
        }
        let doc = self
            .nodes
            .read(snapshot, d.id)
            .await?
            .ok_or_else(|| corrupt(format!("document {collection}/{name} has no content")))?;
        Ok(Some(Arc::new(
            doc.with_version(d.version)
                .with_document_uri(format!("/{collection}/{name}")),
        )))
    }

    /// Opens a stored XML document for reading a few chunks at a time
    /// with [`NodeStore::read_next`] on the same snapshot, as streamed
    /// transformations read it; `None` when there is no such XML
    /// document.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn open_xml_cursor(
        &self,
        snapshot: &Snapshot,
        collection: &str,
        name: &str,
    ) -> Result<Option<urdr_nodestore::ChunkCursor>> {
        let Some(d) = self.document(snapshot, collection, name).await? else {
            return Ok(None);
        };
        if d.kind != DocumentKind::Xml {
            return Ok(None);
        }
        Ok(self.nodes.open_cursor(snapshot, d.id).await?)
    }

    /// Reads a binary resource.
    pub async fn read_binary(
        &self,
        snapshot: &Snapshot,
        collection: &str,
        name: &str,
    ) -> Result<Option<Vec<u8>>> {
        let Some(d) = self.document(snapshot, collection, name).await? else {
            return Ok(None);
        };
        if d.kind != DocumentKind::Binary {
            return Ok(None);
        }
        let parts = self
            .blobs
            .prefix(&self.db, snapshot, &d.id.to_be_bytes())
            .await?;
        let bytes: Vec<u8> = parts.into_iter().flat_map(|(_, p)| p).collect();
        if bytes.len() as u64 != d.size {
            return Err(corrupt(format!(
                "binary {collection}/{name} has the wrong size"
            )));
        }
        Ok(Some(bytes))
    }

    /// Renames a document within its collection.
    pub async fn rename_document(
        &self,
        txn: &Txn<F>,
        collection: &str,
        from: &str,
        to: &str,
    ) -> Result<()> {
        check_name(to, false)?;
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let mut d = self
            .document(txn.snapshot(), collection, from)
            .await?
            .ok_or_else(|| CatalogError::NotFound(format!("document {collection}/{from}")))?;
        if self
            .document(txn.snapshot(), collection, to)
            .await?
            .is_some()
        {
            return Err(CatalogError::Exists(format!("document {collection}/{to}")));
        }
        self.meta.delete(txn, &doc_key(coll.id, from)).await?;
        d.name = to.to_owned();
        d.changed = self.clock.now_micros();
        self.meta
            .put(txn, &doc_key(coll.id, to), &d.encode())
            .await?;
        Ok(())
    }

    /// Moves a document to another name, in its collection or in another
    /// one. It keeps its ID, so its version token and node IDs, and
    /// leaves the indexes of its old collection for those of its new one.
    ///
    /// # Errors
    /// [`CatalogError::NotFound`] if the document or either collection
    /// is missing, [`CatalogError::Exists`] if `to` is taken, or what
    /// storing fails with.
    pub async fn move_document(
        &self,
        txn: &Txn<F>,
        (collection, name): (&str, &str),
        (to_collection, to): (&str, &str),
    ) -> Result<DocumentInfo> {
        check_name(to, false)?;
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let target = self.need_collection(txn.snapshot(), to_collection).await?;
        let mut d = self
            .document(txn.snapshot(), collection, name)
            .await?
            .ok_or_else(|| CatalogError::NotFound(format!("document {collection}/{name}")))?;
        if self
            .document(txn.snapshot(), to_collection, to)
            .await?
            .is_some()
        {
            return Err(CatalogError::Exists(format!(
                "document {to_collection}/{to}"
            )));
        }
        let moves = coll.id != target.id && d.kind == DocumentKind::Xml;
        if moves {
            self.remove_entries(txn, &d).await?;
        }
        self.meta.delete(txn, &doc_key(coll.id, name)).await?;
        d.collection = target.id;
        d.name = to.to_owned();
        d.changed = self.clock.now_micros();
        self.meta
            .put(txn, &doc_key(target.id, to), &d.encode())
            .await?;
        if moves && let Some(doc) = self.nodes.read(txn.snapshot(), d.id).await? {
            self.add_content(txn, &target, doc).await?;
        }
        Ok(d)
    }

    /// Deletes a document; returns whether it existed.
    pub async fn delete_document(
        &self,
        txn: &Txn<F>,
        collection: &str,
        name: &str,
    ) -> Result<bool> {
        let coll = self.need_collection(txn.snapshot(), collection).await?;
        let Some(d) = self.document(txn.snapshot(), collection, name).await? else {
            return Ok(false);
        };
        self.remove_content(txn, &d).await?;
        self.meta.delete(txn, &doc_key(coll.id, name)).await?;
        Ok(true)
    }
}
