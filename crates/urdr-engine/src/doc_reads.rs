//! Reading stored documents for queries: fetched on the database's
//! thread, decoded on the caller's (decision `caller-thread-decode`).
//!
//! A database's thread does one job at a time, so whatever it does makes
//! every other caller of that database wait. Turning a document's stored
//! chunks back into a tree (decompressing them, decoding their records,
//! linking the nodes) needs no storage and is most of the work of a read,
//! so the thread only fetches the chunks as stored ([`start`]) and the
//! thread that asked decodes them itself ([`finish`]): callers on several
//! cores decode at once, and the database's thread is free for the next
//! job meanwhile.
//!
//! A read of many documents, or of a big one, would still hold the thread
//! for as long as its fetching takes. So a job fetches only about
//! [`FETCH_BYTES`] of chunks; what is left stays on the database's thread
//! with the read's snapshot ([`OpenDocReads`]), and the caller asks for
//! the next batch with one job each, between which other callers' jobs
//! run. Every batch reads the same snapshot, so the documents are the
//! ones a single job would have read. A read that fits in one batch, as
//! an indexed lookup's does, is one job, as before.
//!
//! A read inside an open transaction is always one job: the transaction
//! may change, or end, between two jobs.
//!
//! A compaction closes the database, which would end the snapshots of the
//! reads still waiting for batches. It therefore waits until they are
//! done, and while it waits new reads are fetched in one job each, so
//! that it does not wait for ever (the database's thread looks at
//! [`OpenDocReads::hold`] and [`OpenDocReads::is_empty`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use urdr_nodestore::{
    ChunkCursor, EncodedDocument, EncodedPartial, NameTable, OrdPath, StoredDocument,
};
use urdr_txn::Snapshot;

use crate::error::EngineError;
use crate::resources::storage_error;
use crate::txns::Scope;
use crate::worker::{Ctx, Worker};

/// Bytes of chunks, as stored, that one job fetches before it hands the
/// database's thread to the next caller. From memory this takes well
/// under a millisecond: long enough that a scan of a whole collection
/// spends little on switching threads, short enough that a lookup behind
/// it hardly notices.
pub(crate) const FETCH_BYTES: usize = 256 * 1024;

/// How long one job fetches at most, once it has fetched something: pages
/// that are not in memory take a disk read each, and the same bytes then
/// take ten or twenty times as long.
const FETCH_TIME: Duration = Duration::from_millis(1);

/// Bytes fetched between two looks at the clock.
const FETCH_SLICE: usize = 32 * 1024;

/// A read whose caller asked for no batch for this long is dropped, in
/// case the thread reading went away without closing it: its snapshot
/// keeps old versions from being reclaimed, and a compaction waits for
/// it.
const READ_IDLE: Duration = Duration::from_secs(300);

/// What to read of one document.
#[derive(Debug)]
pub(crate) struct Want {
    /// The document's ID in the node store.
    pub(crate) id: u64,
    /// The version of it the snapshot shows, which the document read is
    /// told ([`StoredDocument::version`]).
    pub(crate) version: u64,
    /// What error messages call it: its path.
    pub(crate) name: String,
    /// The nodes to read it in part for (decision `partial-reads`), or
    /// `None` to read it whole.
    pub(crate) part: Option<Vec<OrdPath>>,
}

/// Chunks of one document as fetched; `doc` is its place in the list of
/// [`Want`]s.
#[derive(Debug)]
enum Piece {
    /// The next chunks of a document read whole; `last` when they are
    /// its last.
    Whole {
        doc: usize,
        chunks: EncodedDocument,
        last: bool,
    },
    /// The chunks a partial read needs, all of them.
    Part { doc: usize, chunks: EncodedPartial },
}

/// What one job fetched.
#[derive(Debug)]
pub(crate) struct Batch {
    pieces: Vec<Piece>,
    /// The names to decode with; with the first batch only.
    names: Option<NameTable>,
    /// The version of each document of the read; with the first batch
    /// only.
    versions: Vec<u64>,
    /// The read to ask for the next batch, when documents are left.
    more: Option<u64>,
    /// How many documents the read is of.
    docs: usize,
}

