//! Documents as chunks of records, with a chunk directory (decision 25).
//!
//! # Layout
//!
//! A document's records are cut into *chunks* of about [`CHUNK_TARGET`]
//! bytes, always after a labeled record. A chunk is stored as consecutive
//! parts of at most [`PART_SIZE`] bytes, because one B+tree entry holds
//! about 1 KB (Martin's choice: split chunks into parts rather than add a
//! chunk page type).
//!
//! | Tree | Key | Value |
//! | --- | --- | --- |
//! | `nodes.dir` | document ID (8, big-endian) + label of the chunk's last labeled record, or `0xFF` for the last chunk | chunk ID (4), parts (2), stored bytes (4), and for a compressed chunk its bytes before compression (4) |
//! | `nodes.chunks` | document ID (8) + chunk ID (4) + part (2), big-endian | part bytes |
//!
//! A chunk is compressed as one LZ4 block when that makes it smaller
//! (decision `chunk-compression`); its directory entry then has the
//! fourth field.
//!
//! Both are versioned trees, so a document is stored, replaced and deleted
//! inside a transaction. Because directory keys are the chunk's *last*
//! label, the chunk holding any label is the first directory entry at or
//! after it: one lookup. Rewriting or splitting a chunk changes directory
//! entries and chunk IDs, never labels (invariant 6).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use urdr_io::Fs;
use urdr_txn::{Database, Snapshot, Txn, VTree, prefix_end};
use urdr_xml_parse::Event;

use crate::build::{Built, build, build_xml, relabel};
use crate::doc::Builder;
use crate::doc::StoredDocument;
use crate::edit::Changes;
use crate::error::{NodeStoreError, Result, corrupt};
use crate::names::{Name, Names};
use crate::ordpath::{self, AFTER_ALL, OrdPath};
use crate::record::{BodyRef, Decoded, K_ATTRIBUTE, K_MARKER, Reader, Record, encode};
use crate::version::keep_markup;

/// The size a chunk is cut at, in bytes. A lookup of one node reads its
/// chunk from the start up to the node, so smaller chunks make lookups
/// cheaper and cost a little space and whole-document read time (decision
/// `chunk-size`). Used only when writing: chunks of any size read alike.
pub const CHUNK_TARGET: usize = 4 * 1024;

/// Key length of a chunk part: document (8) + chunk (4) + part (2).
const PART_KEY: usize = 14;

/// The most bytes of a chunk one B+tree entry holds.
pub const PART_SIZE: usize = 960;

const _: () = assert!(PART_SIZE <= 1000 - PART_KEY - urdr_txn::VERSION_HEADER);

/// What storing a document wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DocStats {
    /// XDM nodes, attributes included.
    pub nodes: usize,
    /// Chunks.
    pub chunks: usize,
    /// Encoded bytes.
    pub bytes: usize,
    /// Bytes stored, after compression.
    pub stored: usize,
}

/// One entry of a document's chunk directory.
#[derive(Debug, Clone)]
pub(crate) struct DirEntry {
    /// The chunk's last label, or `[AFTER_ALL]` for the last chunk.
    pub(crate) end: Vec<u8>,
    pub(crate) chunk: u32,
    pub(crate) parts: u16,
    /// Bytes stored in the parts.
    pub(crate) len: usize,
    /// Bytes before compression, for a compressed chunk.
    pub(crate) raw: Option<usize>,
}

/// One chunk's bytes as stored: compressed when `raw` is its size before
/// compression.
#[derive(Debug, Clone)]
pub(crate) struct StoredChunk {
    chunk: u32,
    bytes: Vec<u8>,
    raw: Option<usize>,
}

impl StoredChunk {
    /// The chunk's records' bytes, decompressed.
    fn decompress(self, doc: u64) -> Result<Vec<u8>> {
        match self.raw {
            None => Ok(self.bytes),
            Some(raw) => self.unpack(doc, raw),
        }
    }

    /// Decompresses a compressed chunk of `raw` bytes.
    fn unpack(&self, doc: u64, raw: usize) -> Result<Vec<u8>> {
        let bytes = lz4_flex::block::decompress(&self.bytes, raw).map_err(|err| {
            corrupt(format!(
                "chunk {} of document {doc} does not decompress: {err}",
                self.chunk
            ))
        })?;
        if bytes.len() != raw {
            return Err(corrupt(format!(
                "chunk {} of document {doc} decompresses to the wrong size",
                self.chunk
            )));
        }
        Ok(bytes)
    }

    /// Adds the chunk's records' bytes, decompressed, to `out`.
    fn decompress_into(&self, doc: u64, out: &mut Vec<u8>) -> Result<()> {
        let Some(raw) = self.raw else {
            out.extend_from_slice(&self.bytes);
            return Ok(());
        };
        let start = out.len();
        out.resize(start + raw, 0);
        let n =
            lz4_flex::block::decompress_into(&self.bytes, &mut out[start..]).map_err(|err| {
                corrupt(format!(
                    "chunk {} of document {doc} does not decompress: {err}",
                    self.chunk
                ))
            })?;
        if n != raw {
            return Err(corrupt(format!(
                "chunk {} of document {doc} decompresses to the wrong size",
                self.chunk
            )));
        }
        Ok(())
    }

    /// Decompresses the chunk and adds its records to `records`.
    pub(crate) fn decode_into(self, doc: u64, records: &mut Vec<Record>) -> Result<()> {
        let bytes = self.decompress(doc)?;
        let mut reader = Reader::new(&bytes);
        while let Some(r) = reader.next_record()? {
            records.push(r);
        }
        Ok(())
    }

    /// Whether the chunk's last labeled record is an attribute, found
    /// without building any record.
    fn ends_in_attribute(&self, doc: u64) -> Result<bool> {
        let unpacked;
        let bytes = match self.raw {
            None => &self.bytes,
            Some(raw) => {
                unpacked = self.unpack(doc, raw)?;
                &unpacked
            }
        };
        let mut reader = Reader::new(bytes);
        let mut last = false;
        while let Some(d) = reader.next_filtered(&mut |_, _| false)? {
            if let Decoded::Skipped { attribute } = d {
                last = attribute;
            }
        }
        Ok(last)
    }
}

/// A document's chunks as stored, read by [`NodeStore::read_encoded`] and
/// not yet decompressed or decoded.
#[derive(Debug, Clone)]
pub struct EncodedDocument {
    doc: u64,
    chunks: Vec<StoredChunk>,
}

impl EncodedDocument {
    /// The document ID in the node store.
    pub fn doc_id(&self) -> u64 {
        self.doc
    }

    /// Bytes of the chunks as stored.
    pub fn stored_bytes(&self) -> usize {
        self.chunks.iter().map(|c| c.bytes.len()).sum()
    }

    /// Adds the chunks of `next`, which follow these in the same
    /// document: the pieces [`NodeStore::read_next`] gives, put together
    /// again, decode as the whole document does.
    ///
    /// # Errors
    /// `next` holds chunks of another document.
    pub fn append(&mut self, next: Self) -> Result<()> {
        if next.doc != self.doc {
            return Err(corrupt(format!(
                "chunks of document {} cannot follow chunks of document {}",
                next.doc, self.doc
            )));
        }
        self.chunks.extend(next.chunks);
        Ok(())
    }