/// A read that is not finished, on its database's thread.
struct DocRead {
    snapshot: Snapshot,
    wants: Vec<Want>,
    /// The first document not fetched whole yet.
    next: usize,
    /// Where the fetching of document `next` is, once it has begun.
    cursor: Option<ChunkCursor>,
    used: Instant,
}

/// The unfinished reads of one database.
#[derive(Default)]
pub(crate) struct OpenDocReads {
    open: RefCell<HashMap<u64, DocRead>>,
    /// While set, reads are fetched in one job each and none is left
    /// open: a compaction is waiting for the open ones.
    held: Cell<bool>,
}

impl OpenDocReads {
    /// Whether no read is waiting for its next batch.
    pub(crate) fn is_empty(&self) -> bool {
        self.open.borrow().is_empty()
    }

    /// Makes new reads fetch everything in one job (`true`), or lets
    /// them fetch in batches again (`false`).
    pub(crate) fn hold(&self, held: bool) {
        self.held.set(held);
    }

    /// Whether a compaction is waiting for the open reads.
    pub(crate) fn is_held(&self) -> bool {
        self.held.get()
    }

    /// Drops the reads whose callers went away.
    pub(crate) fn expire(&self) {
        self.expire_idle(READ_IDLE);
    }

    /// Drops the reads nobody asked a batch of for `idle`.
    fn expire_idle(&self, idle: Duration) {
        let now = Instant::now();
        self.open
            .borrow_mut()
            .retain(|_, r| now.duration_since(r.used) < idle);
    }
}

/// The next ID for a read: unique in the process, so the ID of a read on
/// a database that was since closed and opened again names nothing.
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Fetches chunks of `read`'s documents, in order, until none is left or,
/// when `batch`, about [`FETCH_BYTES`] are fetched or [`FETCH_TIME`] has
/// passed; at least one chunk.
async fn step(ctx: &Ctx, read: &mut DocRead, batch: bool) -> Result<Vec<Piece>, EngineError> {
    let nodes = ctx.catalog.nodes();
    let failed = |e: urdr_nodestore::NodeStoreError| storage_error(e.to_string());
    let empty = |name: &str| storage_error(format!("document {name:?} has no content"));
    let started = Instant::now();
    let mut fetched = 0usize;
    let enough =
        |fetched: usize| batch && (fetched >= FETCH_BYTES || started.elapsed() >= FETCH_TIME);
    let mut pieces = Vec::new();
    while !(fetched > 0 && enough(fetched)) {
        let Some(want) = read.wants.get(read.next) else {
            break;
        };
        let doc = read.next;
        if let Some(labels) = &want.part {
            let chunks = nodes
                .read_partial_encoded(&read.snapshot, want.id, labels)
                .await
                .map_err(failed)?
                .ok_or_else(|| empty(&want.name))?;
            fetched = fetched.saturating_add(chunks.stored_bytes()).max(1);
            pieces.push(Piece::Part { doc, chunks });
            read.next += 1;
            continue;
        }
        let mut cursor = match read.cursor.take() {
            Some(c) => c,
            None => nodes
                .open_cursor(&read.snapshot, want.id)
                .await
                .map_err(failed)?
                .ok_or_else(|| empty(&want.name))?,
        };
        let mut chunks: Option<EncodedDocument> = None;
        loop {
            let slice = if batch {
                FETCH_SLICE.min(FETCH_BYTES.saturating_sub(fetched))
            } else {
                usize::MAX
            };
            let more = nodes
                .read_next_bytes(&read.snapshot, &mut cursor, slice)
                .await
                .map_err(failed)?;
            fetched = fetched.saturating_add(more.stored_bytes()).max(1);
            match &mut chunks {
                Some(c) => c.append(more).map_err(failed)?,
                None => chunks = Some(more),
            }
            if cursor.is_done() || enough(fetched) {
                break;
            }
        }
        let last = cursor.is_done();
        if let Some(chunks) = chunks {
            pieces.push(Piece::Whole { doc, chunks, last });
        }
        if last {
            read.next += 1;
        } else {
            read.cursor = Some(cursor);
        }
    }
    Ok(pieces)
}