    /// Decompresses and decodes the document, taking the names its
    /// elements and attributes use from `names`; the same document
    /// [`NodeStore::read`] gives.
    ///
    /// # Errors
    /// A damaged chunk, or a name not in `names` (a table read before the
    /// snapshot the document was read from).
    pub fn decode(self, names: &NameTable) -> Result<StoredDocument> {
        let (builder, data) = index_chunks(self.doc, &self.chunks)?;
        let used = names.used(builder.used_names())?;
        builder.finish(self.doc, data, used)
    }
}

impl EncodedDocument {
    /// Decompresses and decodes the chunks into their records, in
    /// document order, without building a tree: what a streamed read
    /// ([`NodeStore::read_next`]) turns into events with
    /// [`RecordEvents`](crate::RecordEvents).
    ///
    /// # Errors
    /// A damaged chunk.
    pub fn into_records(self) -> Result<Vec<Record>> {
        let mut records = Vec::new();
        for c in self.chunks {
            c.decode_into(self.doc, &mut records)?;
        }
        Ok(records)
    }
}

/// The chunks of a document that hold what a partial read needs, read by
/// [`NodeStore::read_partial_encoded`] and not yet decompressed or
/// decoded, with the document's chunk directory and the targets.
#[derive(Debug, Clone)]
pub struct EncodedPartial {
    doc: u64,
    dir: Vec<DirEntry>,
    targets: Vec<OrdPath>,
    /// The chunks read, by their place in `dir`.
    chunks: BTreeMap<usize, StoredChunk>,
}

impl EncodedPartial {
    /// The document ID in the node store.
    pub fn doc_id(&self) -> u64 {
        self.doc
    }

    /// Bytes of the chunks as stored.
    pub fn stored_bytes(&self) -> usize {
        self.chunks.values().map(|c| c.bytes.len()).sum()
    }

    /// Decompresses the chunks and decodes the records the targets need,
    /// taking their names from `names`: the same document
    /// [`NodeStore::read_partial`] gives, `None` when no target is in the
    /// document. Needs no storage, so it may run on another thread.
    ///
    /// # Errors
    /// A damaged chunk, or a name not in `names` (a table read before the
    /// snapshot the chunks were read from).
    pub fn decode(self, names: &NameTable) -> Result<Option<StoredDocument>> {
        let (builder, data) = index_partial(self.doc, &self.dir, &self.chunks, &self.targets)?;
        if builder.is_empty() {
            return Ok(None);
        }
        let used = names.used(builder.used_names())?;
        builder
            .finish(self.doc, data, used)
            .map(|d| Some(d.into_partial()))
    }
}

/// Where a streamed read of a document is ([`NodeStore::open_cursor`]):
/// its chunk directory, as the snapshot it was opened with sees it, and
/// the next chunk to read. Reading a document a few chunks at a time
/// holds only those chunks in memory, besides the directory.
#[derive(Debug, Clone)]
pub struct ChunkCursor {
    doc: u64,
    dir: Vec<DirEntry>,
    next: usize,
}

impl ChunkCursor {
    /// The document ID in the node store.
    pub fn doc_id(&self) -> u64 {
        self.doc
    }

    /// Whether every chunk was read.
    pub fn is_done(&self) -> bool {
        self.next >= self.dir.len()
    }
}

/// A new version of a stored document that is not written yet
/// ([`NodeStore::prepare_version`]).
#[derive(Debug)]
pub struct NewVersion {
    /// The version, or as much of it as was read of the one before.
    pub doc: StoredDocument,
    /// How it differs from the one before.
    pub changes: Changes,
}

/// The names of a database by ID, from [`NodeStore::name_table`], for
/// [`EncodedDocument::decode`]. Cloning it is cheap.
#[derive(Debug, Clone, Default)]
pub struct NameTable {
    names: Arc<HashMap<u32, Arc<Name>>>,
}

impl NameTable {
    /// Every name, by dictionary ID.
    pub fn map(&self) -> &HashMap<u32, Arc<Name>> {
        &self.names
    }

    /// The name with dictionary ID `id`.
    pub fn get(&self, id: u32) -> Option<&Name> {
        self.names.get(&id).map(|n| &**n)
    }

    /// How many names the table holds.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Whether the table holds no name.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// The names with the dictionary IDs `ids`, by ID.
    fn used(&self, ids: &[u32]) -> Result<HashMap<u32, Arc<Name>>> {
        ids.iter()
            .map(|&id| {
                let n = self
                    .names
                    .get(&id)
                    .ok_or_else(|| corrupt(format!("name {id} is not in the name table")))?;
                Ok((id, Arc::clone(n)))
            })
            .collect()
    }
}

/// A document parsed into the records it is stored as, ready for
/// [`NodeStore::store_parsed_doc`]. Parsing builds the records from the
/// parser's borrowed tags and text, piece by piece, so no events are made
/// and the document is never in memory twice, and it needs
/// no database, so it can run on another thread.
#[derive(Debug)]
pub struct ParsedDocument(Built);

impl ParsedDocument {
    /// Parses `xml` (namespaces on, no external entities).
    ///
    /// # Errors
    /// [`NodeStoreError::Xml`] if `xml` is not well-formed.
    pub fn parse(xml: &[u8]) -> Result<Self> {
        Ok(Self(build_xml(xml)?))
    }

    /// The document made of `events`.
    ///
    /// # Errors
    /// [`NodeStoreError::BadEvents`] if the events do not form a document.
    pub fn from_events(events: &[Event]) -> Result<Self> {
        Ok(Self(build(events)?))
    }
}

/// The node store of one database.
pub struct NodeStore<F: Fs + Clone> {
    db: Database<F>,
    pub(crate) dir: VTree,
    pub(crate) chunks: VTree,
    names: Names<F>,
}

impl<F: Fs + Clone> std::fmt::Debug for NodeStore<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeStore").finish_non_exhaustive()
    }
}

fn bad_events(what: String) -> NodeStoreError {
    NodeStoreError::BadEvents(what)
}

fn doc_key(doc: u64) -> [u8; 8] {
    doc.to_be_bytes()
}

pub(crate) fn part_key(doc: u64, chunk: u32, part: u16) -> Vec<u8> {
    let mut k = Vec::with_capacity(PART_KEY);
    k.extend_from_slice(&doc.to_be_bytes());
    k.extend_from_slice(&chunk.to_be_bytes());
    k.extend_from_slice(&part.to_be_bytes());
    k
}

/// Joins the parts of chunk `e` of `doc`, as read in key order, into the
/// chunk as stored, checking them against its directory entry.
fn assemble_chunk(doc: u64, e: &DirEntry, mut parts: Vec<Vec<u8>>) -> Result<StoredChunk> {
    if parts.len() != usize::from(e.parts) {
        return Err(corrupt(format!(
            "chunk {} of document {doc} has {} parts, not {}",
            e.chunk,
            parts.len(),
            e.parts
        )));
    }
    // A chunk of one part (most are) is that part's bytes as read.
    let bytes = if parts.len() == 1 {
        parts.pop().unwrap_or_default()
    } else {
        let mut bytes = Vec::with_capacity(e.len);
        for p in &parts {
            bytes.extend_from_slice(p);
        }
        bytes
    };
    if bytes.len() != e.len {
        return Err(corrupt(format!(
            "chunk {} of document {doc} has the wrong size",
            e.chunk
        )));
    }
    Ok(StoredChunk {
        chunk: e.chunk,
        bytes,
        raw: e.raw,
    })
}

/// Which records [`NodeStore::read_partial`] keeps for its targets: a
/// target, its ancestors and its subtree, and the attributes of its
/// ancestors. Labels sort in document order and a label is an ancestor
/// of another exactly when its bytes are a prefix of the other's, so with
/// the targets sorted each question is a binary search, not a pass over
/// every target for every record read.
struct Wanted<'a> {
    /// The targets' labels, sorted and without duplicates.
    sorted: Vec<&'a [u8]>,
    /// For each of `sorted`, the nearest earlier one that is a proper
    /// prefix of it (its nearest ancestor among the targets).
    up: Vec<Option<usize>>,
    /// The label depth of each of `sorted`.
    depths: Vec<usize>,
}

impl<'a> Wanted<'a> {
    fn new(targets: &'a [OrdPath]) -> Self {
        let mut pairs: Vec<(&[u8], usize)> =
            targets.iter().map(|t| (t.as_bytes(), t.depth())).collect();
        pairs.sort_unstable_by(|a, b| a.0.cmp(b.0));
        pairs.dedup_by(|a, b| a.0 == b.0);
        let (sorted, depths): (Vec<&[u8]>, Vec<usize>) = pairs.into_iter().unzip();
        let mut up: Vec<Option<usize>> = Vec::with_capacity(sorted.len());
        for (i, t) in sorted.iter().enumerate() {
            // The targets that are prefixes of `t` are those on the chain
            // of the target just before it, and the target itself.
            let mut j = i.checked_sub(1);
            while let Some(k) = j {
                if t.starts_with(sorted[k]) {
                    break;
                }
                j = up[k];
            }
            up.push(j);
        }
        Self { sorted, up, depths }
    }

    /// The depth of the outermost target that is `l` or an ancestor of
    /// it, if any: every such target is on the chain of the last target
    /// at or before `l`.
    fn outermost_depth(&self, l: &[u8]) -> Option<usize> {
        let at = self.sorted.partition_point(|t| *t <= l);
        let mut j = at.checked_sub(1);
        let mut found = None;
        while let Some(k) = j {
            if l.starts_with(self.sorted[k]) {
                found = Some(k);
            } else if found.is_some() {
                break;
            }
            j = self.up[k];
        }
        found.map(|k| self.depths[k])
    }

    /// Whether the record labeled `l` is wanted; `attribute` says whether
    /// it is an attribute.
    fn wants(&self, l: &[u8], attribute: bool) -> bool {
        let at = self.sorted.partition_point(|t| *t < l);
        // `l` is a target or the ancestor of one: the targets starting
        // with `l` are the ones from `at` on, if any.
        if self.sorted.get(at).is_some_and(|t| t.starts_with(l)) {
            return true;
        }
        // `l` is in a target's subtree: every target that is a prefix of
        // `l` sorts before it, and lies on the chain of the last target
        // before it (anything between such a target and `l` starts with
        // that target too).
        let mut j = at.checked_sub(1);
        while let Some(k) = j {
            if l.starts_with(self.sorted[k]) {
                return true;
            }
            j = self.up[k];
        }
        // An attribute of an ancestor of a target: a target longer than
        // the attribute's element's label starts with it. Those targets
        // start at the element's place; at most the first of them is the
        // element itself.
        if attribute && let Some(n) = ordpath::parent_len(l) {
            let p = &l[..n];
            let from = self.sorted.partition_point(|t| *t < p);
            return self.sorted[from..]
                .iter()
                .take(2)
                .any(|t| t.len() > n && t.starts_with(p));
        }
        false
    }
}

impl<F: Fs + Clone> NodeStore<F> {
    /// The node store of `db`, creating its trees on first use.
    pub async fn open(db: &Database<F>) -> Result<Self> {
        Ok(Self {
            db: db.clone(),
            dir: VTree::named(db, "nodes.dir").await?,
            chunks: VTree::named(db, "nodes.chunks").await?,
            names: Names::open(db).await?,
        })
    }

    /// Parses `xml` (namespaces on, no external entities) and stores it as
    /// document `doc`, replacing any document stored under that ID.
    pub async fn store_xml(&self, txn: &Txn<F>, doc: u64, xml: &[u8]) -> Result<DocStats> {
        Ok(self.store_xml_doc(txn, doc, xml).await?.0)
    }

    /// Stores the document made of `events` as document `doc`, replacing
    /// any document stored under that ID. Chunks are written in key order.
    pub async fn store_events(&self, txn: &Txn<F>, doc: u64, events: &[Event]) -> Result<DocStats> {
        Ok(self.store_events_doc(txn, doc, events).await?.0)
    }

    /// Like [`store_xml`](Self::store_xml), also returning the stored
    /// document, so indexes can be updated in the same transaction without
    /// reading it back.
    pub async fn store_xml_doc(
        &self,
        txn: &Txn<F>,
        doc: u64,
        xml: &[u8],
    ) -> Result<(DocStats, StoredDocument)> {
        self.store_parsed_doc(txn, doc, ParsedDocument::parse(xml)?)
            .await
    }

    /// Like [`store_events`](Self::store_events), also returning the stored
    /// document.
    pub async fn store_events_doc(
        &self,
        txn: &Txn<F>,
        doc: u64,
        events: &[Event],
    ) -> Result<(DocStats, StoredDocument)> {
        self.store_parsed_doc(txn, doc, ParsedDocument::from_events(events)?)
            .await
    }

    /// Like [`store_events_doc`](Self::store_events_doc), for a document
    /// parsed with [`ParsedDocument::parse`], which can run on another
    /// thread and never holds all of the parser's events at once.
    pub async fn store_parsed_doc(
        &self,
        txn: &Txn<F>,
        doc: u64,
        parsed: ParsedDocument,
    ) -> Result<(DocStats, StoredDocument)> {
        self.delete(txn, doc).await?;
        let mut built = parsed.0;
        let names = self.intern(&mut built).await?;
        self.write_records(txn, doc, built.records, names).await
    }