/// Starts reading `wants` as `snapshot` sees them and fetches the first
/// batch; [`finish`] decodes it and fetches the rest. Runs on the
/// database's thread. In an open transaction (`scope`), and while a
/// compaction waits, everything is fetched here.
///
/// # Errors
/// Storage errors, and a document without content.
pub(crate) async fn start(
    ctx: &Ctx,
    snapshot: Snapshot,
    scope: Scope,
    wants: Vec<Want>,
) -> Result<Batch, EngineError> {
    let docs = wants.len();
    let versions = wants.iter().map(|w| w.version).collect();
    let batch = scope == Scope::Auto && !ctx.doc_reads.held.get();
    let mut read = DocRead {
        snapshot,
        wants,
        next: 0,
        cursor: None,
        used: Instant::now(),
    };
    let pieces = step(ctx, &mut read, batch).await?;
    // Read after the snapshot was taken, so the table has every name its
    // documents use (see `NodeStore::name_table`).
    let names = if docs == 0 {
        NameTable::default()
    } else {
        ctx.catalog
            .nodes()
            .name_table()
            .await
            .map_err(|e| storage_error(e.to_string()))?
    };
    let more = if read.next < read.wants.len() {
        let id = next_id();
        ctx.doc_reads.expire();
        ctx.doc_reads.open.borrow_mut().insert(id, read);
        Some(id)
    } else {
        None
    };
    Ok(Batch {
        pieces,
        names: Some(names),
        versions,
        more,
        docs,
    })
}

/// Fetches the next batch of read `id`. Runs on the database's thread.
async fn next(ctx: &Ctx, id: u64) -> Result<Batch, EngineError> {
    // The read is taken out while its chunks load, so that no borrow is
    // held across an await.
    let mut read = ctx.doc_reads.open.borrow_mut().remove(&id).ok_or_else(|| {
        storage_error("the read of the query's documents was closed: it waited too long")
    })?;
    let pieces = step(ctx, &mut read, true).await?;
    let docs = read.wants.len();
    let more = if read.next < docs {
        read.used = Instant::now();
        ctx.doc_reads.open.borrow_mut().insert(id, read);
        Some(id)
    } else {
        None
    };
    Ok(Batch {
        pieces,
        names: None,
        versions: Vec::new(),
        more,
        docs,
    })
}

/// Closes the read a caller gave up when it goes out of scope.
struct Open<'w> {
    worker: &'w Worker,
    id: Option<u64>,
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let _ = self.worker.call(move |ctx| {
                Box::pin(async move {
                    ctx.doc_reads.open.borrow_mut().remove(&id);
                    Ok(())
                })
            });
        }
    }
}

/// Decodes what `first` fetched and fetches and decodes the rest, one
/// job of the database's thread per batch: the documents [`start`] was
/// asked for, in that order. Runs on the caller's thread.
///
/// # Errors
/// Storage errors, and a damaged document.
pub(crate) fn finish(
    worker: &Worker,
    mut first: Batch,
) -> Result<Vec<StoredDocument>, EngineError> {
    let versions = std::mem::take(&mut first.versions);
    let docs = each(worker, first, |chunks, names| chunks.decode(names))?;
    Ok(docs
        .into_iter()
        .zip(versions)
        .map(|(doc, version)| doc.with_version(version))
        .collect())
}

/// As [`finish`], without decoding: the chunks of each document, and the
/// names to decode them with, for a caller that decodes each document
/// when it needs it ([`crate::pieces`]) and tells it its version.
///
/// # Errors
/// Storage errors.
pub(crate) fn gather(
    worker: &Worker,
    first: Batch,
) -> Result<(Vec<Encoded>, NameTable), EngineError> {
    let names = first.names.clone().unwrap_or_default();
    Ok((each(worker, first, |chunks, _| Ok(chunks))?, names))
}

/// All the chunks that were read of one document.
#[derive(Debug)]
pub(crate) enum Encoded {
    Whole(EncodedDocument),
    Part(EncodedPartial),
}