    /// Stores an edited document, `old`, as version `version` of it, made
    /// of `events` (U-03), under the ID `doc`. That is `old`'s own ID when
    /// the new version takes its place (decision `document-versions`), and
    /// anything stored under `doc` goes in the same transaction, so readers
    /// see one version or the other. With another ID, `old` is left as it
    /// is. Nodes that were in `old` keep their labels:
    /// `kept` has one entry per node of the new document after the
    /// document node, in document order, holding the node's label in
    /// `old` or `None` for a new node. The order counts an element, then
    /// its attributes, then its content; a text node is a run of character
    /// data inside an element, as the parser reports it.
    ///
    /// New nodes get labels between their kept neighbours, ending with the
    /// stamp `version` (see [`OrdPath::between`]), so no label of an
    /// earlier version is ever reused, even one whose node was deleted
    /// since. `version` must therefore be greater than `old`'s
    /// ([`StoredDocument::version`]) and those of all versions before it,
    /// as the catalog's are.
    ///
    /// Unchanged kept nodes keep the markup they had in `old` (entity
    /// references, CDATA sections, written attribute values, tag forms),
    /// and so does the document outside its element when `events` have
    /// nothing there: see `docs/storage/nodestore.md`.
    ///
    /// When `doc` is `old`'s own ID, what is stored under it must be
    /// `old`. Only the chunks holding records that changed are then
    /// written, unless that is most of them (decision `partial-writes`),
    /// and the changes are returned, for the indexes.
    ///
    /// A kept label that is not a node of `old`, belongs to a node of
    /// another kind, or is not where its new parent and siblings allow
    /// fails with [`NodeStoreError::BadEvents`](crate::NodeStoreError).
    pub async fn store_version(
        &self,
        txn: &Txn<F>,
        old: &StoredDocument,
        doc: u64,
        version: u64,
        events: &[Event],
        kept: &[Option<OrdPath>],
    ) -> Result<(DocStats, StoredDocument, Option<Changes>)> {
        let new = self.prepare_version(old, version, events, kept).await?;
        if doc == old.doc_id() {
            let stats = self.write_version(txn, old, &new).await?;
            return Ok((stats, new.doc, Some(new.changes)));
        }
        if old.is_partial() {
            return Err(bad_events(
                "a document read in part cannot be copied".into(),
            ));
        }
        let NewVersion { doc: new, .. } = new;
        self.delete(txn, doc).await?;
        let stats = self.write_all(txn, doc, new.records()).await?;
        let new = StoredDocument::new(doc, new.records().to_vec(), new.names().clone())?;
        Ok((stats, new.with_version(version), None))
    }

    /// Makes the next version of the document `old` is a version of, as
    /// [`store_version`](Self::store_version) does under the same ID, but
    /// writes nothing of it yet (only names the database did not know):
    /// [`write_version`](Self::write_version) does.
    ///
    /// `old` may be read in part, for an edit of the nodes it was read
    /// around ([`read_around`](Self::read_around)); the version is then
    /// the same part of the new one.
    ///
    /// # Errors
    /// As for [`store_version`](Self::store_version).
    pub async fn prepare_version(
        &self,
        old: &StoredDocument,
        version: u64,
        events: &[Event],
        kept: &[Option<OrdPath>],
    ) -> Result<NewVersion> {
        if version <= old.version() {
            return Err(bad_events(format!(
                "new version {version} is not after version {}",
                old.version()
            )));
        }
        if old.is_partial() && old.whole_parts().is_empty() {
            return Err(bad_events(
                "a document read in part cannot be changed".into(),
            ));
        }
        let mut built = build(events)?;
        let names = self.intern(&mut built).await?;
        let mut records = built.records;
        relabel(&mut records, kept, version)?;
        // A kept node must have been in `old`, as a node of the same kind.
        let nodes = records.iter().filter(|r| r.label.is_some()).skip(1);
        for (r, k) in nodes.zip(kept) {
            let Some(k) = k else { continue };
            let same = old.record(k).is_some_and(|o| {
                std::mem::discriminant(&o.body) == std::mem::discriminant(&r.body)
            });
            if !same {
                return Err(bad_events(format!(
                    "kept label {k} is not a node of the same kind in the old version"
                )));
            }
        }
        keep_markup(&mut records, old);
        let changes = Changes::between(old.records(), &records);
        let doc = StoredDocument::new(old.doc_id(), records, names)?.with_version(version);
        let doc = if old.is_partial() {
            doc.with_whole_parts(old.whole_parts().to_vec())
        } else {
            doc
        };
        Ok(NewVersion { doc, changes })
    }

    /// Writes `new`, made from `old`, which must be what is stored under
    /// its ID: only the chunks holding records that changed, unless that
    /// is most of them and `new` has all of the document.
    ///
    /// # Errors
    /// Storage errors, and a node to add that is there already.
    pub async fn write_version(
        &self,
        txn: &Txn<F>,
        old: &StoredDocument,
        new: &NewVersion,
    ) -> Result<DocStats> {
        let doc = old.doc_id();
        let part = old.is_partial().then_some(old);
        let nodes = new.doc.node_count();
        if let Some(stats) = self.write_changes(txn, doc, &new.changes, part).await? {
            return Ok(DocStats { nodes, ..stats });
        }
        self.delete(txn, doc).await?;
        self.write_all(txn, doc, new.doc.records()).await
    }

    /// `before`, a version of a document, whole or in part, with what
    /// `new` changes of it.
    ///
    /// # Errors
    /// Changes that do not fit `before`.
    pub fn with_changes(
        &self,
        before: &StoredDocument,
        new: &NewVersion,
    ) -> Result<StoredDocument> {
        let changed: Vec<_> = new.changes.nodes.iter().collect();
        let records = Changes::apply(
            before.records().to_vec(),
            &changed,
            new.changes.end.as_ref(),
        );
        let mut names = before.names().clone();
        names.extend(new.doc.names().iter().map(|(id, n)| (*id, Arc::clone(n))));
        let doc = StoredDocument::new(before.doc_id(), records, names)?;
        let doc = doc.with_version(new.doc.version());
        Ok(if before.is_partial() {
            doc.with_whole_parts(before.whole_parts().to_vec())
        } else {
            doc
        })
    }

    /// Interns every name `built` uses and gives its records their
    /// names' dictionary IDs; returns the names by ID.
    async fn intern(&self, built: &mut Built) -> Result<HashMap<u32, Arc<Name>>> {
        let mut ids = Vec::with_capacity(built.names.len());
        let mut names = HashMap::with_capacity(built.names.len());
        for n in std::mem::take(&mut built.names) {
            let id = self.names.intern(&n).await?;
            ids.push(id);
            names.insert(id, Arc::new(n));
        }
        built.resolve(&ids)?;
        Ok(names)
    }

    /// Writes `records` as document `doc`, in chunks in key order.
    pub(crate) async fn write_records(
        &self,
        txn: &Txn<F>,
        doc: u64,
        records: Vec<Record>,
        names: HashMap<u32, Arc<Name>>,
    ) -> Result<(DocStats, StoredDocument)> {
        let stats = self.write_all(txn, doc, &records).await?;
        Ok((stats, StoredDocument::new(doc, records, names)?))
    }

    async fn write_all(&self, txn: &Txn<F>, doc: u64, records: &[Record]) -> Result<DocStats> {
        let mut w = ChunkWriter::default();
        for r in records {
            w.push(self, txn, doc, r).await?;
        }
        w.finish(self, txn, doc).await
    }

    /// The name with dictionary ID `id`.
    pub(crate) async fn name(&self, id: u32) -> Result<Arc<Name>> {
        self.names.get(id).await
    }

    /// Starts storing document `doc` a batch of records at a time,
    /// replacing any document stored under that ID: see [`DocWriter`].
    pub async fn write_doc<'s>(&'s self, txn: &'s Txn<F>, doc: u64) -> Result<DocWriter<'s, F>> {
        self.delete(txn, doc).await?;
        Ok(DocWriter {
            store: self,
            txn,
            doc,
            ids: Vec::new(),
            names: HashMap::new(),
            chunks: ChunkWriter::default(),
        })
    }

    /// Writes one chunk, compressed when that makes it smaller; returns
    /// its directory entry.
    pub(crate) async fn write_chunk(
        &self,
        txn: &Txn<F>,
        doc: u64,
        chunk: u32,
        last: Option<&OrdPath>,
        bytes: &[u8],
    ) -> Result<DirEntry> {
        let packed = lz4_flex::block::compress(bytes);
        let (stored, raw) = if packed.len() < bytes.len() {
            (&packed[..], Some(bytes.len()))
        } else {
            (bytes, None)
        };
        let parts = stored.chunks(PART_SIZE).count();
        let parts16 = u16::try_from(parts).map_err(|_| corrupt("chunk has too many parts"))?;
        let len = |n: usize| u32::try_from(n).map_err(|_| corrupt("chunk too large"));
        let mut dir_key = doc_key(doc).to_vec();
        match last {
            Some(l) => dir_key.extend_from_slice(l.as_bytes()),
            None => dir_key.push(AFTER_ALL),
        }
        let mut v = Vec::with_capacity(14);
        v.extend_from_slice(&chunk.to_le_bytes());
        v.extend_from_slice(&parts16.to_le_bytes());
        v.extend_from_slice(&len(stored.len())?.to_le_bytes());
        if let Some(raw) = raw {
            v.extend_from_slice(&len(raw)?.to_le_bytes());
        }
        self.dir.put(txn, &dir_key, &v).await?;
        for (i, part) in stored.chunks(PART_SIZE).enumerate() {
            self.chunks
                .put(txn, &part_key(doc, chunk, i as u16), part)
                .await?;
        }
        Ok(DirEntry {
            end: dir_key.split_off(8),
            chunk,
            parts: parts16,
            len: stored.len(),
            raw,
        })
    }

    /// Deletes document `doc`; returns whether `txn` saw it.
    pub async fn delete(&self, txn: &Txn<F>, doc: u64) -> Result<bool> {
        // The parts are found from the directory, so the chunks are not
        // read: deleting a big document holds only its directory.
        let dir = self.directory(txn.snapshot(), doc).await?;
        let prefix = doc_key(doc);
        let mut key = Vec::with_capacity(prefix.len() + 16);
        for e in &dir {
            key.clear();
            key.extend_from_slice(&prefix);
            key.extend_from_slice(&e.end);
            self.dir.delete(txn, &key).await?;
            for part in 0..e.parts {
                self.chunks
                    .delete(txn, &part_key(doc, e.chunk, part))
                    .await?;
            }
        }
        Ok(!dir.is_empty())
    }

    /// Whether document `doc` exists in `snapshot`.
    pub async fn exists(&self, snapshot: &Snapshot, doc: u64) -> Result<bool> {
        let prefix = doc_key(doc);
        let end = prefix_end(&prefix);
        let found = self
            .dir
            .range(&self.db, snapshot, &prefix, end.as_deref())
            .await?;
        Ok(!found.is_empty())
    }

    /// The chunk directory of `doc`: each chunk's last label (or
    /// `[AFTER_ALL]`), ID, part count and size, in label order.
    pub(crate) async fn directory(&self, snapshot: &Snapshot, doc: u64) -> Result<Vec<DirEntry>> {
        let prefix = doc_key(doc);
        let dir = self.dir.prefix(&self.db, snapshot, &prefix).await?;
        dir.into_iter()
            .map(|(k, v)| {
                let raw = match v.len() {
                    10 => None,
                    14 => Some(u32::from_le_bytes([v[10], v[11], v[12], v[13]]) as usize),
                    _ => return Err(corrupt("chunk directory entry is not 10 or 14 bytes")),
                };
                Ok(DirEntry {
                    end: k[prefix.len()..].to_vec(),
                    chunk: u32::from_le_bytes([v[0], v[1], v[2], v[3]]),
                    parts: u16::from_le_bytes([v[4], v[5]]),
                    len: u32::from_le_bytes([v[6], v[7], v[8], v[9]]) as usize,
                    raw,
                })
            })
            .collect()
    }

    /// Reads one chunk's parts, as stored.
    pub(crate) async fn fetch_chunk(
        &self,
        snapshot: &Snapshot,
        doc: u64,
        e: &DirEntry,
    ) -> Result<StoredChunk> {
        let mut start = doc_key(doc).to_vec();
        start.extend_from_slice(&e.chunk.to_be_bytes());
        let end = prefix_end(&start);
        let found = self
            .chunks
            .range(&self.db, snapshot, &start, end.as_deref())
            .await?;
        assemble_chunk(doc, e, found.into_iter().map(|(_, p)| p).collect())
    }

    /// Reads every chunk in `dir`, the directory of `doc`, as stored and
    /// in directory order: one walk down the chunk tree and one scan along
    /// its leaves for the whole document, where
    /// [`fetch_chunk`](Self::fetch_chunk) walks down once per chunk.
    async fn fetch_all(
        &self,
        snapshot: &Snapshot,
        doc: u64,
        dir: &[DirEntry],
    ) -> Result<Vec<StoredChunk>> {
        let start = doc_key(doc);
        let end = prefix_end(&start);
        let found = self
            .chunks
            .range(&self.db, snapshot, &start, end.as_deref())
            .await?;
        // The parts by chunk ID, each chunk's in part order, as the keys
        // sort. Chunk IDs need not follow the directory's label order.
        let mut parts: HashMap<u32, Vec<Vec<u8>>> = HashMap::with_capacity(dir.len());
        for (k, p) in found {
            let id = k
                .get(start.len()..start.len() + 4)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map(u32::from_be_bytes)
                .ok_or_else(|| corrupt(format!("a chunk key of document {doc} is too short")))?;
            parts.entry(id).or_default().push(p);
        }
        dir.iter()
            .map(|e| assemble_chunk(doc, e, parts.remove(&e.chunk).unwrap_or_default()))
            .collect()
    }

    /// The document of the records `builder` holds, whose bodies are in
    /// `data`, with its names read from the dictionary.
    async fn built(&self, doc: u64, builder: Builder, data: Vec<u8>) -> Result<StoredDocument> {
        let mut names = HashMap::new();
        for &id in builder.used_names() {
            names.insert(id, self.names.get(id).await?);
        }
        builder.finish(doc, data, names)
    }

    /// Reads document `doc` as `snapshot` sees it.
    pub async fn read(&self, snapshot: &Snapshot, doc: u64) -> Result<Option<StoredDocument>> {
        let dir = self.directory(snapshot, doc).await?;
        if dir.is_empty() {
            return Ok(None);
        }
        let chunks = self.fetch_all(snapshot, doc, &dir).await?;
        let (builder, data) = index_chunks(doc, &chunks)?;
        self.built(doc, builder, data).await.map(Some)
    }

    /// Reads document `doc` as `snapshot` sees it, but leaves its chunks
    /// as stored: [`EncodedDocument::decode`] decompresses and decodes
    /// them, which needs no storage and so may run on another thread,
    /// giving what [`read`](Self::read) gives.
    pub async fn read_encoded(
        &self,
        snapshot: &Snapshot,
        doc: u64,
    ) -> Result<Option<EncodedDocument>> {
        let dir = self.directory(snapshot, doc).await?;
        if dir.is_empty() {
            return Ok(None);
        }
        let chunks = self.fetch_all(snapshot, doc, &dir).await?;
        Ok(Some(EncodedDocument { doc, chunks }))
    }