impl Encoded {
    /// Decodes the document, whose names are in `names`.
    ///
    /// # Errors
    /// A damaged document.
    pub(crate) fn decode(self, names: &NameTable) -> Result<StoredDocument, EngineError> {
        match self {
            Encoded::Whole(chunks) => chunks
                .decode(names)
                .map_err(|e| storage_error(e.to_string())),
            Encoded::Part(chunks) => chunks
                .decode(names)
                .map_err(|e| storage_error(e.to_string()))?
                .ok_or_else(|| {
                    storage_error("a document read for an index hit has none of its nodes")
                }),
        }
    }
}

/// Fetches the rest after `first` and gives each document's chunks to
/// `make` as soon as it has them all: what `make` made of the documents,
/// in the order [`start`] was asked for them.
fn each<T>(
    worker: &Worker,
    first: Batch,
    mut make: impl FnMut(Encoded, &NameTable) -> Result<T, EngineError>,
) -> Result<Vec<T>, EngineError> {
    let failed = |e: urdr_nodestore::NodeStoreError| storage_error(e.to_string());
    let names = first
        .names
        .clone()
        .ok_or_else(|| storage_error("a read's first batch has no names"))?;
    let mut out: Vec<Option<T>> = Vec::new();
    out.resize_with(first.docs, || None);
    // The chunks so far of the document that is still being fetched.
    let mut partly: Option<(usize, EncodedDocument)> = None;
    let mut open = Open { worker, id: None };
    let mut batch = first;
    loop {
        open.id = batch.more;
        for piece in batch.pieces {
            let (doc, chunks) = match piece {
                Piece::Part { doc, chunks } => (doc, Encoded::Part(chunks)),
                Piece::Whole { doc, chunks, last } => {
                    let chunks = match partly.take() {
                        Some((d, mut sofar)) if d == doc => {
                            sofar.append(chunks).map_err(failed)?;
                            sofar
                        }
                        Some(_) => {
                            return Err(storage_error("a document's chunks came out of order"));
                        }
                        None => chunks,
                    };
                    if !last {
                        partly = Some((doc, chunks));
                        continue;
                    }
                    (doc, Encoded::Whole(chunks))
                }
            };
            *out.get_mut(doc)
                .ok_or_else(|| storage_error("a read gave a document nobody asked for"))? =
                Some(make(chunks, &names)?);
        }
        let Some(id) = batch.more else {
            break;
        };
        batch = worker.call(move |ctx| Box::pin(next(ctx, id)))?;
    }
    open.id = None;
    out.into_iter()
        .map(|d| d.ok_or_else(|| storage_error("a read ended before all its documents came")))
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::sync::Arc;

    use urdr_security::access::AccessControl;
    use urdr_security::scram::ScramCredential;
    use urdr_xdm::TreeSource;

    use super::*;
    use crate::StoreMode;
    use crate::resources::Resources;

    const A: &str = urdr_security::users::ADMIN_USER;
    const DOCS: usize = 12;

    /// Text that does not compress well.
    fn noise(seed: usize) -> String {
        (0..12_000usize)
            .map(|i| {
                format!(
                    "{:x}",
                    (i + seed * 7919).wrapping_mul(2_654_435_761) % 1_000_003
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Database `d` with `DOCS` documents of about 80 KB in collection
    /// `c`: several batches. Returns their node store IDs too.
    fn setup() -> (tempfile::TempDir, Resources, Vec<u64>) {
        let dir = tempfile::tempdir().unwrap();
        let r = Resources::open(
            dir.path(),
            Arc::new(AccessControl::in_memory(
                ScramCredential::new("password", 4096).unwrap(),
            )),
            &crate::OpenOptions::default(),
        )
        .unwrap();
        r.create_database(A, "d").unwrap();
        r.create_collection(A, "d", "c").unwrap();
        for n in 0..DOCS {
            let xml = format!("<d n=\"{n}\">{}</d>", noise(n));
            r.store_document(
                A,
                "d",
                &format!("c/{n}.xml"),
                StoreMode::Create,
                xml.into(),
                None,
            )
            .unwrap();
        }
        let ids = r
            .call("d", |ctx| {
                Box::pin(async move {
                    let snapshot = ctx.db.snapshot();
                    let mut ids = Vec::new();
                    for n in 0..DOCS {
                        let name = format!("{n}.xml");
                        let d = ctx.catalog.document(&snapshot, "c", &name).await;
                        ids.push(d.unwrap().unwrap().id);
                    }
                    Ok(ids)
                })
            })
            .unwrap();
        (dir, r, ids)
    }

    fn wants(ids: &[u64]) -> Vec<Want> {
        ids.iter()
            .map(|&id| Want {
                id,
                version: id,
                name: format!("document {id}"),
                part: None,
            })
            .collect()
    }

    /// Starts a read of every document on the database's thread.
    fn begin(r: &Resources, ids: &[u64], scope: Scope) -> Batch {
        let wants = wants(ids);
        r.call("d", move |ctx| {
            Box::pin(async move { start(ctx, ctx.db.snapshot(), scope, wants).await })
        })
        .unwrap()
    }

    fn open_reads(r: &Resources) -> usize {
        r.call("d", |ctx| {
            Box::pin(async move { Ok(ctx.doc_reads.open.borrow().len()) })
        })
        .unwrap()
    }

    #[test]
    fn a_big_read_takes_several_jobs_and_leaves_nothing_open() {
        let (_dir, r, ids) = setup();
        let worker = r.worker("d").unwrap();
        let first = begin(&r, &ids, Scope::Auto);
        // The first job fetched a batch, not everything.
        assert!(first.more.is_some());
        assert!(first.pieces.len() < DOCS);
        assert_eq!(open_reads(&r), 1);
        let docs = finish(&worker, first).unwrap();
        assert_eq!(open_reads(&r), 0);
        assert_eq!(docs.len(), DOCS);
        for (n, d) in docs.iter().enumerate() {
            let root = d.first_child(d.root()).unwrap();
            let text = d.string_value(root);
            assert_eq!(text, noise(n), "document {n}");
        }
        // A read of nothing is nothing.
        let none = begin(&r, &[], Scope::Auto);
        assert!(none.more.is_none());
        assert!(finish(&worker, none).unwrap().is_empty());
    }

    #[test]
    fn a_small_read_is_one_job() {
        let (_dir, r, ids) = setup();
        let worker = r.worker("d").unwrap();
        let first = begin(&r, &ids[..1], Scope::Auto);
        assert!(first.more.is_none());
        assert_eq!(open_reads(&r), 0);
        assert_eq!(finish(&worker, first).unwrap().len(), 1);
    }

    #[test]
    fn a_read_given_up_is_closed() {
        let (_dir, r, ids) = setup();
        let worker = r.worker("d").unwrap();
        // The caller stops after the first batch, as when decoding fails.
        let first = begin(&r, &ids, Scope::Auto);
        drop(Open {
            worker: &worker,
            id: first.more,
        });
        assert_eq!(open_reads(&r), 0);
        // A caller that went away without closing: the read is dropped
        // once it was idle too long, and its next batch is an error.
        let first = begin(&r, &ids, Scope::Auto);
        let id = first.more.unwrap();
        r.call("d", |ctx| {
            Box::pin(async move {
                ctx.doc_reads.expire();
                assert_eq!(ctx.doc_reads.open.borrow().len(), 1);
                ctx.doc_reads.expire_idle(Duration::ZERO);
                Ok(())
            })
        })
        .unwrap();
        assert_eq!(open_reads(&r), 0);
        let gone = worker.call(move |ctx| Box::pin(next(ctx, id)));
        assert_eq!(gone.unwrap_err().code, crate::ErrorCode::STOR0001);
        assert!(finish(&worker, first).is_err());
    }

    #[test]
    fn while_a_compaction_waits_reads_are_one_job() {
        let (_dir, r, ids) = setup();
        let worker = r.worker("d").unwrap();
        // The database's thread lifts the hold after each job when no
        // compaction waits, so the read starts in the job that sets it.
        let wanted = wants(&ids);
        let first = r
            .call("d", move |ctx| {
                Box::pin(async move {
                    ctx.doc_reads.hold(true);
                    start(ctx, ctx.db.snapshot(), Scope::Auto, wanted).await
                })
            })
            .unwrap();
        assert!(first.more.is_none());
        assert_eq!(open_reads(&r), 0);
        assert_eq!(finish(&worker, first).unwrap().len(), DOCS);
    }
}