    /// Opens document `doc` as `snapshot` sees it for reading a few
    /// chunks at a time with [`read_next`](Self::read_next), or `None`
    /// when there is no such document. Each read must use the same
    /// snapshot.
    ///
    /// # Errors
    /// Storage errors, or a damaged directory.
    pub async fn open_cursor(&self, snapshot: &Snapshot, doc: u64) -> Result<Option<ChunkCursor>> {
        let dir = self.directory(snapshot, doc).await?;
        if dir.is_empty() {
            return Ok(None);
        }
        Ok(Some(ChunkCursor { doc, dir, next: 0 }))
    }

    /// Reads the next `max` chunks (at least one) of the document
    /// `cursor` reads, as stored; none once every chunk was read.
    ///
    /// # Errors
    /// Storage errors, or a damaged chunk.
    pub async fn read_next(
        &self,
        snapshot: &Snapshot,
        cursor: &mut ChunkCursor,
        max: usize,
    ) -> Result<EncodedDocument> {
        let end = cursor.dir.len().min(cursor.next + max.max(1));
        let mut chunks = Vec::with_capacity(end.saturating_sub(cursor.next));
        for e in &cursor.dir[cursor.next.min(end)..end] {
            chunks.push(self.fetch_chunk(snapshot, cursor.doc, e).await?);
        }
        cursor.next = end;
        Ok(EncodedDocument {
            doc: cursor.doc,
            chunks,
        })
    }

    /// Like [`read_next`](Self::read_next), reading chunks until they
    /// hold `bytes` bytes as stored (at least one chunk): a job of a few
    /// hundred kilobytes keeps the database's thread only briefly, so a
    /// big document is read in many short jobs that others fit between.
    ///
    /// # Errors
    /// Storage errors, or a damaged chunk.
    pub async fn read_next_bytes(
        &self,
        snapshot: &Snapshot,
        cursor: &mut ChunkCursor,
        bytes: usize,
    ) -> Result<EncodedDocument> {
        let mut chunks = Vec::new();
        let mut read = 0;
        while let Some(e) = cursor.dir.get(cursor.next) {
            let chunk = self.fetch_chunk(snapshot, cursor.doc, e).await?;
            read += chunk.bytes.len();
            chunks.push(chunk);
            cursor.next += 1;
            if read >= bytes {
                break;
            }
        }
        Ok(EncodedDocument {
            doc: cursor.doc,
            chunks,
        })
    }

    /// Every name in the dictionary, for [`EncodedDocument::decode`].
    /// Names are never removed and each is in the dictionary before any
    /// document using it commits, so a table read after a snapshot is
    /// taken has every name the documents that snapshot sees use.
    ///
    /// # Errors
    /// Storage errors, or a damaged dictionary.
    pub async fn name_table(&self) -> Result<NameTable> {
        let names = self.names.all().await?;
        Ok(NameTable { names })
    }

    /// Reads only the parts of document `doc` that the nodes labeled
    /// `targets` need: each target's subtree, and its ancestors with their
    /// attributes. Only the chunks holding them are read. The result is
    /// [partial](StoredDocument::is_partial): navigating from a target
    /// into its subtree or up its ancestors gives the same answers as the
    /// full document, but siblings of ancestors and everything else are
    /// missing. Targets that are not in the document are left out.
    pub async fn read_partial(
        &self,
        snapshot: &Snapshot,
        doc: u64,
        targets: &[OrdPath],
    ) -> Result<Option<StoredDocument>> {
        let dir = self.directory(snapshot, doc).await?;
        self.read_partial_in(snapshot, doc, &dir, targets).await
    }

    /// [`read_partial`](Self::read_partial) of the document `cursor`
    /// reads, with the directory the cursor holds, so reading a big
    /// document's targets a batch at a time reads its directory once.
    /// The cursor does not move. `snapshot` must be the one it was opened
    /// with.
    ///
    /// # Errors
    /// Storage errors, or a damaged chunk.
    pub async fn read_partial_at(
        &self,
        snapshot: &Snapshot,
        cursor: &ChunkCursor,
        targets: &[OrdPath],
    ) -> Result<Option<StoredDocument>> {
        self.read_partial_in(snapshot, cursor.doc, &cursor.dir, targets)
            .await
    }

    async fn read_partial_in(
        &self,
        snapshot: &Snapshot,
        doc: u64,
        dir: &[DirEntry],
        targets: &[OrdPath],
    ) -> Result<Option<StoredDocument>> {
        if dir.is_empty() {
            return Ok(None);
        }
        let chunks = self.fetch_partial(snapshot, doc, dir, targets).await?;
        let (builder, data) = index_partial(doc, dir, &chunks, targets)?;
        if builder.is_empty() {
            return Ok(None);
        }
        self.built(doc, builder, data)
            .await
            .map(|d| Some(d.into_partial()))
    }

    /// Like [`read_partial`](Self::read_partial), but leaves the chunks
    /// as stored: [`EncodedPartial::decode`] decompresses them and decodes
    /// the records the targets need, which needs no storage and so may
    /// run on another thread, giving what `read_partial` gives. `None`
    /// when there is no such document.
    ///
    /// # Errors
    /// Storage errors, or a damaged directory or chunk.
    pub async fn read_partial_encoded(
        &self,
        snapshot: &Snapshot,
        doc: u64,
        targets: &[OrdPath],
    ) -> Result<Option<EncodedPartial>> {
        let dir = self.directory(snapshot, doc).await?;
        if dir.is_empty() {
            return Ok(None);
        }
        let chunks = self.fetch_partial(snapshot, doc, &dir, targets).await?;
        Ok(Some(EncodedPartial {
            doc,
            dir,
            targets: targets.to_vec(),
            chunks,
        }))
    }

    /// Reads, as stored, the chunks of `doc` that hold what `targets`
    /// need, by their place in `dir`, which must not be empty: each
    /// target's subtree, and its ancestors with their attributes.
    async fn fetch_partial(
        &self,
        snapshot: &Snapshot,
        doc: u64,
        dir: &[DirEntry],
        targets: &[OrdPath],
    ) -> Result<BTreeMap<usize, StoredChunk>> {
        let mut chunks: BTreeMap<usize, StoredChunk> = BTreeMap::new();
        // Ancestors whose chunks are read: targets share most of theirs.
        let mut seen: HashSet<OrdPath> = HashSet::new();
        for t in targets {
            // The subtree: from the target's chunk to the chunk holding the
            // first label after all its descendants.
            let mut after = t.as_bytes().to_vec();
            after.push(AFTER_ALL);
            let (first, last) = (chunk_of(dir, t.as_bytes()), chunk_of(dir, &after));
            for (i, e) in dir.iter().enumerate().take(last + 1).skip(first) {
                if let Entry::Vacant(v) = chunks.entry(i) {
                    v.insert(self.fetch_chunk(snapshot, doc, e).await?);
                }
            }
            // Each ancestor with its attributes, which may run on into the
            // next chunks.
            let mut a = t.parent();
            while let Some(anc) = a {
                if seen.contains(&anc) {
                    // Read for an earlier target, as were its ancestors.
                    break;
                }
                let mut i = chunk_of(dir, anc.as_bytes());
                loop {
                    if let Entry::Vacant(v) = chunks.entry(i) {
                        v.insert(self.fetch_chunk(snapshot, doc, &dir[i]).await?);
                    }
                    // The attributes run on when the chunk's last labeled
                    // record, whose label is the chunk's directory key,
                    // is the ancestor or one of its attributes. Whether a
                    // child of the ancestor is an attribute is not in its
                    // label, so the chunk says.
                    let end = dir[i].end.as_slice();
                    let runs_on = i + 1 < dir.len()
                        && (end == anc.as_bytes()
                            || (ordpath::parent_len(end) == Some(anc.as_bytes().len())
                                && end.starts_with(anc.as_bytes())
                                && chunks[&i].ends_in_attribute(doc)?));
                    if !runs_on {
                        break;
                    }
                    i += 1;
                }
                a = anc.parent();
                seen.insert(anc);
            }
        }
        Ok(chunks)
    }

    /// Reads document `doc` for the query engine: all chunks are loaded
    /// here, so navigating the returned tree never waits for the disk.
    pub async fn open_tree(
        &self,
        snapshot: &Snapshot,
        doc: u64,
    ) -> Result<Option<Arc<StoredDocument>>> {
        Ok(self.read(snapshot, doc).await?.map(Arc::new))
    }
}

/// The place in the directory `dir`, which is not empty, of the chunk
/// holding `label`: the first whose last label is at or after it.
pub(crate) fn chunk_of(dir: &[DirEntry], label: &[u8]) -> usize {
    dir.partition_point(|e| e.end.as_slice() < label)
        .min(dir.len() - 1)
}

/// Reads the heads of every record of `chunks`, the chunks of document
/// `doc` in order, and checks their bodies: the bytes of the records,
/// decompressed, and where each record is in them.
fn index_chunks(doc: u64, chunks: &[StoredChunk]) -> Result<(Builder, Vec<u8>)> {
    let size: usize = chunks.iter().map(|c| c.raw.unwrap_or(c.bytes.len())).sum();
    let mut data = Vec::with_capacity(size);
    let mut ends = Vec::with_capacity(chunks.len());
    for c in chunks {
        c.decompress_into(doc, &mut data)?;
        ends.push(data.len());
    }
    // A record is seldom shorter than this many bytes: room for most
    // documents' nodes at once, without holding much more than needed.
    let mut builder = Builder::new(size / 12, true);
    let mut start = 0;
    for end in ends {
        let mut reader = Reader::new(&data[start..end]);
        while let Some(kind) = reader.next_head()? {
            let at = start + reader.position();
            let name = reader.check_body(kind)?;
            if kind == K_MARKER {
                builder.marker(at)?;
            } else {
                // The first label of a chunk shares nothing with a label
                // before it: the builder compares it to the last chunk's.
                builder.node(kind, reader.last_label_ref(), name, at)?;
            }
        }
        start = end;
    }
    Ok((builder, data))
}

/// Reads the heads of the records `targets` need of document `doc`, from
/// the chunks [`NodeStore::fetch_partial`] read for them, and checks
/// their bodies: each target's subtree, its ancestors with their
/// attributes, and the markers inside the targets. Targets that are not
/// in the document give nothing. The other records of the chunks are
/// stepped over; their bytes stay in the data, unread.
fn index_partial(
    doc: u64,
    dir: &[DirEntry],
    chunks: &BTreeMap<usize, StoredChunk>,
    targets: &[OrdPath],
) -> Result<(Builder, Vec<u8>)> {
    // Whether the record labeled `l` is wanted: the target, an
    // ancestor of it, in its subtree, or an attribute of an ancestor.
    // A label is an ancestor of another exactly when its bytes are a
    // prefix of the other's.
    let wanted = Wanted::new(targets);
    let sorted = &wanted.sorted;
    // Whether no record after the skipped label `l`, up to `end`, is
    // wanted. Labels are in document order and an element's
    // attributes come before its children, so a wanted record after
    // `l` is an ancestor (or attribute of one), the target itself or
    // its subtree, for a target after `l`; the first of them all is
    // the first ancestor-or-self after `l` of the first target after
    // `l`.
    let done = |l: &[u8], end: &[u8]| {
        let first = sorted.partition_point(|t| *t <= l);
        let Some(&t) = sorted.get(first) else {
            return true;
        };
        let mut a = t;
        while let Some(n) = ordpath::parent_len(a).filter(|&n| &a[..n] > l) {
            a = &a[..n];
        }
        a > end
    };
    let mut data = Vec::new();
    let mut spans = Vec::with_capacity(chunks.len());
    for (&i, chunk) in chunks {
        let e = dir
            .get(i)
            .ok_or_else(|| corrupt(format!("document {doc} has no chunk {i}")))?;
        let start = data.len();
        chunk.decompress_into(doc, &mut data)?;
        spans.push((start, data.len(), e.end.as_slice()));
    }
    let mut builder = Builder::new(0, true);
    // The depth of the outermost target whose subtree the last record
    // is in, when that record was kept: markers after it stay while
    // they are inside that element.
    let mut inside: Option<usize> = None;
    for (start, end, last) in spans {
        let mut reader = Reader::new(&data[start..end]);
        // Whether the record before this one, in this chunk, was left out.
        let mut skipping = false;
        // Whether a labeled record was left out since the last one kept:
        // the next label kept does not follow the builder's last one.
        let mut gap = false;
        while let Some(kind) = reader.next_head()? {
            let at = start + reader.position();
            if kind == K_MARKER {
                reader.check_body(kind)?;
                // A target element at label depth k has k elements open
                // inside it (the document node has depth 0).
                if let BodyRef::Marker { depth, .. } = BodyRef::read(kind, &data[at..end])
                    && inside.is_some_and(|d| depth as usize >= d)
                {
                    builder.marker(at)?;
                }
                skipping = false;
                continue;
            }
            let label = reader.last_label().unwrap_or_default();
            if wanted.wants(label, kind == K_ATTRIBUTE) {
                inside = wanted.outermost_depth(label);
                let name = reader.check_body(kind)?;
                let label = reader.last_label_ref();
                let label = if gap { label.alone() } else { label };
                builder.node(kind, label, name, at)?;
                skipping = false;
                gap = false;
                continue;
            }
            reader.skip_body(kind)?;
            inside = None;
            gap = true;
            // At the first of a run of records left out: when nothing up
            // to the chunk's end is wanted, the rest of it is not read.
            if !std::mem::replace(&mut skipping, true)
                && done(reader.last_label().unwrap_or_default(), last)
            {
                break;
            }
        }
    }
    Ok((builder, data))
}

/// Cuts records into chunks as [`NodeStore::write_records`] always has,
/// one record at a time: a chunk ends after a labeled record once it holds
/// [`CHUNK_TARGET`] bytes, and the last chunk's directory key is
/// `AFTER_ALL`. Whether a full chunk is the last one is known only at the
/// next record, so a full chunk waits for it.
#[derive(Default)]
struct ChunkWriter {
    chunk: Vec<u8>,
    prev: Option<OrdPath>,
    /// A full chunk and its last label, not written yet.
    held: Option<(Vec<u8>, Option<OrdPath>)>,
    next_id: u32,
    stats: DocStats,
}

impl ChunkWriter {
    async fn push<F: Fs + Clone>(
        &mut self,
        store: &NodeStore<F>,
        txn: &Txn<F>,
        doc: u64,
        r: &Record,
    ) -> Result<()> {
        if let Some((bytes, end)) = self.held.take() {
            self.write(store, txn, doc, end.as_ref(), &bytes).await?;
        }
        encode(r, self.prev.as_ref(), &mut self.chunk);
        if r.label.is_some() {
            self.stats.nodes += 1;
            self.prev.clone_from(&r.label);
            if self.chunk.len() >= CHUNK_TARGET {
                let bytes =
                    std::mem::replace(&mut self.chunk, Vec::with_capacity(CHUNK_TARGET + 1024));
                self.held = Some((bytes, self.prev.take()));
            }
        }
        Ok(())
    }

    async fn write<F: Fs + Clone>(
        &mut self,
        store: &NodeStore<F>,
        txn: &Txn<F>,
        doc: u64,
        end: Option<&OrdPath>,
        bytes: &[u8],
    ) -> Result<()> {
        self.stats.stored += store
            .write_chunk(txn, doc, self.next_id, end, bytes)
            .await?
            .len;
        self.stats.chunks += 1;
        self.stats.bytes += bytes.len();
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| corrupt("too many chunks"))?;
        Ok(())
    }

    /// Writes what is left; the last chunk gets the `AFTER_ALL` key.
    async fn finish<F: Fs + Clone>(
        mut self,
        store: &NodeStore<F>,
        txn: &Txn<F>,
        doc: u64,
    ) -> Result<DocStats> {
        let chunk = std::mem::take(&mut self.chunk);
        match self.held.take() {
            Some((bytes, end)) if !chunk.is_empty() => {
                self.write(store, txn, doc, end.as_ref(), &bytes).await?;
                self.write(store, txn, doc, None, &chunk).await?;
            }
            Some((bytes, _)) => self.write(store, txn, doc, None, &bytes).await?,
            None if !chunk.is_empty() => self.write(store, txn, doc, None, &chunk).await?,
            None => {}
        }
        Ok(self.stats)
    }
}

/// A document parsed a batch of records at a time, for
/// [`NodeStore::write_doc`]: only the records of one batch are in memory.
pub struct StreamParser<'a> {
    parser: urdr_xml_parse::Parser<'a>,
    builder: Option<crate::build::Builder>,
}

impl std::fmt::Debug for StreamParser<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamParser").finish_non_exhaustive()
    }
}

/// Records [`StreamParser::next_batch`] made, with the names they first
/// use; for [`DocWriter::write`].
#[derive(Debug)]
pub struct RecordBatch(Built);

impl RecordBatch {
    /// How many records the batch holds.
    pub fn len(&self) -> usize {
        self.0.records.len()
    }

    /// Whether the batch holds no records.
    pub fn is_empty(&self) -> bool {
        self.0.records.is_empty()
    }
}

impl<'a> StreamParser<'a> {
    /// Starts parsing `xml` (namespaces on, no external entities).
    ///
    /// # Errors
    /// [`NodeStoreError::Xml`] if the start of `xml` is not well-formed.
    pub fn new(xml: &'a [u8]) -> Result<Self> {
        Ok(Self {
            parser: urdr_xml_parse::Parser::from_bytes(
                xml,
                urdr_xml_parse::ParseOptions::default(),
            )?,
            builder: Some(crate::build::Builder::new()),
        })
    }

    /// The next batch of about `records` records (more when one start
    /// tag has many attributes), or `None` once the document has ended.
    ///
    /// # Errors
    /// [`NodeStoreError::Xml`] if the document is not well-formed.
    pub fn next_batch(&mut self, records: usize) -> Result<Option<RecordBatch>> {
        let Some(b) = self.builder.as_mut() else {
            return Ok(None);
        };
        while b.finished() < records.max(1) {
            match crate::build::feed(&mut self.parser, b)? {
                true => {}
                false => {
                    let b = self
                        .builder
                        .take()
                        .ok_or_else(|| corrupt("parser ended twice"))?;
                    return Ok(Some(RecordBatch(b.finish()?)));
                }
            }
        }
        Ok(Some(RecordBatch(b.take())))
    }
}

/// Stores one document a batch of records at a time, from
/// [`NodeStore::write_doc`]: each [`write`](Self::write) interns the
/// batch's new names and writes its full chunks, and hands the records
/// back, with their names' IDs, for the indexes. The chunks are exactly
/// those [`NodeStore::store_xml`] writes.
pub struct DocWriter<'s, F: Fs + Clone> {
    store: &'s NodeStore<F>,
    txn: &'s Txn<F>,
    doc: u64,
    /// Dictionary ID of each name handed out so far, by its index.
    ids: Vec<u32>,
    names: HashMap<u32, Arc<Name>>,
    chunks: ChunkWriter,
}

impl<F: Fs + Clone> std::fmt::Debug for DocWriter<'_, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocWriter")
            .field("doc", &self.doc)
            .finish_non_exhaustive()
    }
}

impl<F: Fs + Clone> DocWriter<'_, F> {
    /// Writes `batch`; returns its records, their names resolved.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn write(&mut self, batch: RecordBatch) -> Result<Vec<Record>> {
        let mut built = batch.0;
        for n in std::mem::take(&mut built.names) {
            let id = self.store.names.intern(&n).await?;
            self.ids.push(id);
            self.names.insert(id, Arc::new(n));
        }
        built.resolve(&self.ids)?;
        for r in &built.records {
            self.chunks.push(self.store, self.txn, self.doc, r).await?;
        }
        Ok(built.records)
    }

    /// The names of the records written so far, by dictionary ID.
    pub fn names(&self) -> &HashMap<u32, Arc<Name>> {
        &self.names
    }

    /// Writes the last chunk.
    ///
    /// # Errors
    /// Storage errors.
    pub async fn finish(self) -> Result<DocStats> {
        self.chunks.finish(self.store, self.txn, self.doc).await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;
    use proptest::prelude::*;

    /// What [`Wanted::wants`] answers, one target at a time.
    fn wants_slowly(targets: &[OrdPath], l: &[u8], attribute: bool) -> bool {
        targets.iter().any(|t| {
            let t = t.as_bytes();
            t.starts_with(l)
                || l.starts_with(t)
                || (attribute
                    && ordpath::parent_len(l)
                        .is_some_and(|n| t.len() > n && t.starts_with(&l[..n])))
        })
    }

    /// A label of up to four steps; steps may carry a caret (an even
    /// ordinal before the odd one), as labels inserted between siblings do.
    fn label() -> impl Strategy<Value = OrdPath> {
        prop::collection::vec((prop::option::of(0i64..3), 0i64..4), 0..5).prop_map(|steps| {
            let mut ords = Vec::new();
            for (caret, odd) in steps {
                if let Some(c) = caret {
                    ords.push(c * 2);
                }
                ords.push(odd * 2 + 1);
            }
            OrdPath::from_ordinals(&ords)
        })
    }

    proptest! {
        #[test]
        fn wanted_matches_a_pass_over_every_target(
            targets in prop::collection::vec(label(), 1..8),
            probes in prop::collection::vec((label(), any::<bool>()), 1..40),
        ) {
            let wanted = Wanted::new(&targets);
            for (l, attribute) in &probes {
                prop_assert_eq!(
                    wanted.wants(l.as_bytes(), *attribute),
                    wants_slowly(&targets, l.as_bytes(), *attribute),
                    "label {:?}, attribute {}", l.ordinals(), attribute
                );
            }
        }
    }
}
